//! IxIR → wasm32-wasi 后端。
//!
//! 虚拟寄存器与局部变量槽统一映射到 WASM local；IxIR 基本块按固定模式重建为
//! WASM 结构化控制流：
//! - `if`：CondBr(then, else)，then/else 均 Br(merge)
//! - `while`：前置块 Br(cond)，cond CondBr(body, after)，body Br(cond)
//!
//! `print` 通过 WASI `fd_write` 实现，整数用循环逐位转换（从高位地址反向写入，无需反转）。

use std::collections::HashMap;

use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, EntityType, ExportKind, ExportSection,
    Function as WasmFunction, FunctionSection, Ieee64, ImportSection, InstructionSink, MemArg,
    MemArgTarget, MemorySection, MemoryType, Module as WasmModule, TypeSection, ValType,
};

use injex_ir::{
    symbiosis_signature, winapi_signature, BinOp, BlockId, Function as IxFunction, Global, Instr, IrType,
    Module as IxModule, Operand, Terminator, UnOp, VarId,
};
use injex_std::{MAX_STR_SLOT, MAX_STR_VEC_SEGMENTS};

use crate::CodegenError;

const FD_WRITE_INDEX: u32 = 0;
/// 16 页 = 1048576 字节：容纳错误槽（~300544）、Vec 堆（至 262144）、
/// Vec 字符串结果区（至 299000）与高地址字符串值堆（400004 起，见 STR_HEAP_END）。
const MEMORY_PAGES: u64 = 16;

// symbiosis host function import 索引（紧跟 fd_write 之后）。
const SYMBIOSIS_MODULE: &str = "symbiosis";
// symbiosis host function import 索引（与 import 段顺序一致）。
const HOST_LIST_INDEX: u32 = 1;
const HOST_ATTACH_INDEX: u32 = 2;
const HOST_SPAWN_INDEX: u32 = 3;
const HANDLE_READ_INDEX: u32 = 4;
const HANDLE_WRITE_INDEX: u32 = 5;
const HANDLE_STAT_INDEX: u32 = 6;
const INJECT_LIBRARY_INDEX: u32 = 7;
const NET_REQUEST_INDEX: u32 = 8;

// math_* 内部 runtime import（纯计算，不需要 HostContext）。
const MATH_MODULE: &str = "injex_math";
const MATH_SQRT_INDEX: u32 = 9;
const MATH_POW_INDEX: u32 = 10;
const MATH_ABS_INDEX: u32 = 11;
const MATH_FLOOR_INDEX: u32 = 12;
const MATH_CEIL_INDEX: u32 = 13;
const MATH_SIN_INDEX: u32 = 14;
const MATH_COS_INDEX: u32 = 15;
const MATH_TAN_INDEX: u32 = 16;
/// math import 之后才是 Injex 函数；导出/函数索引表依此偏移。
const MATH_IMPORT_COUNT: u32 = 8;

// 字符串内建 runtime import（纯计算，复用宿主字节逻辑）。
// 15 个标量 callee + 3 个 Vec 返回 callee；Vec ABI 见 docs/VEC_WASM_ABI_DESIGN.md。
const STR_MODULE: &str = "injex_str";
// import 顺序：0 fd_write，1..8 symbiosis，9..16 math，17..34 str。
const STR_STRLEN_INDEX: u32 = 17;
const STR_AT_INDEX: u32 = 18;
const STR_SLICE_INDEX: u32 = 19;
const STR_FIND_INDEX: u32 = 20;
const STR_TRIM_INDEX: u32 = 21;
const STR_PARSE_I32_INDEX: u32 = 22;
const STR_PARSE_I64_INDEX: u32 = 23;
const STR_PARSE_F64_INDEX: u32 = 24;
const STR_TOSTRING_I32_INDEX: u32 = 25;
const STR_TOSTRING_I64_INDEX: u32 = 26;
const STR_TOSTRING_U8_INDEX: u32 = 27;
const STR_TOSTRING_F64_INDEX: u32 = 28;
const STR_TOSTRING_BOOL_INDEX: u32 = 29;
const STR_ESCAPE_INDEX: u32 = 30;
const STR_UNESCAPE_INDEX: u32 = 31;
const STR_SPLIT_INDEX: u32 = 32;
const STR_BYTES_INDEX: u32 = 33;
const STR_FROM_BYTES_INDEX: u32 = 34;
const STR_IMPORT_COUNT: u32 = 18;

// host 结构化结果区（固定地址，host 写入 / wasm 读取）。
/// host_list 结果：Vec 描述符 {ptr,len,cap} + Process 数据 + name 槽。
const HOST_LIST_VEC: i32 = 180000;
/// host_attach/spawn 结果：Handle 结构 {pid:i64, id:i64} 的 wasm 地址（也是描述符指针）。
const HOST_HANDLE_SLOT: i32 = 195000;
/// handle_read 结果：Vec<u8> 描述符（数据区地址由 runtime 写入描述符）。
const HOST_READ_VEC: i32 = 196000;
/// Injex 函数的起始索引 = import 数量（1 WASI + 8 symbiosis + 8 math + 18 str）。
const INJEX_FUNC_BASE: u32 = 9 + MATH_IMPORT_COUNT + STR_IMPORT_COUNT;

// 内存布局：字符串区从 0 开始，每槽 256 字节（前 252 字节内容 + 4 字节长度）。
const STR_BASE: i32 = 0;
const STR_SLOT: i32 = MAX_STR_SLOT as i32 + 4;
const STR_LEN_OFFSET: i32 = MAX_STR_SLOT as i32;
const NUM_BUF: i32 = 24580;
// i64 最多 19 位十进制数字 + 1 个符号位 = 20 字节，留 24 字节余量。
const NUM_BUF_END: i32 = NUM_BUF + 24;
// 字符串拼接槽：静态池 64*256=16384 之后；32 个 256 字节槽轮转，
// 槽布局与静态字符串一致（前 252 字节内容 + 4 字节长度）。
const CONCAT_SP_ADDR: i32 = 16384;
const CONCAT_BASE: i32 = 16388;
const CONCAT_SLOT: i32 = STR_SLOT;
const CONCAT_SLOTS: i32 = 32;
const IOV_BASE: i32 = 28672;
const NWRITTEN: i32 = 32768;
/// symbiosis 字符串结果槽（host 写入内容 + 长度，布局同静态字符串槽）。
const HOST_STR_SLOT: i32 = 40960;
/// 字符串内建结果槽：host 写入 string 内容+长度，或标量（i32/i64/f64）的字节表示。
/// 位于 HOST_STR_SLOT(40960)+256 与 STRUCT 区(69632) 之间，不与其它固定槽重叠。
const STR_RESULT_SLOT: i32 = 60000;
/// 字符串值堆：Vec<string>.push / set 把临时结果槽的内容复制到独立槽，
/// 避免多个元素共享 STR_RESULT_SLOT / CONCAT 轮转槽导致串扰。
/// 单调 bump、不回收；放在高地址空闲带（所有固定槽之后），初值见 data section。
/// 超出 STR_HEAP_END 时抛可 catch 的 InvalidArgument，不再越界写或 trap。
const STR_HEAP_SP_ADDR: i32 = 400000;
const STR_HEAP_BASE: i32 = 400004;
const STR_HEAP_END: i32 = (MEMORY_PAGES as i32) * 65536;
const _: () = assert!(STR_HEAP_END == (MEMORY_PAGES as i32) * 65536);
/// string 内建结果的轮转槽池：避免每次调用都单调消耗 STR_HEAP。
const STR_BUILTIN_POOL_BASE: i32 = 60256;
const STR_BUILTIN_POOL_SLOTS: i32 = 32;
const STR_BUILTIN_POOL_SP_ADDR: i32 = 68448;
const _: () = assert!(STR_BUILTIN_POOL_BASE + STR_BUILTIN_POOL_SLOTS * STR_SLOT == STR_BUILTIN_POOL_SP_ADDR);
const _: () = assert!(STR_BUILTIN_POOL_SP_ADDR + 4 <= STRUCT_SP_ADDR);
/// Vec 返回的字符串内建结果区（方案 A，见 docs/VEC_WASM_ABI_DESIGN.md）：
/// descriptor {data_ptr,len,cap} 固定槽 + 元素数据区 + Vec<string> 的 256 字节槽区。
/// 放在 Vec 堆尾(266248) 与错误槽(300000) 之间，不与既有区重叠。
const STR_VEC_RESULT_SLOT: i32 = 270000;
#[allow(dead_code)] // 与 runtime 共享的布局常量，codegen 只读取 result slot。
const STR_VEC_DATA_BASE: i32 = 270016;
#[allow(dead_code)]
const STR_VEC_DATA_END: i32 = 278000;
#[allow(dead_code)]
const STR_VEC_STRING_BASE: i32 = 280000;
#[allow(dead_code)]
const STR_VEC_STRING_END: i32 = 299000;
const _: () = assert!(STR_VEC_STRING_BASE + (MAX_STR_VEC_SEGMENTS as i32) * STR_SLOT <= STR_VEC_STRING_END);
/// struct 实例区：SP 槽（4 字节）+ 实例堆。2 页共 131072 字节，预留 64 KiB。
/// 为 256 字节 string 槽的内建轮转池让位，整体上移约 4 KiB。
const STRUCT_SP_ADDR: i32 = 69632;
const STRUCT_BASE: i32 = 69636;
const STRUCT_END: i32 = 135172;
/// Vec 堆区：SP 槽 + 堆。放在 struct 区之后（需扩展内存页数）。
const VEC_SP_ADDR: i32 = 135172;
const VEC_BASE: i32 = 135176;
const VEC_END: i32 = 266248;
const _: () = assert!(VEC_END < STR_VEC_RESULT_SLOT);

// ---- 异常错误槽（v0.4 阶段 1）----
// 线性内存固定布局，codegen 与 runtime 共享。放在 Vec 区之后。
/// ERR_FLAG: i32，0 = 无待处理异常，非 0 = 正在传播。
const ERR_FLAG: i32 = 300000;
/// ERR_TYPE: i32，异常类型索引（struct id）。
const ERR_TYPE: i32 = 300004;
/// ERR_VALUE: i32，异常实例指针（struct 堆地址）。
const ERR_VALUE: i32 = 300008;
/// ERR_NAME: i32，类型名字符串槽指针（指向 strings 池中的静态槽）。
const ERR_NAME: i32 = 300012;
/// ERR_MSG: i32，message 字符串槽指针（指向异常实例 message 字段）。
const ERR_MSG: i32 = 300016;
/// 异常匹配位图表基址：每异常类 8 字节（u64），按 struct id 索引。
/// SetError 时用 type_id 查表得到位图，ErrorMatches 测位完成继承链匹配。
const ERR_MATCH_BITS_BASE: i32 = 300032;
/// Vec 下标越界用的静态消息槽（256 字节 string 槽，codegen 写入 data section）。
const VEC_OOB_MSG_SLOT: i32 = 301000;
/// Vec 下标越界用的最小异常实例槽：偏移 0 保存指向消息槽的指针。
const VEC_OOB_ERR_OBJ: i32 = 301256;
/// 字符串长度超限用的静态消息槽与最小异常实例槽。
const STR_LIMIT_MSG_SLOT: i32 = 301260;
const STR_LIMIT_ERR_OBJ: i32 = 301516;
/// 字符串值堆耗尽用的静态消息槽与最小异常实例槽。
const STR_HEAP_OOM_MSG_SLOT: i32 = 301520;
const STR_HEAP_OOM_ERR_OBJ: i32 = 301776;
const _: () = assert!(STR_HEAP_OOM_ERR_OBJ + 4 < 310000);

fn mask_i32_sink(sink: &mut InstructionSink<'_>, bits: u32, signed: bool) {
    if bits == 0 || bits >= 32 { return; }
    let mask = ((1u64 << bits) - 1) as u32 as i32;
    sink.i32_const(mask);
    sink.i32_and();
    if signed {
        let sign_bit = (1u32 << (bits - 1)) as i32;
        sink.i32_const(sign_bit);
        sink.i32_xor();
        sink.i32_const(sign_bit);
        sink.i32_sub();
    }
}

fn mask_i64_sink(sink: &mut InstructionSink<'_>, bits: u32, signed: bool) {
    if bits == 0 || bits >= 64 { return; }
    let mask = ((1u128 << bits) - 1) as u64 as i64;
    sink.i64_const(mask);
    sink.i64_and();
    if signed {
        let sign_bit = (1u128 << (bits - 1)) as u64 as i64;
        sink.i64_const(sign_bit);
        sink.i64_xor();
        sink.i64_const(sign_bit);
        sink.i64_sub();
    }
}

fn mask_scalar_sink(sink: &mut InstructionSink<'_>, shape: &(u32, bool)) {
    if shape.0 > 32 {
        mask_i64_sink(sink, shape.0, shape.1);
    } else {
        mask_i32_sink(sink, shape.0, shape.1);
    }
}

fn ir_val_type(ty: &IrType) -> ValType {
    match ty {
        IrType::I64 => ValType::I64,
        IrType::F64 => ValType::F64,
        _ => ValType::I32,
    }
}

fn memarg(align: u32, offset: u64) -> MemArg {
    MemArg {
        offset,
        align,
        target: MemArgTarget::Memory(0),
        ordering: None,
    }
}

fn err(msg: impl Into<String>) -> CodegenError {
    CodegenError { message: msg.into() }
}

/// math_* 内建的 runtime import 索引（与 emit_wasm 的 import 顺序一致）。
fn math_import_index(name: &str) -> Option<u32> {
    match name {
        "math_sqrt" => Some(MATH_SQRT_INDEX),
        "math_pow" => Some(MATH_POW_INDEX),
        "math_abs" => Some(MATH_ABS_INDEX),
        "math_floor" => Some(MATH_FLOOR_INDEX),
        "math_ceil" => Some(MATH_CEIL_INDEX),
        "math_sin" => Some(MATH_SIN_INDEX),
        "math_cos" => Some(MATH_COS_INDEX),
        "math_tan" => Some(MATH_TAN_INDEX),
        _ => None,
    }
}

/// 字符串内建的 runtime import 索引（与 emit_wasm 的 import 顺序一致）。
/// Vec 返回的 callee 不在本表，遇到时由调用点给出清晰错误。
fn str_import_index(name: &str) -> Option<u32> {
    match name {
        "strlen" => Some(STR_STRLEN_INDEX),
        "str_at" => Some(STR_AT_INDEX),
        "str_slice" => Some(STR_SLICE_INDEX),
        "str_find" => Some(STR_FIND_INDEX),
        "str_trim" => Some(STR_TRIM_INDEX),
        "parse_i32" => Some(STR_PARSE_I32_INDEX),
        "parse_i64" => Some(STR_PARSE_I64_INDEX),
        "parse_f64" => Some(STR_PARSE_F64_INDEX),
        "to_string_i32" => Some(STR_TOSTRING_I32_INDEX),
        "to_string_i64" => Some(STR_TOSTRING_I64_INDEX),
        "to_string_u8" => Some(STR_TOSTRING_U8_INDEX),
        "to_string_f64" => Some(STR_TOSTRING_F64_INDEX),
        "to_string_bool" => Some(STR_TOSTRING_BOOL_INDEX),
        "str_escape" => Some(STR_ESCAPE_INDEX),
        "str_unescape" => Some(STR_UNESCAPE_INDEX),
        "str_split" => Some(STR_SPLIT_INDEX),
        "str_bytes" => Some(STR_BYTES_INDEX),
        "str_from_bytes" => Some(STR_FROM_BYTES_INDEX),
        _ => None,
    }
}

/// main 与非 void 函数在 WASM 层的结果类型：
/// - `main` 始终 i32（退出码）；
/// - void 函数无结果；
/// - f64 函数直接返回 F64；
/// - 其它非 void 函数沿用既有 i32 占位语义（含 i64 兼容）。
fn result_val_type(f: &IxFunction) -> Option<ValType> {
    if f.name == "main" {
        Some(ValType::I32)
    } else if f.ret == IrType::Void {
        None
    } else {
        Some(ir_val_type(&f.ret))
    }
}

fn has_result(f: &IxFunction) -> bool {
    result_val_type(f).is_some()
}

/// 异常/无显式返回路径按函数签名压入正确的兜底返回值。
fn operand_is_long_literal(op: &Operand, ix: &IxModule) -> bool {
    matches!(op, Operand::Str(idx) if ix.strings.get(*idx).is_some_and(|s| s.len() > MAX_STR_SLOT))
}

fn instr_uses_long_literal(instr: &Instr, ix: &IxModule) -> bool {
    match instr {
        Instr::Store { val, .. } | Instr::Unary { val, .. } | Instr::FieldLoad { base: val, .. }
        | Instr::StructCopy { src: val, .. } | Instr::Cast { val, .. } => {
            operand_is_long_literal(val, ix)
        }
        Instr::Bin { lhs, rhs, .. } => {
            operand_is_long_literal(lhs, ix) || operand_is_long_literal(rhs, ix)
        }
        Instr::Call { args, .. } | Instr::StructNew { fields: args, .. }
        | Instr::VecNew { items: args, .. } => args.iter().any(|a| operand_is_long_literal(a, ix)),
        Instr::FieldStore { base, val, .. } => {
            operand_is_long_literal(base, ix) || operand_is_long_literal(val, ix)
        }
        Instr::VecLen { base, .. } => operand_is_long_literal(base, ix),
        Instr::VecGet { base, index, .. } | Instr::VecSet { base, index, .. } => {
            operand_is_long_literal(base, ix) || operand_is_long_literal(index, ix)
        }
        Instr::VecPush { base, item, .. } => {
            operand_is_long_literal(base, ix) || operand_is_long_literal(item, ix)
        }
        Instr::SetError { value, .. } => operand_is_long_literal(value, ix),
        _ => false,
    }
}

fn function_uses_long_literal(f: &IxFunction, ix: &IxModule) -> bool {
    f.blocks.iter().any(|b| {
        b.instrs.iter().any(|i| instr_uses_long_literal(i, ix))
            || matches!(&b.term, Some(Terminator::Ret(Some(op))) if operand_is_long_literal(op, ix))
            || matches!(&b.term, Some(Terminator::CondBr { cond, .. }) if operand_is_long_literal(cond, ix))
            || matches!(&b.term, Some(Terminator::Throw { value, .. }) if operand_is_long_literal(value, ix))
    })
}

fn emit_invalid_argument_return(
    ix: &IxModule,
    f: &IxFunction,
    _locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
    msg_slot: i32,
    err_obj: i32,
) -> Result<(), CodegenError> {
    let invalid_id = ix
        .structs
        .iter()
        .position(|s| s.name == "InvalidArgument")
        .ok_or_else(|| err("缺少内置异常类 InvalidArgument"))?;
    let name_id = ix
        .exception_name_string_ids
        .get(invalid_id)
        .copied()
        .ok_or_else(|| err("InvalidArgument 缺少类型名字符串"))?;
    sink.i32_const(ERR_VALUE);
    sink.i32_const(err_obj);
    sink.i32_store(memarg(2, 0));
    sink.i32_const(ERR_TYPE);
    sink.i32_const(invalid_id as i32);
    sink.i32_store(memarg(2, 0));
    sink.i32_const(ERR_MSG);
    sink.i32_const(msg_slot);
    sink.i32_store(memarg(2, 0));
    sink.i32_const(ERR_NAME);
    sink.i32_const(STR_BASE + (name_id as i32) * STR_SLOT);
    sink.i32_store(memarg(2, 0));
    sink.i32_const(ERR_FLAG);
    sink.i32_const(1);
    sink.i32_store(memarg(2, 0));
    emit_default_result(f, sink);
    sink.return_();
    Ok(())
}

fn emit_str_heap_check(
    f: &IxFunction,
    ix: &IxModule,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
) -> Result<(), CodegenError> {
    sink.local_get(locals.tmp_newptr);
    sink.i32_const(STR_SLOT);
    sink.i32_add();
    sink.i32_const(STR_HEAP_END);
    sink.i32_gt_u();
    sink.if_(BlockType::Empty);
    emit_invalid_argument_return(
        ix, f, locals, sink, STR_HEAP_OOM_MSG_SLOT, STR_HEAP_OOM_ERR_OBJ,
    )?;
    sink.end();
    Ok(())
}

fn build_string_slot(msg: &str) -> Vec<u8> {
    let mut slot = vec![0u8; STR_SLOT as usize];
    let bytes = msg.as_bytes();
    debug_assert!(bytes.len() <= MAX_STR_SLOT);
    let len = bytes.len().min(MAX_STR_SLOT);
    slot[..len].copy_from_slice(&bytes[..len]);
    slot[STR_LEN_OFFSET as usize..STR_LEN_OFFSET as usize + 4]
        .copy_from_slice(&(len as u32).to_le_bytes());
    slot
}

fn emit_default_result(f: &IxFunction, sink: &mut InstructionSink<'_>) {
    match result_val_type(f) {
        Some(ValType::I32) => { sink.i32_const(0); }
        Some(ValType::I64) => { sink.i64_const(0); }
        Some(ValType::F64) => { sink.f64_const(Ieee64::from(0.0f64)); }
        Some(_) => unreachable!(),
        None => {}
    }
}

/// 将 IxIR 模块编码为 wasm32-wasi 二进制。
pub fn emit_wasm(ix: &IxModule) -> Result<Vec<u8>, CodegenError> {
    if (ix.strings.len() as i32) * STR_SLOT > CONCAT_SP_ADDR {
        return Err(err("字符串常量过多：静态字符串区与拼接槽重叠"));
    }
    let mut module = WasmModule::new();

    // 类型段：
    //   type 0 = fd_write；type 1 = 旧统一 (i32,i32,i32,i32)->i32；
    //   type 2 = host_list(result_slot:i32)->i32；
    //   type 3 = host_attach(pid:i64, result_slot:i32)->i32；
    //   type 4 = host_spawn(path:i32, result_slot:i32)->i32；
    //   type 5 = handle_read/write(handle:i32, addr:i64, len:i64, slot:i32)->i32；
    //   type 6 = handle_stat/inject(handle:i32, slot:i32, _:i32, _:i32)->i32；
    //   type 7 = math_* 一元 (f64)->f64（ injex_math import ）；
    //   type 8 = math_pow (f64,f64)->f64。
    //   type 9..13 = 字符串内建 import（injex_str）：统一返回 i32 错误标志（0=成功），
    //     结果写 result_slot；string 参数传槽指针，标量按值传。
    //     type 9 = str_simple (result, arg)->i32；
    //     type 10 = str3 (result, a, b)->i32；
    //     type 11 = str4 (result, a, b, c)->i32；
    //     type 12 = str_i64 (result, i64)->i32；
    //     type 13 = str_f64 (result, f64)->i32。
    let mut types = TypeSection::new();
    types.ty().function([ValType::I32; 4], [ValType::I32]); // 0 fd_write
    types.ty().function([ValType::I32; 4], [ValType::I32]); // 1 统一旧签名
    types.ty().function([ValType::I32], [ValType::I32]); // 2 host_list
    types.ty().function([ValType::I64, ValType::I32], [ValType::I32]); // 3 host_attach
    types.ty().function([ValType::I32, ValType::I32], [ValType::I32]); // 4 host_spawn
    types.ty().function([ValType::I32, ValType::I64, ValType::I64, ValType::I32], [ValType::I32]); // 5 read/write
    types.ty().function([ValType::I32, ValType::I32, ValType::I32, ValType::I32], [ValType::I32]); // 6 stat/inject
    types.ty().function([ValType::F64], [ValType::F64]); // 7 math_* 一元
    types.ty().function([ValType::F64, ValType::F64], [ValType::F64]); // 8 math_pow
    types.ty().function([ValType::I32, ValType::I32], [ValType::I32]); // 9 str_simple
    types.ty().function([ValType::I32, ValType::I32, ValType::I32], [ValType::I32]); // 10 str3
    types.ty().function([ValType::I32; 4], [ValType::I32]); // 11 str4
    types.ty().function([ValType::I32, ValType::I64], [ValType::I32]); // 12 str_i64
    types.ty().function([ValType::I32, ValType::F64], [ValType::I32]); // 13 str_f64
    let injex_type_base = 14;
    for f in &ix.functions {
        let params: Vec<ValType> = f.param_types.iter().map(ir_val_type).collect();
        let results: Vec<ValType> = result_val_type(f).into_iter().collect();
        types.ty().function(params, results);
    }
    module.section(&types);

    let mut imports = ImportSection::new();
    imports.import("wasi_snapshot_preview1", "fd_write", EntityType::Function(0));
    imports.import(SYMBIOSIS_MODULE, "host_list", EntityType::Function(2));
    imports.import(SYMBIOSIS_MODULE, "host_attach", EntityType::Function(3));
    imports.import(SYMBIOSIS_MODULE, "host_spawn", EntityType::Function(4));
    imports.import(SYMBIOSIS_MODULE, "handle_read", EntityType::Function(5));
    imports.import(SYMBIOSIS_MODULE, "handle_write", EntityType::Function(5));
    imports.import(SYMBIOSIS_MODULE, "handle_stat", EntityType::Function(6));
    imports.import(SYMBIOSIS_MODULE, "inject_library", EntityType::Function(6));
    imports.import(SYMBIOSIS_MODULE, "net_request", EntityType::Function(1));
    // math_* 紧跟 9 个既有 import；顺序与 MATH_*_INDEX 常量一致。
    imports.import(MATH_MODULE, "math_sqrt", EntityType::Function(7));
    imports.import(MATH_MODULE, "math_pow", EntityType::Function(8));
    imports.import(MATH_MODULE, "math_abs", EntityType::Function(7));
    imports.import(MATH_MODULE, "math_floor", EntityType::Function(7));
    imports.import(MATH_MODULE, "math_ceil", EntityType::Function(7));
    imports.import(MATH_MODULE, "math_sin", EntityType::Function(7));
    imports.import(MATH_MODULE, "math_cos", EntityType::Function(7));
    imports.import(MATH_MODULE, "math_tan", EntityType::Function(7));
    // 字符串内建：顺序与 STR_*_INDEX 常量一致；type 9..13 见类型段说明。
    imports.import(STR_MODULE, "strlen", EntityType::Function(9));
    imports.import(STR_MODULE, "str_at", EntityType::Function(10));
    imports.import(STR_MODULE, "str_slice", EntityType::Function(11));
    imports.import(STR_MODULE, "str_find", EntityType::Function(10));
    imports.import(STR_MODULE, "str_trim", EntityType::Function(9));
    imports.import(STR_MODULE, "parse_i32", EntityType::Function(9));
    imports.import(STR_MODULE, "parse_i64", EntityType::Function(9));
    imports.import(STR_MODULE, "parse_f64", EntityType::Function(9));
    imports.import(STR_MODULE, "to_string_i32", EntityType::Function(9));
    imports.import(STR_MODULE, "to_string_i64", EntityType::Function(12));
    imports.import(STR_MODULE, "to_string_u8", EntityType::Function(9));
    imports.import(STR_MODULE, "to_string_f64", EntityType::Function(13));
    imports.import(STR_MODULE, "to_string_bool", EntityType::Function(9));
    imports.import(STR_MODULE, "str_escape", EntityType::Function(9));
    imports.import(STR_MODULE, "str_unescape", EntityType::Function(9));
    imports.import(STR_MODULE, "str_split", EntityType::Function(10));
    imports.import(STR_MODULE, "str_bytes", EntityType::Function(9));
    imports.import(STR_MODULE, "str_from_bytes", EntityType::Function(9));
    module.section(&imports);

    let mut func_section = FunctionSection::new();
    for i in 0..ix.functions.len() {
        // Injex 函数类型索引 = 9 + 函数序号（0..8 为 host/math 类型）。
        func_section.function(injex_type_base + i as u32);
    }
    module.section(&func_section);

    let mut memory = MemorySection::new();
    memory.memory(MemoryType {
        minimum: MEMORY_PAGES,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    module.section(&memory);

    let mut exports = ExportSection::new();
    for (i, f) in ix.functions.iter().enumerate() {
        exports.export(&f.name, ExportKind::Func, INJEX_FUNC_BASE + i as u32);
    }
    // WASI preview1 要求线性内存以 "memory" 导出。
    exports.export("memory", ExportKind::Memory, 0);
    module.section(&exports);

    let func_indices = function_indices(ix);
    let mut code = CodeSection::new();
    for f in &ix.functions {
        code.function(&encode_function(f, &ix.globals, &func_indices, ix)?);
    }
    module.section(&code);

    // 字符串常量：每槽 [252 字节内容][4 字节小端长度]。
    // Data section (id 11) 必须在 Code section (id 10) 之后。
    let mut data = DataSection::new();
    // struct bump 分配器 SP 初值 = STRUCT_BASE（小端 i32）。
    data.active(0, &ConstExpr::i32_const(STRUCT_SP_ADDR), STRUCT_BASE.to_le_bytes());
    // Vec bump 分配器 SP 初值 = VEC_BASE。
    data.active(0, &ConstExpr::i32_const(VEC_SP_ADDR), VEC_BASE.to_le_bytes());
    // 字符串拼接槽轮转计数器初值。
    data.active(0, &ConstExpr::i32_const(CONCAT_SP_ADDR), 0i32.to_le_bytes());
    // 字符串值堆 bump 指针初值。
    data.active(0, &ConstExpr::i32_const(STR_HEAP_SP_ADDR), STR_HEAP_BASE.to_le_bytes());
    // string 内建结果轮转槽计数器初值。
    data.active(0, &ConstExpr::i32_const(STR_BUILTIN_POOL_SP_ADDR), 0i32.to_le_bytes());
    // 异常匹配位图表：每个 struct 槽 8 字节（u64 小端）。异常类预计算自身+
    // 祖先的 bit；非异常类为 0。SetError/ErrorMatches 按 struct id 查表。
    for (idx, bits) in ix.exception_match_bits.iter().enumerate() {
        data.active(
            0,
            &ConstExpr::i32_const(ERR_MATCH_BITS_BASE + (idx as i32) * 8),
            bits.to_le_bytes(),
        );
    }
    // 固定异常：静态消息槽 + 最小异常实例（message 字段指向消息槽）。
    for (slot, err_obj, msg) in [
        (VEC_OOB_MSG_SLOT, VEC_OOB_ERR_OBJ, "Vec 下标越界"),
        (STR_LIMIT_MSG_SLOT, STR_LIMIT_ERR_OBJ, "string 长度超过 252 字节上限"),
        (STR_HEAP_OOM_MSG_SLOT, STR_HEAP_OOM_ERR_OBJ, "string 值堆耗尽"),
    ] {
        data.active(0, &ConstExpr::i32_const(slot), build_string_slot(msg));
        data.active(
            0,
            &ConstExpr::i32_const(err_obj),
            (slot as u32).to_le_bytes(),
        );
    }

    for (idx, s) in ix.strings.iter().enumerate() {
        let base = STR_BASE + (idx as i32) * STR_SLOT;
        // 超长字面量仍按槽宽截断存放；函数入口的守卫会在使用前抛
        // InvalidArgument，避免越界覆盖相邻槽。
        let mut bytes = vec![0u8; STR_SLOT as usize];
        let len = s.len().min(MAX_STR_SLOT);
        bytes[..len].copy_from_slice(&s.as_bytes()[..len]);
        bytes[STR_LEN_OFFSET as usize..STR_LEN_OFFSET as usize + 4]
            .copy_from_slice(&(len as u32).to_le_bytes());
        data.active(0, &ConstExpr::i32_const(base), bytes);
    }
    module.section(&data);

    Ok(module.finish())
}

fn function_indices(ix: &IxModule) -> HashMap<String, u32> {
    ix.functions
        .iter()
        .enumerate()
        .map(|(i, f)| (f.name.clone(), INJEX_FUNC_BASE + i as u32))
        .collect()
}

struct LocalMap {
    regs: HashMap<VarId, u32>,
    decls: Vec<(u32, ValType)>,
    next: u32,
    // print 辅助用的临时 local
    tmp_val: u32,
    /// i64 打印用的临时 local（I64 类型，tmp_val 是 I32 存不下）。
    tmp_val_i64: u32,
    /// f64 打印/运算用的临时 local：待打印值、缩放后的定点值、小数部分。
    tmp_val_f64: u32,
    tmp_scaled_f64: u32,
    tmp_frac_i64: u32,
    tmp_quot_i64: u32,
    tmp_pos: u32,
    tmp_start: u32,
    tmp_neg: u32,
    tmp_base: u32,
    tmp_len: u32,
    /// struct 分配器临时指针（源指针，不可被分配器覆盖）。
    tmp_struct: u32,
    /// struct 分配器内部临时（old_sp）。
    tmp_alloc: u32,
    /// Vec 操作临时（元素指针 / 下标）。
    tmp_vec: u32,
    /// Vec 扩容临时：cap / 新 cap / 新数据指针 / 旧数据指针。
    tmp_cap: u32,
    tmp_newcap: u32,
    tmp_newptr: u32,
    tmp_oldptr: u32,
    /// 字符串拼接临时：lhs 槽 / rhs 槽 / 目标槽 / 两侧长度 / 总长（后复用为拷贝下标）。
    tmp_cat_lhs: u32,
    tmp_cat_rhs: u32,
    tmp_cat_dst: u32,
    tmp_cat_len: u32,
    tmp_cat_i: u32,
    tmp_cat_total: u32,
    /// 状态机 CFG 发射用的程序计数器（当前 IR 块索引）。
    pc: u32,
}

impl LocalMap {
    fn new(param_count: usize) -> Self {
        let mut decls = Vec::new();
        let mut next = param_count as u32;
        let tmp_val_f64 = next;
        next += 1;
        let tmp_scaled_f64 = next;
        next += 1;
        let tmp_frac_i64 = next;
        next += 1;
        let tmp_quot_i64 = next;
        next += 1;
        let tmp_val = next;
        next += 1;
        let tmp_val_i64 = next;
        next += 1;
        let tmp_pos = next;
        next += 1;
        let tmp_start = next;
        next += 1;
        let tmp_neg = next;
        next += 1;
        let tmp_base = next;
        next += 1;
        let tmp_len = next;
        next += 1;
        let tmp_struct = next;
        next += 1;
        let tmp_alloc = next;
        next += 1;
        let tmp_vec = next;
        next += 1;
        let tmp_cap = next;
        next += 1;
        let tmp_newcap = next;
        next += 1;
        let tmp_newptr = next;
        next += 1;
        let tmp_oldptr = next;
        next += 1;
        let tmp_cat_lhs = next;
        next += 1;
        let tmp_cat_rhs = next;
        next += 1;
        let tmp_cat_dst = next;
        next += 1;
        let tmp_cat_len = next;
        next += 1;
        let tmp_cat_i = next;
        next += 1;
        let tmp_cat_total = next;
        next += 1;
        let pc = next;
        next += 1;
        // local 索引顺序须与上面分配顺序一致：2 个 F64 + 小数部分/取商 2 个 I64
        // + tmp_val(I32) + tmp_val_i64(I64)，其余 19 个 I32。
        decls.push((1, ValType::F64));
        decls.push((1, ValType::F64));
        decls.push((1, ValType::I64));
        decls.push((1, ValType::I64));
        decls.push((1, ValType::I32));
        decls.push((1, ValType::I64));
        decls.push((19, ValType::I32));
        Self {
            regs: HashMap::new(),
            decls,
            next,
            tmp_val_f64,
            tmp_scaled_f64,
            tmp_frac_i64,
            tmp_quot_i64,
            tmp_val,
            tmp_val_i64,
            tmp_pos,
            tmp_start,
            tmp_neg,
            tmp_base,
            tmp_len,
            tmp_struct,
            tmp_alloc,
            tmp_vec,
            tmp_cap,
            tmp_newcap,
            tmp_newptr,
            tmp_oldptr,
            tmp_cat_lhs,
            tmp_cat_rhs,
            tmp_cat_dst,
            tmp_cat_len,
            tmp_cat_i,
            tmp_cat_total,
            pc,
        }
    }

    fn register_typed(&mut self, id: VarId, ty: ValType) {
        let idx = self.next;
        self.next += 1;
        self.decls.push((1, ty));
        self.regs.insert(id, idx);
    }

    fn get(&self, id: VarId) -> Result<u32, CodegenError> {
        self.regs
            .get(&id)
            .copied()
            .ok_or_else(|| err(format!("未分配 local v{}", id)))
    }
}

fn encode_function(
    f: &IxFunction,
    globals: &[Global],
    func_indices: &HashMap<String, u32>,
    ix: &IxModule,
) -> Result<WasmFunction, CodegenError> {
    let mut locals = LocalMap::new(f.params.len());
    for (n, id) in f.param_ids.iter().enumerate() {
        locals.regs.insert(*id, n as u32);
    }
    // 全局变量在每个函数入口初始化为独立副本（v0.1 语义足够）。
    for g in globals {
        locals.register_typed(g.id, ir_val_type(&g.ty));
    }
    for b in &f.blocks {
        for instr in &b.instrs {
            let result: Option<(VarId, ValType)> = match instr {
                Instr::Alloca { id, ty, .. } | Instr::Load { id, ty, .. } => {
                    Some((*id, ir_val_type(ty)))
                }
                Instr::Bin { id, ty, .. } | Instr::Unary { id, ty, .. } => {
                    Some((*id, ir_val_type(ty)))
                }
                Instr::FieldLoad { id, ty, .. } => Some((*id, ir_val_type(ty))),
                Instr::VecGet { id, elem_ty, .. } => Some((*id, ir_val_type(elem_ty))),
                Instr::Call { id: Some(id), ty, .. } => Some((*id, ir_val_type(ty))),
                Instr::Cast { id, op, .. } => Some((*id, ir_val_type(&op.result_type()))),
                Instr::StructNew { id, .. }
                | Instr::StructCopy { id, .. }
                | Instr::VecNew { id, .. }
                | Instr::VecLen { id, .. }
                | Instr::IsError { id, .. }
                | Instr::ErrorMatches { id, .. }
                | Instr::BindCaught { id, .. } => Some((*id, ValType::I32)),
                _ => None,
            };
            if let Some((id, vt)) = result {
                if !locals.regs.contains_key(&id) {
                    locals.register_typed(id, vt);
                }
            }
        }
    }

    let mut wasm_func = WasmFunction::new(locals.decls.clone());
    {
        let mut sink = wasm_func.instructions();
        if function_uses_long_literal(f, ix)
            || globals.iter().any(|g| operand_is_long_literal(&g.init, ix))
        {
            emit_invalid_argument_return(
                ix, f, &locals, &mut sink, STR_LIMIT_MSG_SLOT, STR_LIMIT_ERR_OBJ,
            )?;
        }
        for g in globals {
            lower_operand(&g.init, &locals, &mut sink)?;
            sink.local_set(locals.get(g.id)?);
        }
        let index = index_blocks(f);
        if function_uses_exceptions(f) {
            emit_state_machine(f, &index, &locals, &mut sink, func_indices, ix)?;
        } else {
            emit_from(f, &index, &locals, &mut sink, func_indices, &mut Vec::new(), ix)?;
        }
        emit_default_result(f, &mut sink);
        sink.end();
    }
    Ok(wasm_func)
}

fn index_blocks(f: &IxFunction) -> HashMap<BlockId, usize> {
    f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect()
}

/// 函数是否使用了异常指令/终止符。含异常的函数改由状态机发射器处理，
/// 因为其 CFG 含非合流跳转，无法用 emit_from 的结构化模式重建。
fn function_uses_exceptions(f: &IxFunction) -> bool {
    f.blocks.iter().any(|b| {
        b.instrs.iter().any(|i| matches!(
            i,
            Instr::SetError { .. }
                | Instr::IsError { .. }
                | Instr::ClearError
                | Instr::ErrorMatches { .. }
                | Instr::BindCaught { .. }
        )) || matches!(b.term, Some(Terminator::Throw { .. }) | Some(Terminator::Rethrow))
    })
}

/// 状态机式 CFG 发射器：把每个 IR 基本块包装为 `if (pc == idx)`，
/// 终止符只更新 `pc` 并回到分发循环。可表达任意（含非合流/回边）CFG。
/// 正常函数不走此路径，避免影响既有 if/while 结构化发射与性能。
fn emit_state_machine(
    f: &IxFunction,
    index: &HashMap<BlockId, usize>,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
    func_indices: &HashMap<String, u32>,
    ix: &IxModule,
) -> Result<(), CodegenError> {
    // pc = 入口块（块 0 的物理索引）。
    let entry = *index.get(&0).ok_or_else(|| err("状态机缺少入口块"))?;
    sink.i32_const(entry as i32);
    sink.local_set(locals.pc);
    sink.loop_(BlockType::Empty);
    for b in &f.blocks {
        let phys = *index.get(&b.id).ok_or_else(|| err("状态机块索引缺失"))?;
        sink.local_get(locals.pc);
        sink.i32_const(phys as i32);
        sink.i32_eq();
        sink.if_(BlockType::Empty);
        for instr in &b.instrs {
            encode_instr(f, instr, locals, sink, func_indices, ix)?;
        }
        match &b.term {
            Some(Terminator::Ret(op)) => {
                if has_result(f) {
                    match op {
                        Some(o) => lower_operand(o, locals, sink)?,
                        None => emit_default_result(f, sink),
                    }
                }
                sink.return_();
            }
            Some(Terminator::Br(target)) => {
                let t = *index.get(target).ok_or_else(|| err("Br 目标不存在"))?;
                sink.i32_const(t as i32);
                sink.local_set(locals.pc);
                sink.br(1);
            }
            Some(Terminator::CondBr { cond, then_bb, else_bb }) => {
                let t = *index.get(then_bb).ok_or_else(|| err("then 分支不存在"))?;
                let e = *index.get(else_bb).ok_or_else(|| err("else 分支不存在"))?;
                lower_operand(cond, locals, sink)?;
                sink.if_(BlockType::Empty);
                sink.i32_const(t as i32);
                sink.local_set(locals.pc);
                sink.else_();
                sink.i32_const(e as i32);
                sink.local_set(locals.pc);
                sink.end();
                sink.br(1);
            }
            Some(Terminator::Throw { .. }) | Some(Terminator::Rethrow) => {
                // 错误槽已由 SetError 填好；按函数签名压入正确的占位返回值。
                emit_default_result(f, sink);
                sink.return_();
            }
            None => {}
        }
        sink.end(); // if (pc == phys)
    }
    // 非法 pc：不应发生。
    sink.unreachable();
    sink.end(); // loop
    Ok(())
}

fn emit_from(
    f: &IxFunction,
    index: &HashMap<BlockId, usize>,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
    func_indices: &HashMap<String, u32>,
    visited: &mut Vec<usize>,
    ix: &IxModule,
) -> Result<(), CodegenError> {
    let mut idx = 0;
    loop {
        if idx >= f.blocks.len() || visited.contains(&idx) {
            return Ok(());
        }
        visited.push(idx);
        let b = &f.blocks[idx];
        for instr in &b.instrs {
            encode_instr(f, instr, locals, sink, func_indices, ix)?;
        }

        match &b.term {
            Some(Terminator::Ret(op)) => {
                if has_result(f) {
                    match op {
                        Some(o) => lower_operand(o, locals, sink)?,
                        None => emit_default_result(f, sink),
                    }
                }
                sink.return_();
                return Ok(());
            }
            Some(Terminator::Br(target)) => {
                let t_idx = *index.get(target).ok_or_else(|| err("Br 目标不存在"))?;
                // while 模式：当前块 Br(cond)，cond CondBr(body, after)，body Br(cond)。
                if let Some(Terminator::CondBr { cond, then_bb, else_bb }) = &f.blocks[t_idx].term {
                    if let (Some(&body_idx), Some(&after_idx)) =
                        (index.get(then_bb), index.get(else_bb))
                    {
                        if br_target(&f.blocks[body_idx].term) == Some(*target) {
                            sink.block(BlockType::Empty);
                            sink.loop_(BlockType::Empty);
                            for instr in &f.blocks[t_idx].instrs {
                                encode_instr(f, instr, locals, sink, func_indices, ix)?;
                            }
                            lower_operand(cond, locals, sink)?;
                            sink.i32_eqz();
                            sink.br_if(1); // 条件为假 → 退出 block
                            for instr in &f.blocks[body_idx].instrs {
                                encode_instr(f, instr, locals, sink, func_indices, ix)?;
                            }
                            sink.br(0); // 回到 loop 判条件
                            sink.end(); // loop
                            sink.end(); // block
                            visited.push(t_idx);
                            visited.push(body_idx);
                            idx = after_idx;
                            continue;
                        }
                    }
                }
                idx = t_idx;
                continue;
            }
            Some(Terminator::CondBr { cond, then_bb, else_bb }) => {
                let t_idx = *index.get(then_bb).ok_or_else(|| err("then 分支不存在"))?;
                let e_idx = *index.get(else_bb).ok_or_else(|| err("else 分支不存在"))?;
                let m1 = br_target(&f.blocks[t_idx].term);
                let m2 = br_target(&f.blocks[e_idx].term);
                if let Some(merge_id) = m1.filter(|_| m1 == m2) {
                    lower_operand(cond, locals, sink)?;
                    sink.if_(BlockType::Empty);
                    for instr in &f.blocks[t_idx].instrs {
                        encode_instr(f, instr, locals, sink, func_indices, ix)?;
                    }
                    visited.push(t_idx);
                    sink.else_();
                    for instr in &f.blocks[e_idx].instrs {
                        encode_instr(f, instr, locals, sink, func_indices, ix)?;
                    }
                    visited.push(e_idx);
                    sink.end();
                    idx = *index.get(&merge_id).ok_or_else(|| err("merge 块不存在"))?;
                    continue;
                }
                return Err(err("WASM：无法识别的条件控制流模式"));
            }
            Some(Terminator::Throw { .. }) | Some(Terminator::Rethrow) => {
                return Err(err("WASM：异常终止符尚未实现"));
            }
            None => return Ok(()),
        }
    }
}

/// 在 struct 堆区分配 `size` 字节，结果指针留在 WASM 栈上。
/// SP 单调增长；越界时触发 `unreachable` trap（v0.3 无所有权/回收）。
fn emit_struct_alloc(size: i32, locals: &LocalMap, sink: &mut InstructionSink<'_>) {
    // old_sp = load(STRUCT_SP_ADDR)
    sink.i32_const(STRUCT_SP_ADDR);
    sink.i32_load(memarg(2, 0));
    sink.local_set(locals.tmp_alloc);
    // if old_sp + size > STRUCT_END -> unreachable
    sink.local_get(locals.tmp_alloc);
    sink.i32_const(size);
    sink.i32_add();
    sink.i32_const(STRUCT_END);
    sink.i32_gt_u();
    sink.if_(BlockType::Empty);
    sink.unreachable();
    sink.end();
    // SP = old_sp + size
    sink.i32_const(STRUCT_SP_ADDR);
    sink.local_get(locals.tmp_alloc);
    sink.i32_const(size);
    sink.i32_add();
    sink.i32_store(memarg(2, 0));
    // 结果 = old_sp
    sink.local_get(locals.tmp_alloc);
}

/// Vec 堆分配：从 VEC_SP 分配 size 字节，结果指针留在栈上。
fn emit_vec_alloc(size: i32, locals: &LocalMap, sink: &mut InstructionSink<'_>) {
    sink.i32_const(VEC_SP_ADDR);
    sink.i32_load(memarg(2, 0));
    sink.local_set(locals.tmp_alloc);
    sink.local_get(locals.tmp_alloc);
    sink.i32_const(size);
    sink.i32_add();
    sink.i32_const(VEC_END);
    sink.i32_gt_u();
    sink.if_(BlockType::Empty);
    sink.unreachable();
    sink.end();
    sink.i32_const(VEC_SP_ADDR);
    sink.local_get(locals.tmp_alloc);
    sink.i32_const(size);
    sink.i32_add();
    sink.i32_store(memarg(2, 0));
    sink.local_get(locals.tmp_alloc);
}

/// Vec 堆分配（动态大小）：从栈顶取 size 字节，从 VEC_SP 分配，结果指针留在栈顶。
/// 供 VecPush 扩容使用（大小在运行时已知，非编译期常量）。
fn emit_vec_alloc_dynamic(locals: &LocalMap, sink: &mut InstructionSink<'_>) {
    // size 在栈顶 -> tmp_newcap 之后用 tmp_vec 暂存分配大小（此处复用 tmp_alloc 前的栈值）。
    // 先把 size 从栈移到 tmp_len 之外的独立位置：用 tmp_newptr 承载输入 size（随后会被结果覆盖）。
    sink.local_set(locals.tmp_base);
    // old_sp = load(VEC_SP_ADDR)
    sink.i32_const(VEC_SP_ADDR);
    sink.i32_load(memarg(2, 0));
    sink.local_set(locals.tmp_alloc);
    // if old_sp + size > VEC_END -> unreachable
    sink.local_get(locals.tmp_alloc);
    sink.local_get(locals.tmp_base);
    sink.i32_add();
    sink.i32_const(VEC_END);
    sink.i32_gt_u();
    sink.if_(BlockType::Empty);
    sink.unreachable();
    sink.end();
    // SP = old_sp + size
    sink.i32_const(VEC_SP_ADDR);
    sink.local_get(locals.tmp_alloc);
    sink.local_get(locals.tmp_base);
    sink.i32_add();
    sink.i32_store(memarg(2, 0));
    // 结果 = old_sp
    sink.local_get(locals.tmp_alloc);
}

/// 元素字节大小：所有元素在 wasm 中以 4 字节槽承载（i64 用 8 字节）。
fn elem_size(elem: &IrType) -> i32 {
    match elem {
        IrType::I64 | IrType::F64 => 8,
        _ => 4,
    }
}

fn br_target(term: &Option<Terminator>) -> Option<BlockId> {
    match term {
        Some(Terminator::Br(t)) => Some(*t),
        _ => None,
    }
}

/// 栈顶为 [lhs 槽, rhs 槽]：弹出后做真正的字符串拼接，压入结果槽 offset。
/// 任一侧或结果超过 252 字节时抛 InvalidArgument，不再静默截断。
fn emit_str_concat(
    f: &IxFunction,
    ix: &IxModule,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
) -> Result<(), CodegenError> {
    sink.local_set(locals.tmp_cat_rhs);
    sink.local_set(locals.tmp_cat_lhs);

    // tmp_cat_len = lhs 长度，tmp_cat_i = rhs 长度。
    sink.local_get(locals.tmp_cat_lhs);
    sink.i32_const(STR_LEN_OFFSET);
    sink.i32_add();
    sink.i32_load(memarg(2, 0));
    sink.local_set(locals.tmp_cat_len);
    sink.local_get(locals.tmp_cat_rhs);
    sink.i32_const(STR_LEN_OFFSET);
    sink.i32_add();
    sink.i32_load(memarg(2, 0));
    sink.local_set(locals.tmp_cat_i);

    // tmp_cat_total = lhs_len + rhs_len。
    sink.local_get(locals.tmp_cat_len);
    sink.local_get(locals.tmp_cat_i);
    sink.i32_add();
    sink.local_set(locals.tmp_cat_total);

    // 任一侧或总和超过 MAX_STR_SLOT -> InvalidArgument。
    sink.local_get(locals.tmp_cat_len);
    sink.i32_const(MAX_STR_SLOT as i32);
    sink.i32_gt_u();
    sink.local_get(locals.tmp_cat_i);
    sink.i32_const(MAX_STR_SLOT as i32);
    sink.i32_gt_u();
    sink.i32_or();
    sink.local_get(locals.tmp_cat_total);
    sink.i32_const(MAX_STR_SLOT as i32);
    sink.i32_gt_u();
    sink.i32_or();
    sink.if_(BlockType::Empty);
    emit_invalid_argument_return(
        ix, f, locals, sink, STR_LIMIT_MSG_SLOT, STR_LIMIT_ERR_OBJ,
    )?;
    sink.end();

    // 轮转计数器：idx = (load(SP) + 1) & (CONCAT_SLOTS - 1)。
    sink.i32_const(CONCAT_SP_ADDR);
    sink.i32_load(memarg(2, 0));
    sink.i32_const(1);
    sink.i32_add();
    sink.i32_const(CONCAT_SLOTS - 1);
    sink.i32_and();
    sink.local_set(locals.tmp_cat_dst);
    sink.i32_const(CONCAT_SP_ADDR);
    sink.local_get(locals.tmp_cat_dst);
    sink.i32_store(memarg(2, 0));
    sink.local_get(locals.tmp_cat_dst);
    sink.i32_const(CONCAT_SLOT);
    sink.i32_mul();
    sink.i32_const(CONCAT_BASE);
    sink.i32_add();
    sink.local_set(locals.tmp_cat_dst);

    // 写槽长度，再分别复制两侧内容。
    sink.local_get(locals.tmp_cat_dst);
    sink.i32_const(STR_LEN_OFFSET);
    sink.i32_add();
    sink.local_get(locals.tmp_cat_total);
    sink.i32_store(memarg(2, 0));
    sink.local_get(locals.tmp_cat_dst);
    sink.local_get(locals.tmp_cat_lhs);
    sink.local_get(locals.tmp_cat_len);
    sink.memory_copy(0, 0);
    sink.local_get(locals.tmp_cat_dst);
    sink.local_get(locals.tmp_cat_len);
    sink.i32_add();
    sink.local_get(locals.tmp_cat_rhs);
    sink.local_get(locals.tmp_cat_i);
    sink.memory_copy(0, 0);

    sink.local_get(locals.tmp_cat_dst);
    Ok(())
}

fn lower_operand(
    op: &Operand,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
) -> Result<(), CodegenError> {
    match op {
        Operand::ConstI32(v) => {
            sink.i32_const(*v as i32);
        }
        Operand::ConstU8(v) => {
            sink.i32_const(*v as i32);
        }
        Operand::ConstU16(v) => {
            sink.i32_const(*v as i32);
        }
        Operand::ConstU32(v) => {
            sink.i32_const(*v as i32);
        }
        Operand::ConstI64(v) => {
            sink.i64_const(*v);
        }
        Operand::ConstF64(v) => {
            sink.f64_const(Ieee64::from(*v));
        }
        Operand::ConstBool(v) => {
            sink.i32_const(if *v { 1 } else { 0 });
        }
        Operand::Str(idx) => {
            sink.i32_const(STR_BASE + (*idx as i32) * STR_SLOT);
        }
        Operand::Var(id) => {
            sink.local_get(locals.get(*id)?);
        }
        Operand::WideStr(_) => return Err(err("宽字符串仅 native extern 使用")),
        Operand::NullPtr => return Err(err("null 仅 native extern 使用")),
        Operand::Void => return Err(err("void 不能作为操作数")),
    }
    Ok(())
}

/// 栈顶为 [lhs 槽, rhs 槽]：按现有 252B 字符串槽逐字节比较，压入 0/1（ne 时取反）。
fn emit_str_eq(locals: &LocalMap, sink: &mut InstructionSink<'_>, ne: bool) {
    sink.local_set(locals.tmp_cat_rhs);
    sink.local_set(locals.tmp_cat_lhs);

    // 先假定相等；长度不同直接置 0。
    sink.i32_const(1);
    sink.local_set(locals.tmp_cat_total);
    sink.local_get(locals.tmp_cat_lhs);
    sink.i32_const(STR_LEN_OFFSET);
    sink.i32_add();
    sink.i32_load(memarg(2, 0));
    sink.local_get(locals.tmp_cat_rhs);
    sink.i32_const(STR_LEN_OFFSET);
    sink.i32_add();
    sink.i32_load(memarg(2, 0));
    sink.i32_ne();
    sink.if_(BlockType::Empty);
    sink.i32_const(0);
    sink.local_set(locals.tmp_cat_total);
    sink.end();

    sink.local_get(locals.tmp_cat_lhs);
    sink.i32_const(STR_LEN_OFFSET);
    sink.i32_add();
    sink.i32_load(memarg(2, 0));
    sink.local_set(locals.tmp_cat_len);

    sink.i32_const(0);
    sink.local_set(locals.tmp_cat_i);
    sink.block(BlockType::Empty);
    sink.loop_(BlockType::Empty);
    // total == 0 或 i >= len 时退出外层 block。
    sink.local_get(locals.tmp_cat_total);
    sink.i32_eqz();
    sink.br_if(1);
    sink.local_get(locals.tmp_cat_i);
    sink.local_get(locals.tmp_cat_len);
    sink.i32_ge_s();
    sink.br_if(1);
    // 逐字节比较；不等则 total=0 并退出。
    sink.local_get(locals.tmp_cat_lhs);
    sink.local_get(locals.tmp_cat_i);
    sink.i32_add();
    sink.i32_load8_u(memarg(0, 0));
    sink.local_get(locals.tmp_cat_rhs);
    sink.local_get(locals.tmp_cat_i);
    sink.i32_add();
    sink.i32_load8_u(memarg(0, 0));
    sink.i32_ne();
    sink.if_(BlockType::Empty);
    sink.i32_const(0);
    sink.local_set(locals.tmp_cat_total);
    sink.br(1);
    sink.end();
    sink.local_get(locals.tmp_cat_i);
    sink.i32_const(1);
    sink.i32_add();
    sink.local_set(locals.tmp_cat_i);
    sink.br(0);
    sink.end();
    sink.end();

    sink.local_get(locals.tmp_cat_total);
    if ne {
        sink.i32_eqz();
    }
}

fn encode_instr(
    f: &IxFunction,
    instr: &Instr,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
    func_indices: &HashMap<String, u32>,
    ix: &IxModule,
) -> Result<(), CodegenError> {
    match instr {
        Instr::FuncAddr { .. } => return Err(err("函数值仅 native 后端支持")),
        Instr::IndirectCall { .. } => return Err(err("间接调用仅 native 后端支持")),
        Instr::PtrFromStruct { .. } => return Err(err("指针重解释仅 native 后端支持")),
        Instr::Alloca { .. } => {}
        Instr::Store { ptr, val } => {
            lower_operand(val, locals, sink)?;
            sink.local_set(locals.get(*ptr)?);
        }
        Instr::Load { id, ptr, .. } => {
            sink.local_get(locals.get(*ptr)?);
            sink.local_set(locals.get(*id)?);
        }
        Instr::Bin { id, op, lhs, rhs, ty, operand_ty } => {
            if *operand_ty == IrType::Str && matches!(op, BinOp::Eq | BinOp::Ne) {
                lower_operand(lhs, locals, sink)?;
                lower_operand(rhs, locals, sink)?;
                emit_str_eq(locals, sink, *op == BinOp::Ne);
                sink.local_set(locals.get(*id)?);
                return Ok(());
            }
            if *ty == IrType::Str {
                if *op != BinOp::Add {
                    return Err(err("字符串只支持 '+' 拼接"));
                }
                lower_operand(lhs, locals, sink)?;
                lower_operand(rhs, locals, sink)?;
                emit_str_concat(f, ix, locals, sink)?;
                sink.local_set(locals.get(*id)?);
                return Ok(());
            }
            if *operand_ty == IrType::F64 {
                lower_operand(lhs, locals, sink)?;
                lower_operand(rhs, locals, sink)?;
                match op {
                    BinOp::Add => sink.f64_add(),
                    BinOp::Sub => sink.f64_sub(),
                    BinOp::Mul => sink.f64_mul(),
                    BinOp::Div => sink.f64_div(),
                    BinOp::Eq => sink.f64_eq(),
                    BinOp::Ne => sink.f64_ne(),
                    BinOp::Lt => sink.f64_lt(),
                    BinOp::Gt => sink.f64_gt(),
                    BinOp::Le => sink.f64_le(),
                    BinOp::Ge => sink.f64_ge(),
                    _ => return Err(err("运算符不支持 f64 操作数")),
                };
                sink.local_set(locals.get(*id)?);
                return Ok(());
            }
            lower_operand(lhs, locals, sink)?;
            lower_operand(rhs, locals, sink)?;
            if *operand_ty == IrType::I64 {
                match op {
                    BinOp::Add => sink.i64_add(),
                    BinOp::Sub => sink.i64_sub(),
                    BinOp::Mul => sink.i64_mul(),
                    BinOp::Div => sink.i64_div_s(),
                    BinOp::Mod => sink.i64_rem_s(),
                    BinOp::Eq => sink.i64_eq(),
                    BinOp::Ne => sink.i64_ne(),
                    BinOp::Lt => sink.i64_lt_s(),
                    BinOp::Gt => sink.i64_gt_s(),
                    BinOp::Le => sink.i64_le_s(),
                    BinOp::Ge => sink.i64_ge_s(),
                    BinOp::And | BinOp::Or | BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor
                    | BinOp::Shl | BinOp::Shr => {
                        return Err(err("位运算暂不支持 i64 操作数"));
                    }
                };
                sink.local_set(locals.get(*id)?);
                return Ok(());
            }
            match op {
                BinOp::Add => {
                    sink.i32_add();
                }
                BinOp::Sub => {
                    sink.i32_sub();
                }
                BinOp::Mul => {
                    sink.i32_mul();
                }
                BinOp::Div => {
                    sink.i32_div_s();
                }
                BinOp::Mod => {
                    sink.i32_rem_s();
                }
                BinOp::Eq => {
                    sink.i32_eq();
                }
                BinOp::Ne => {
                    sink.i32_ne();
                }
                BinOp::Lt => {
                    sink.i32_lt_s();
                }
                BinOp::Gt => {
                    sink.i32_gt_s();
                }
                BinOp::Le => {
                    sink.i32_le_s();
                }
                BinOp::Ge => {
                    sink.i32_ge_s();
                }
                BinOp::And => {
                    sink.i32_and();
                }
                BinOp::Or => {
                    sink.i32_or();
                }
                BinOp::BitAnd => {
                    sink.i32_and();
                }
                BinOp::BitOr => {
                    sink.i32_or();
                }
                BinOp::BitXor => {
                    sink.i32_xor();
                }
                BinOp::Shl => {
                    sink.i32_shl();
                }
                BinOp::Shr => {
                    sink.i32_shr_s();
                }
            }
            sink.local_set(locals.get(*id)?);
        }
        Instr::Unary { id, op, val, ty } => {
            match op {
                UnOp::Neg => {
                    if *ty == IrType::F64 {
                        lower_operand(val, locals, sink)?;
                        sink.f64_neg();
                    } else if *ty == IrType::I64 {
                        // sub 的栈序为 [lhs, rhs] → lhs - rhs，故先压 0；按结果类型选 i32/i64。
                        sink.i64_const(0);
                        lower_operand(val, locals, sink)?;
                        sink.i64_sub();
                    } else {
                        sink.i32_const(0);
                        lower_operand(val, locals, sink)?;
                        sink.i32_sub();
                    }
                }
                UnOp::Not => {
                    lower_operand(val, locals, sink)?;
                    sink.i32_eqz();
                }
            }
            sink.local_set(locals.get(*id)?);
        }
        Instr::Call { id, callee, args, ty, .. } => {
            // WinApi 原语只承诺 Windows native exe；WASM 编译期警告并降级为撤载常量。
            if winapi_signature(callee).is_some() {
                if callee == "ffi_winapi_available" {
                    eprintln!(
                        "injex: 警告: WinApi 原语 '{}' 仅 Windows native exe 支持，已取消调用",
                        callee
                    );
                }
                if let Some(id) = id {
                    if matches!(ty, IrType::I64) {
                        sink.i64_const(0);
                    } else {
                        sink.i32_const(0);
                    }
                    sink.local_set(locals.get(*id)?);
                }
                return Ok(());
            }
            // math_* 内建优先于用户同名函数：直接调用 injex_math import。
            if let Some(idx) = math_import_index(callee) {
                for a in args {
                    lower_operand(a, locals, sink)?;
                }
                sink.call(idx);
                if let Some(id) = id {
                    sink.local_set(locals.get(*id)?);
                }
                return Ok(());
            }
            // 字符串内建：走 injex_str 宿主 import。
            if str_import_index(callee).is_some() {
                encode_str_call(callee, args, id, locals, sink)?;
                return Ok(());
            }
            if callee.starts_with("ix_print") {
                encode_print(callee, args, locals, sink)?;
                return Ok(());
            }
            if symbiosis_signature(callee, &ix.structs).is_some() {
                encode_symbiosis_call(callee, args, id, locals, sink)?;
                return Ok(());
            }
            for a in args {
                lower_operand(a, locals, sink)?;
            }
            let idx = *func_indices
                .get(callee)
                .ok_or_else(|| err(format!("未定义的 wasm 函数 {}", callee)))?;
            sink.call(idx);
            if let Some(id) = id {
                if matches!(ty, IrType::Str) {
                    // 用户函数/库函数返回的 string 是共享槽地址；复制到独立堆槽，
                    // 避免调用方后续表达式覆盖来源槽后读到空串或错误内容。
                    sink.local_set(locals.tmp_vec);
                    sink.i32_const(STR_HEAP_SP_ADDR);
                    sink.i32_load(memarg(2, 0));
                    sink.local_set(locals.tmp_newptr);
                    emit_str_heap_check(f, ix, locals, sink)?;
                    sink.i32_const(STR_HEAP_SP_ADDR);
                    sink.local_get(locals.tmp_newptr);
                    sink.i32_const(STR_SLOT);
                    sink.i32_add();
                    sink.i32_store(memarg(2, 0));
                    sink.local_get(locals.tmp_newptr);
                    sink.local_get(locals.tmp_vec);
                    sink.i32_const(STR_SLOT);
                    sink.memory_copy(0, 0);
                    sink.local_get(locals.tmp_newptr);
                    sink.local_set(locals.get(*id)?);
                } else {
                    sink.local_set(locals.get(*id)?);
                }
            }
        }
        Instr::StructNew {
            id, fields,
            struct_id,
            field_offsets,
            ..
        } => {
            if fields.len() != field_offsets.len() {
                return Err(err("StructNew 字段与偏移数量不一致"));
            }
            let info = ix.structs.get(*struct_id).ok_or_else(|| {
                err(format!("StructNew 引用未知 struct #{}", struct_id))
            })?;
            if info.fields.len() != fields.len() {
                return Err(err("StructNew 字段与 struct 注册表数量不一致"));
            }
            // 与 StructCopy 一致使用 IR 规范 size，避免含 i64 字段时物理分配不足。
            emit_struct_alloc(info.size as i32, locals, sink);
            // 用 tmp_struct 持有基址，逐字段按 IR 类型选择 store 宽度。
            sink.local_set(locals.tmp_struct);
            for ((val, offset), finfo) in fields
                .iter()
                .zip(field_offsets.iter())
                .zip(info.fields.iter())
            {
                sink.local_get(locals.tmp_struct);
                lower_operand(val, locals, sink)?;
                if finfo.ty == IrType::I64 {
                    sink.i64_store(memarg(3, *offset as u64));
                } else {
                    sink.i32_store(memarg(2, *offset as u64));
                }
            }
            sink.local_get(locals.tmp_struct);
            sink.local_set(locals.get(*id)?);
        }
        Instr::FieldLoad {
            id, base, offset, ty,
        } => {
            lower_operand(base, locals, sink)?;
            if *ty == IrType::I64 {
                sink.i64_load(memarg(3, *offset as u64));
            } else if *ty == IrType::F64 {
                sink.f64_load(memarg(3, *offset as u64));
            } else {
                sink.i32_load(memarg(2, *offset as u64));
            }
            sink.local_set(locals.get(*id)?);
        }
        Instr::FieldStore {
            base, offset, val, ty,
        } => {
            lower_operand(base, locals, sink)?;
            lower_operand(val, locals, sink)?;
            if *ty == IrType::I64 {
                sink.i64_store(memarg(3, *offset as u64));
            } else {
                sink.i32_store(memarg(2, *offset as u64));
            }
        }
        Instr::StructCopy { id, src, size } => {
            // 源指针 -> tmp_struct；分配新块 → tmp_val；memory.copy(dst, src, size)。
            lower_operand(src, locals, sink)?;
            sink.local_set(locals.tmp_struct);
            emit_struct_alloc(*size as i32, locals, sink);
            sink.local_set(locals.tmp_val);
            sink.local_get(locals.tmp_val); // dst
            sink.local_get(locals.tmp_struct); // src
            sink.i32_const(*size as i32); // len
            sink.memory_copy(0, 0);
            sink.local_get(locals.tmp_val);
            sink.local_set(locals.get(*id)?);
        }
        Instr::VecNew { id, elem_ty, items } => {
            let esz = elem_size(elem_ty);
            // 分配描述符 12 字节 {data_ptr, len, cap}，用 tmp_struct 持有。
            emit_vec_alloc(12, locals, sink);
            sink.local_set(locals.tmp_struct);
            // 分配数据区。
            let data_bytes = (items.len() as i32) * esz;
            emit_vec_alloc(data_bytes, locals, sink);
            sink.local_set(locals.tmp_vec);
            // descriptor.data_ptr = data_ptr
            sink.local_get(locals.tmp_struct);
            sink.local_get(locals.tmp_vec);
            sink.i32_store(memarg(2, 0));
            // descriptor.len = items.len()
            sink.local_get(locals.tmp_struct);
            sink.i32_const(items.len() as i32);
            sink.i32_store(memarg(2, 4));
            // descriptor.cap = items.len()
            sink.local_get(locals.tmp_struct);
            sink.i32_const(items.len() as i32);
            sink.i32_store(memarg(2, 8));
            // 写入元素。
            for (i, val) in items.iter().enumerate() {
                let offset = (i as i32) * esz;
                lower_operand(val, locals, sink)?;
                if esz == 8 {
                    sink.local_set(locals.tmp_val_i64);
                    sink.local_get(locals.tmp_vec);
                    sink.local_get(locals.tmp_val_i64);
                    sink.i64_store(memarg(3, offset as u64));
                } else if matches!(elem_ty, IrType::Str) {
                    // 与 VecPush/VecSet/函数返回一致：string 元素复制到独立堆槽，
                    // 避免数组字面量里的变量指向 32 槽轮换池而被后续操作覆盖。
                    sink.local_set(locals.tmp_val); // 源串槽指针
                    sink.i32_const(STR_HEAP_SP_ADDR);
                    sink.i32_load(memarg(2, 0));
                    sink.local_set(locals.tmp_newptr); // new_slot
                    emit_str_heap_check(f, ix, locals, sink)?;
                    sink.i32_const(STR_HEAP_SP_ADDR);
                    sink.local_get(locals.tmp_newptr);
                    sink.i32_const(STR_SLOT);
                    sink.i32_add();
                    sink.i32_store(memarg(2, 0));
                    sink.local_get(locals.tmp_newptr); // dst
                    sink.local_get(locals.tmp_val); // src
                    sink.i32_const(STR_SLOT);
                    sink.memory_copy(0, 0);
                    sink.local_get(locals.tmp_vec);
                    sink.local_get(locals.tmp_newptr);
                    sink.i32_store(memarg(2, offset as u64));
                } else {
                    sink.local_set(locals.tmp_val);
                    sink.local_get(locals.tmp_vec);
                    sink.local_get(locals.tmp_val);
                    sink.i32_store(memarg(2, offset as u64));
                }
            }
            sink.local_get(locals.tmp_struct);
            sink.local_set(locals.get(*id)?);
        }
        Instr::VecLen { id, base } => {
            lower_operand(base, locals, sink)?;
            sink.i32_load(memarg(2, 4));
            sink.local_set(locals.get(*id)?);
        }
        Instr::VecGet { id, base, index, elem_ty } => {
            let esz = elem_size(elem_ty);
            // descriptor 与 index 都只需计算一次，先落到临时 local。
            lower_operand(base, locals, sink)?;
            sink.local_set(locals.tmp_struct);
            lower_operand(index, locals, sink)?;
            sink.local_set(locals.tmp_vec);
            sink.local_get(locals.tmp_struct);
            sink.i32_load(memarg(2, 4)); // len
            sink.local_set(locals.tmp_len);

            // index < 0 || index >= len -> 写 InvalidArgument 错误槽。
            sink.local_get(locals.tmp_vec);
            sink.i32_const(0);
            sink.i32_lt_s();
            sink.local_get(locals.tmp_vec);
            sink.local_get(locals.tmp_len);
            sink.i32_ge_s();
            sink.i32_or();
            sink.if_(BlockType::Empty);
            {
                let invalid_id = ix
                    .structs
                    .iter()
                    .position(|s| s.name == "InvalidArgument")
                    .ok_or_else(|| err("缺少内置异常类 InvalidArgument"))?;
                let name_id = ix
                    .exception_name_string_ids
                    .get(invalid_id)
                    .copied()
                    .ok_or_else(|| err("InvalidArgument 缺少类型名字符串"))?;
                sink.i32_const(ERR_VALUE);
                sink.i32_const(VEC_OOB_ERR_OBJ);
                sink.i32_store(memarg(2, 0));
                sink.i32_const(ERR_TYPE);
                sink.i32_const(invalid_id as i32);
                sink.i32_store(memarg(2, 0));
                sink.i32_const(ERR_MSG);
                sink.i32_const(VEC_OOB_MSG_SLOT);
                sink.i32_store(memarg(2, 0));
                sink.i32_const(ERR_NAME);
                sink.i32_const(STR_BASE + (name_id as i32) * STR_SLOT);
                sink.i32_store(memarg(2, 0));
                sink.i32_const(ERR_FLAG);
                sink.i32_const(1);
                sink.i32_store(memarg(2, 0));
                // 错误路径给结果 local 一个类型正确的零值；IsError 会分派到 catch。
                match ir_val_type(elem_ty) {
                    ValType::I32 => { sink.i32_const(0); }
                    ValType::I64 => { sink.i64_const(0); }
                    ValType::F64 => { sink.f64_const(Ieee64::from(0.0f64)); }
                    _ => { sink.i32_const(0); }
                }
                sink.local_set(locals.get(*id)?);
            }
            sink.else_();
            {
                // data_ptr = descriptor.ptr
                sink.local_get(locals.tmp_struct);
                sink.i32_load(memarg(2, 0));
                // + index * esz
                sink.local_get(locals.tmp_vec);
                sink.i32_const(esz);
                sink.i32_mul();
                sink.i32_add();
                if esz == 8 {
                    sink.i64_load(memarg(3, 0));
                } else {
                    sink.i32_load(memarg(2, 0));
                }
                sink.local_set(locals.get(*id)?);
            }
            sink.end();
        }
        Instr::VecPush { base, item, elem_ty } => {
            // 引用语义的 push：len < cap 时原地写；否则按倍增策略扩容
            // （新分配 + 拷贝旧元素 + 更新描述符 ptr/cap），再写入。
            let esz = elem_size(elem_ty);
            lower_operand(base, locals, sink)?;
            sink.local_set(locals.tmp_struct); // descriptor

            // len = load(desc+4), cap = load(desc+8)
            sink.local_get(locals.tmp_struct);
            sink.i32_load(memarg(2, 4));
            sink.local_set(locals.tmp_len);
            sink.local_get(locals.tmp_struct);
            sink.i32_load(memarg(2, 8));
            sink.local_set(locals.tmp_cap);

            // if len < cap -> 跳过扩容
            sink.local_get(locals.tmp_len);
            sink.local_get(locals.tmp_cap);
            sink.i32_lt_u();
            sink.if_(BlockType::Empty);
            sink.else_();
            {
                // new_cap = cap == 0 ? 4 : cap * 2
                sink.local_get(locals.tmp_cap);
                sink.i32_eqz();
                sink.if_(BlockType::Empty);
                sink.i32_const(4);
                sink.local_set(locals.tmp_newcap);
                sink.else_();
                sink.local_get(locals.tmp_cap);
                sink.i32_const(2);
                sink.i32_mul();
                sink.local_set(locals.tmp_newcap);
                sink.end();

                // new_ptr = vec_alloc(new_cap * esz)  （结果在栈顶）
                sink.local_get(locals.tmp_newcap);
                sink.i32_const(esz);
                sink.i32_mul();
                emit_vec_alloc_dynamic(locals, sink);
                sink.local_set(locals.tmp_newptr);

                // old_ptr = load(desc+0)
                sink.local_get(locals.tmp_struct);
                sink.i32_load(memarg(2, 0));
                sink.local_set(locals.tmp_oldptr);

                // memory.copy(dst=new_ptr, src=old_ptr, len=len*esz)
                sink.local_get(locals.tmp_newptr);
                sink.local_get(locals.tmp_oldptr);
                sink.local_get(locals.tmp_len);
                sink.i32_const(esz);
                sink.i32_mul();
                sink.memory_copy(0, 0);

                // desc.ptr = new_ptr; desc.cap = new_cap
                sink.local_get(locals.tmp_struct);
                sink.local_get(locals.tmp_newptr);
                sink.i32_store(memarg(2, 0));
                sink.local_get(locals.tmp_struct);
                sink.local_get(locals.tmp_newcap);
                sink.i32_store(memarg(2, 8));
            }
            sink.end();

            // addr = load(desc+0) + len*esz；写入 item（item  operand 先算好存 tmp_vec 避免与分配器冲突）。
            lower_operand(item, locals, sink)?;
            if esz == 8 {
                // i64 值需要临时 i64 local，用 tmp_val_i64 承接。
                sink.local_set(locals.tmp_val_i64);
                sink.local_get(locals.tmp_struct);
                sink.i32_load(memarg(2, 0));
                sink.local_get(locals.tmp_len);
                sink.i32_const(esz);
                sink.i32_mul();
                sink.i32_add();
                sink.local_get(locals.tmp_val_i64);
                sink.i64_store(memarg(3, 0));
            } else {
                sink.local_set(locals.tmp_vec);
                if matches!(elem_ty, IrType::Str) {
                    // string 按槽地址传递，临时结果槽会被后续表达式复用；
                    // 复制到字符串值堆的独立槽，保证每个 Vec 元素内容独立。
                    sink.i32_const(STR_HEAP_SP_ADDR);
                    sink.i32_load(memarg(2, 0));
                    sink.local_set(locals.tmp_newptr); // new_slot
                    emit_str_heap_check(f, ix, locals, sink)?;
                    sink.i32_const(STR_HEAP_SP_ADDR);
                    sink.local_get(locals.tmp_newptr);
                    sink.i32_const(STR_SLOT);
                    sink.i32_add();
                    sink.i32_store(memarg(2, 0));
                    // 目标地址 = desc.ptr + len * esz
                    sink.local_get(locals.tmp_struct);
                    sink.i32_load(memarg(2, 0));
                    sink.local_get(locals.tmp_len);
                    sink.i32_const(esz);
                    sink.i32_mul();
                    sink.i32_add();
                    sink.local_set(locals.tmp_oldptr); // addr（4 字节元素槽）
                    // 内容复制到独立 128 字节堆槽。
                    sink.local_get(locals.tmp_newptr);
                    sink.local_get(locals.tmp_vec);
                    sink.i32_const(STR_SLOT);
                    sink.memory_copy(0, 0);
                    // 元素槽存堆槽指针。
                    sink.local_get(locals.tmp_oldptr);
                    sink.local_get(locals.tmp_newptr);
                    sink.i32_store(memarg(2, 0));
                } else {
                    sink.local_get(locals.tmp_struct);
                    sink.i32_load(memarg(2, 0));
                    sink.local_get(locals.tmp_len);
                    sink.i32_const(esz);
                    sink.i32_mul();
                    sink.i32_add();
                    sink.local_get(locals.tmp_vec);
                    sink.i32_store(memarg(2, 0));
                }
            }
            // desc.len = len + 1
            sink.local_get(locals.tmp_struct);
            sink.local_get(locals.tmp_len);
            sink.i32_const(1);
            sink.i32_add();
            sink.i32_store(memarg(2, 4));
        }
        Instr::VecSet { base, index, item, elem_ty } => {
            let esz = elem_size(elem_ty);
            // 先算好元素槽地址（tmp_oldptr），避免后续 lower_operand 覆盖临时量。
            lower_operand(base, locals, sink)?;
            sink.i32_load(memarg(2, 0)); // data_ptr
            sink.local_set(locals.tmp_struct);
            lower_operand(index, locals, sink)?;
            sink.i32_const(esz);
            sink.i32_mul();
            sink.local_set(locals.tmp_vec); // byte offset
            sink.local_get(locals.tmp_struct);
            sink.local_get(locals.tmp_vec);
            sink.i32_add();
            sink.local_set(locals.tmp_oldptr); // 元素槽地址

            lower_operand(item, locals, sink)?;
            if esz == 8 {
                sink.local_set(locals.tmp_val_i64);
                sink.local_get(locals.tmp_oldptr);
                sink.local_get(locals.tmp_val_i64);
                sink.i64_store(memarg(3, 0));
            } else if matches!(elem_ty, IrType::Str) {
                // 与 VecPush/函数返回一致：把源字符串复制到字符串值堆的独立槽，
                // 避免把轮换池指针存入 Vec 后被后续字符串操作覆盖（值语义）。
                sink.local_set(locals.tmp_val); // 源串槽指针
                sink.i32_const(STR_HEAP_SP_ADDR);
                sink.i32_load(memarg(2, 0));
                sink.local_set(locals.tmp_newptr); // new_slot
                emit_str_heap_check(f, ix, locals, sink)?;
                sink.i32_const(STR_HEAP_SP_ADDR);
                sink.local_get(locals.tmp_newptr);
                sink.i32_const(STR_SLOT);
                sink.i32_add();
                sink.i32_store(memarg(2, 0));
                sink.local_get(locals.tmp_newptr); // dst
                sink.local_get(locals.tmp_val); // src
                sink.i32_const(STR_SLOT);
                sink.memory_copy(0, 0);
                sink.local_get(locals.tmp_oldptr); // 元素槽地址
                sink.local_get(locals.tmp_newptr); // 新槽指针
                sink.i32_store(memarg(2, 0));
            } else {
                sink.local_set(locals.tmp_val);
                sink.local_get(locals.tmp_oldptr);
                sink.local_get(locals.tmp_val);
                sink.i32_store(memarg(2, 0));
            }
        }
        Instr::Cast { id, op, val } => {
            use injex_ir::CastOp;
            lower_operand(val, locals, sink)?;
            match op {
                CastOp::U8ToI32 => {}
                CastOp::I32ToU8 => {
                    sink.i32_const(255);
                    sink.i32_and();
                }
                CastOp::I64ToI32 => {
                    sink.i32_wrap_i64();
                }
                CastOp::ScalarToI32 { bits, signed } => {
                    if *bits <= 32 {
                        mask_i32_sink(sink, *bits, *signed);
                    } else {
                        mask_i64_sink(sink, *bits, *signed);
                        sink.i32_wrap_i64();
                    }
                }
                CastOp::ScalarToU8 { bits, signed } => {
                    if *bits <= 32 {
                        mask_i32_sink(sink, *bits, *signed);
                    } else {
                        mask_i64_sink(sink, *bits, *signed);
                        sink.i32_wrap_i64();
                    }
                    sink.i32_const(255);
                    sink.i32_and();
                }
                CastOp::ScalarToI64 { bits, signed } => {
                    if *bits <= 32 {
                        mask_i32_sink(sink, *bits, *signed);
                        if *signed { sink.i64_extend_i32_s(); } else { sink.i64_extend_i32_u(); }
                    } else {
                        mask_i64_sink(sink, *bits, *signed);
                    }
                }
                CastOp::I32ToScalar { bits, signed } => {
                    if *bits <= 32 {
                        mask_i32_sink(sink, *bits, *signed);
                    } else {
                        if *signed { sink.i64_extend_i32_s(); } else { sink.i64_extend_i32_u(); }
                        mask_i64_sink(sink, *bits, *signed);
                    }
                }
                CastOp::U8ToScalar { bits, signed } => {
                    sink.i32_const(255);
                    sink.i32_and();
                    if *bits <= 32 {
                        mask_i32_sink(sink, *bits, *signed);
                    } else {
                        sink.i64_extend_i32_u();
                        mask_i64_sink(sink, *bits, *signed);
                    }
                }
                CastOp::I64ToScalar { bits, signed } => {
                    if *bits <= 32 {
                        sink.i32_wrap_i64();
                        mask_i32_sink(sink, *bits, *signed);
                    } else {
                        mask_i64_sink(sink, *bits, *signed);
                    }
                }
                CastOp::ScalarToScalar { from, to } => {
                    mask_scalar_sink(sink, from);
                    if from.0 <= 32 && to.0 > 32 {
                        if from.1 { sink.i64_extend_i32_s(); } else { sink.i64_extend_i32_u(); }
                        mask_i64_sink(sink, to.0, to.1);
                    } else if from.0 > 32 && to.0 <= 32 {
                        sink.i32_wrap_i64();
                        mask_i32_sink(sink, to.0, to.1);
                    } else {
                        mask_scalar_sink(sink, to);
                    }
                }
            }
            sink.local_set(locals.get(*id)?);
        }
        Instr::SetError { struct_id, value } => {
            // 把异常实例指针写入 ERR_VALUE，并借助它读取 message 字段（offset 0）
            // 得到 message 字符串槽指针，写入 ERR_MSG；写入类型 id 与类型名槽指针。
            lower_operand(value, locals, sink)?;
            sink.local_set(locals.tmp_struct);
            // ERR_VALUE = value
            sink.i32_const(ERR_VALUE);
            sink.local_get(locals.tmp_struct);
            sink.i32_store(memarg(2, 0));
            // ERR_TYPE = struct_id
            sink.i32_const(ERR_TYPE);
            sink.i32_const(*struct_id as i32);
            sink.i32_store(memarg(2, 0));
            // ERR_MSG = load(value + 0)  // Error.message 字段（string 槽指针）
            sink.i32_const(ERR_MSG);
            sink.local_get(locals.tmp_struct);
            sink.i32_load(memarg(2, 0));
            sink.i32_store(memarg(2, 0));
            // ERR_NAME = strings 池中类型名槽地址
            let name_id = ix.exception_name_string_ids.get(*struct_id).copied().unwrap_or(usize::MAX);
            if name_id == usize::MAX {
                return Err(err(format!("异常类型 #{} 缺少类型名字符串", struct_id)));
            }
            sink.i32_const(ERR_NAME);
            sink.i32_const(STR_BASE + (name_id as i32) * STR_SLOT);
            sink.i32_store(memarg(2, 0));
            // ERR_FLAG = 1（最后写，作为发布屏障）
            sink.i32_const(ERR_FLAG);
            sink.i32_const(1);
            sink.i32_store(memarg(2, 0));
        }
        Instr::IsError { id } => {
            sink.i32_const(ERR_FLAG);
            sink.i32_load(memarg(2, 0));
            sink.local_set(locals.get(*id)?);
        }
        Instr::ClearError => {
            sink.i32_const(ERR_FLAG);
            sink.i32_const(0);
            sink.i32_store(memarg(2, 0));
        }
        Instr::ErrorMatches { id, struct_id } => {
            // bits = load(ERR_MATCH_BITS_BASE + type_id * 8)
            // matched = (bits >> ordinal(struct_id)) & 1
            // 位移用异常类序号而非 struct 全局下标（根因修复，避免高位 struct 误匹配）。
            let ordinal = ix.exception_ordinals.get(*struct_id).copied().unwrap_or(usize::MAX);
            sink.i32_const(ERR_MATCH_BITS_BASE);
            sink.i32_const(ERR_TYPE);
            sink.i32_load(memarg(2, 0)); // type_id
            sink.i32_const(8);
            sink.i32_mul();
            sink.i32_add();
            sink.i64_load(memarg(3, 0));
            sink.i64_const(ordinal as i64);
            sink.i64_shr_u();
            sink.i64_const(1);
            sink.i64_and();
            sink.i32_wrap_i64();
            sink.local_set(locals.get(*id)?);
        }
        Instr::BindCaught { id, .. } => {
            sink.i32_const(ERR_VALUE);
            sink.i32_load(memarg(2, 0));
            sink.local_set(locals.get(*id)?);
        }
    }
    Ok(())
}
/// 字符串内建 call 编码。参数顺序与 import type 一致：先 result_slot，再按 type 压入实参。
/// host 把结果写入 `STR_RESULT_SLOT`（string 为槽内容+长度，标量为 4/8 字节），
/// 返回 i32 错误标志（恒 0；失败由 host 写 ERR 错误槽，IR 的 check_pending_error 分派 catch）。
fn encode_str_call(
    callee: &str,
    args: &[Operand],
    id: &Option<VarId>,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
) -> Result<(), CodegenError> {
    let idx = str_import_index(callee)
        .ok_or_else(|| err(format!("未实现的字符串内建 {}", callee)))?;

    // 按 callee 决定实参个数与类型；先压 result_slot（type 的第一个参数）。
    // Vec 返回 callee 用专用结果槽，标量/string 返回继续用 STR_RESULT_SLOT。
    let result_slot = if matches!(callee, "str_split" | "str_bytes") {
        STR_VEC_RESULT_SLOT
    } else {
        STR_RESULT_SLOT
    };
    sink.i32_const(result_slot);
    // str_simple(type9) 中 str_slice 用 str4(type11)、str_at/str_find 用 str3(type10)。
    match callee {
        "str_slice" => {
            // result, s, a, b
            for a in args { lower_operand(a, locals, sink)?; }
        }
        "str_at" | "str_find" => {
            // result, s, i / result, s, sub
            for a in args { lower_operand(a, locals, sink)?; }
        }
        "to_string_i64" => {
            // result, i64
            for a in args { lower_operand(a, locals, sink)?; }
        }
        "to_string_f64" => {
            // result, f64
            for a in args { lower_operand(a, locals, sink)?; }
        }
        _ => {
            // str_simple：result + 单参数
            for a in args { lower_operand(a, locals, sink)?; }
        }
    }
    sink.call(idx);
    sink.drop(); // 丢弃 i32 错误标志（错误已写 ERR 槽）

    // 把 result_slot 的结果读到目标局部变量。
    if let Some(id) = id {
        let local = locals.get(*id)?;
        match callee {
            // string 结果：复制到独立堆槽，避免后续内建调用覆盖共享结果槽。
            // 与函数返回 string / Vec.push(string) 的复制策略保持一致。
            "str_slice" | "str_trim" | "str_escape" | "str_unescape"
            | "to_string_i32" | "to_string_i64" | "to_string_u8"
            | "to_string_f64" | "to_string_bool" | "str_from_bytes" => {
                // 从共享结果槽复制到 32 槽轮转池：既避免后续调用覆盖，
                // 又不像 STR_HEAP 那样单调增长导致长程序耗尽堆区。
                sink.i32_const(STR_RESULT_SLOT);
                sink.local_set(locals.tmp_vec);
                sink.i32_const(STR_BUILTIN_POOL_SP_ADDR);
                sink.i32_load(memarg(2, 0));
                sink.local_set(locals.tmp_newptr); // idx
                sink.i32_const(STR_BUILTIN_POOL_SP_ADDR);
                sink.local_get(locals.tmp_newptr);
                sink.i32_const(1);
                sink.i32_add();
                sink.i32_const(STR_BUILTIN_POOL_SLOTS);
                sink.i32_rem_u();
                sink.i32_store(memarg(2, 0));
                sink.i32_const(STR_BUILTIN_POOL_BASE);
                sink.local_get(locals.tmp_newptr);
                sink.i32_const(STR_SLOT);
                sink.i32_mul();
                sink.i32_add();
                sink.local_set(locals.tmp_val); // target slot
                sink.local_get(locals.tmp_val);
                sink.local_get(locals.tmp_vec);
                sink.i32_const(STR_SLOT);
                sink.memory_copy(0, 0);
                sink.local_get(locals.tmp_val);
            }
            // Vec 返回：宿主已把 {data_ptr,len,cap} 写入专用槽，槽地址即 Vec 值。
            "str_split" | "str_bytes" => {
                sink.i32_const(STR_VEC_RESULT_SLOT);
            }
            "parse_i64" => {
                sink.i32_const(STR_RESULT_SLOT);
                sink.i64_load(memarg(3, 0));
            }
            "parse_f64" => {
                sink.i32_const(STR_RESULT_SLOT);
                sink.f64_load(memarg(3, 0));
            }
            // i32 结果：strlen / str_at(u8) / str_find / parse_i32。
            _ => {
                sink.i32_const(STR_RESULT_SLOT);
                sink.i32_load(memarg(2, 0));
            }
        }
        sink.local_set(local);
    }
    Ok(())
}

/// 结果由 host 直接写入固定的结构化槽，codegen 将槽地址作为返回值（Vec/Handle/Str 指针）。
fn encode_symbiosis_call(
    callee: &str,
    args: &[Operand],
    id: &Option<VarId>,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
) -> Result<(), CodegenError> {
    match callee {
        "host::list" => {
            // host_list(result_slot) -> count；结果 Vec 描述符已由 host 写入 HOST_LIST_VEC。
            sink.i32_const(HOST_LIST_VEC);
            sink.call(HOST_LIST_INDEX);
            sink.drop();
            if let Some(id) = id { sink.i32_const(HOST_LIST_VEC); sink.local_set(locals.get(*id)?); }
        }
        "host::attach" => {
            // handle = Handle 结构值（Struct 指针）；取 id 字段 (offset 8) 作为 pid 传 host。
            lower_operand(&args[0], locals, sink)?; // pid i64（已在栈）
            sink.i32_const(HOST_HANDLE_SLOT);
            sink.call(HOST_ATTACH_INDEX);
            sink.drop();
            if let Some(id) = id { sink.i32_const(HOST_HANDLE_SLOT); sink.local_set(locals.get(*id)?); }
        }
        "host::spawn" => {
            lower_operand(&args[0], locals, sink)?; // path 槽 ptr
            sink.i32_const(HOST_HANDLE_SLOT);
            sink.call(HOST_SPAWN_INDEX);
            sink.drop();
            if let Some(id) = id { sink.i32_const(HOST_HANDLE_SLOT); sink.local_set(locals.get(*id)?); }
        }
        "__handle_stat" => {
            lower_operand(&args[0], locals, sink)?; // handle 结构 ptr
            sink.i32_const(HOST_STR_SLOT);
            sink.i32_const(STR_LEN_OFFSET);
            sink.i32_const(0);
            sink.call(HANDLE_STAT_INDEX);
            sink.drop();
            if let Some(id) = id { sink.i32_const(HOST_STR_SLOT); sink.local_set(locals.get(*id)?); }
        }
        "__handle_read" => {
            lower_operand(&args[0], locals, sink)?; // handle ptr
            lower_operand(&args[1], locals, sink)?; // addr i64
            lower_operand(&args[2], locals, sink)?; // len i64
            sink.i32_const(HOST_READ_VEC);
            sink.call(HANDLE_READ_INDEX);
            sink.drop();
            if let Some(id) = id { sink.i32_const(HOST_READ_VEC); sink.local_set(locals.get(*id)?); }
        }
        "__handle_write" | "inject::library" => {
            lower_operand(&args[0], locals, sink)?;
            lower_operand(&args[1], locals, sink)?;
            sink.i32_const(0);
            sink.i32_const(0);
            sink.call(if callee == "__handle_write" { HANDLE_WRITE_INDEX } else { INJECT_LIBRARY_INDEX });
            sink.drop();
        }
        "net::request" => {
            lower_operand(&args[0], locals, sink)?;
            sink.i32_const(HOST_STR_SLOT);
            sink.i32_const(STR_LEN_OFFSET);
            sink.i32_const(0);
            sink.call(NET_REQUEST_INDEX);
            sink.drop();
            if let Some(id) = id { sink.i32_const(HOST_STR_SLOT); sink.local_set(locals.get(*id)?); }
        }
        _ => return Err(err(format!("未知的 symbiosis API {}", callee))),
    }
    Ok(())
}

/// 从栈上取 [base, len]，写入 iovec 并调用 fd_write(1, stdout)。
fn do_write(sink: &mut InstructionSink<'_>, locals: &LocalMap) {
    sink.local_set(locals.tmp_len);
    sink.local_set(locals.tmp_base);

    sink.i32_const(IOV_BASE);
    sink.local_get(locals.tmp_base);
    sink.i32_store(memarg(2, 0));
    sink.i32_const(IOV_BASE + 4);
    sink.local_get(locals.tmp_len);
    sink.i32_store(memarg(2, 0));

    sink.i32_const(1); // fd = stdout
    sink.i32_const(IOV_BASE);
    sink.i32_const(1); // iovs_len
    sink.i32_const(NWRITTEN);
    sink.call(FD_WRITE_INDEX);
    sink.drop();
}

/// 栈顶为待打印的 i32：写入 NUM_BUF 区间并输出。
fn print_i32(sink: &mut InstructionSink<'_>, locals: &LocalMap) {
    sink.local_set(locals.tmp_val);

    // tmp_neg = (val < 0)
    sink.local_get(locals.tmp_val);
    sink.i32_const(0);
    sink.i32_lt_s();
    sink.local_set(locals.tmp_neg);

    // 负数取无符号绝对值：0u32 - val（位模式正确，含 i32::MIN）。
    sink.local_get(locals.tmp_neg);
    sink.if_(BlockType::Empty);
    sink.i32_const(0);
    sink.local_get(locals.tmp_val);
    sink.i32_sub();
    sink.local_set(locals.tmp_val);
    sink.end();

    // 从 NUM_BUF_END 向低地址写数字，无需反转。
    sink.i32_const(NUM_BUF_END);
    sink.local_set(locals.tmp_pos);

    // 特判 0
    sink.local_get(locals.tmp_val);
    sink.i32_eqz();
    sink.if_(BlockType::Empty);
    sink.local_get(locals.tmp_pos);
    sink.i32_const(1);
    sink.i32_sub();
    sink.local_set(locals.tmp_pos);
    sink.local_get(locals.tmp_pos);
    sink.i32_const(48); // '0'
    sink.i32_store8(memarg(0, 0));
    sink.else_();
    sink.block(BlockType::Empty);
    sink.loop_(BlockType::Empty);
    sink.local_get(locals.tmp_val);
    sink.i32_eqz();
    sink.br_if(1);
    sink.local_get(locals.tmp_pos);
    sink.i32_const(1);
    sink.i32_sub();
    sink.local_set(locals.tmp_pos);
    sink.local_get(locals.tmp_pos);
    sink.local_get(locals.tmp_val);
    sink.i32_const(10);
    sink.i32_rem_u();
    sink.i32_const(48);
    sink.i32_add();
    sink.i32_store8(memarg(0, 0));
    sink.local_get(locals.tmp_val);
    sink.i32_const(10);
    sink.i32_div_u();
    sink.local_set(locals.tmp_val);
    sink.br(0);
    sink.end(); // loop
    sink.end(); // block
    sink.end(); // if

    // tmp_start = tmp_pos；负数在数字前写 '-'
    sink.local_get(locals.tmp_pos);
    sink.local_set(locals.tmp_start);
    sink.local_get(locals.tmp_neg);
    sink.if_(BlockType::Empty);
    sink.local_get(locals.tmp_start);
    sink.i32_const(1);
    sink.i32_sub();
    sink.local_set(locals.tmp_start);
    sink.local_get(locals.tmp_start);
    sink.i32_const(45); // '-'
    sink.i32_store8(memarg(0, 0));
    sink.end();

    // 输出：base = tmp_start, len = NUM_BUF_END - tmp_start
    sink.local_get(locals.tmp_start);
    sink.i32_const(NUM_BUF_END);
    sink.local_get(locals.tmp_start);
    sink.i32_sub();
    do_write(sink, locals);
}

/// 栈顶为待打印的 i64：反向写入 NUM_BUF_END 起的空间（完整 64 位，含 i64::MIN）。
/// 返回时 `tmp_start` 指向数字（含负号）的起始位置，供 i64/f64 打印复用。
fn write_i64_digits_backwards(sink: &mut InstructionSink<'_>, locals: &LocalMap) {
    sink.local_set(locals.tmp_val_i64);

    // tmp_neg = (val < 0)，有符号比较。
    sink.local_get(locals.tmp_val_i64);
    sink.i64_const(0);
    sink.i64_lt_s();
    sink.local_set(locals.tmp_neg);

    // 负数取无符号绝对值：0u64 - val（位模式正确，含 i64::MIN）。
    sink.local_get(locals.tmp_neg);
    sink.if_(BlockType::Empty);
    sink.i64_const(0);
    sink.local_get(locals.tmp_val_i64);
    sink.i64_sub();
    sink.local_set(locals.tmp_val_i64);
    sink.end();

    // 从 NUM_BUF_END 向低地址写数字，无需反转。
    sink.i32_const(NUM_BUF_END);
    sink.local_set(locals.tmp_pos);

    // 特判 0
    sink.local_get(locals.tmp_val_i64);
    sink.i64_eqz();
    sink.if_(BlockType::Empty);
    sink.local_get(locals.tmp_pos);
    sink.i32_const(1);
    sink.i32_sub();
    sink.local_set(locals.tmp_pos);
    sink.local_get(locals.tmp_pos);
    sink.i32_const(48); // '0'
    sink.i32_store8(memarg(0, 0));
    sink.else_();
    sink.block(BlockType::Empty);
    sink.loop_(BlockType::Empty);
    sink.local_get(locals.tmp_val_i64);
    sink.i64_eqz();
    sink.br_if(1);
    sink.local_get(locals.tmp_pos);
    sink.i32_const(1);
    sink.i32_sub();
    sink.local_set(locals.tmp_pos);
    sink.local_get(locals.tmp_pos);
    // 取余：val % 10（无符号），转 i32 后加 '0'。
    sink.local_get(locals.tmp_val_i64);
    sink.i64_const(10);
    sink.i64_rem_u();
    sink.i32_wrap_i64();
    sink.i32_const(48);
    sink.i32_add();
    sink.i32_store8(memarg(0, 0));
    // 整除：val /= 10（无符号）。
    sink.local_get(locals.tmp_val_i64);
    sink.i64_const(10);
    sink.i64_div_u();
    sink.local_set(locals.tmp_val_i64);
    sink.br(0);
    sink.end(); // loop
    sink.end(); // block
    sink.end(); // if

    // tmp_start = tmp_pos；负数在数字前写 '-'
    sink.local_get(locals.tmp_pos);
    sink.local_set(locals.tmp_start);
    sink.local_get(locals.tmp_neg);
    sink.if_(BlockType::Empty);
    sink.local_get(locals.tmp_start);
    sink.i32_const(1);
    sink.i32_sub();
    sink.local_set(locals.tmp_start);
    sink.local_get(locals.tmp_start);
    sink.i32_const(45); // '-'
    sink.i32_store8(memarg(0, 0));
    sink.end();
}

/// 栈顶为待打印的 i64：写入 NUM_BUF 区间并输出（完整 64 位，含 i64::MIN）。
fn print_i64(sink: &mut InstructionSink<'_>, locals: &LocalMap) {
    write_i64_digits_backwards(sink, locals);
    // 输出：base = tmp_start, len = NUM_BUF_END - tmp_start
    sink.local_get(locals.tmp_start);
    sink.i32_const(NUM_BUF_END);
    sink.local_get(locals.tmp_start);
    sink.i32_sub();
    do_write(sink, locals);
}

/// 栈顶为待打印的 f64：手写 `%.6f` 等价格式化，逐字节对齐
/// 解释器 `format!("{:.6}", v)` 与 native `printf("%.6f")`。
///
/// 流程：符号 → `f64.abs` → 乘 1e6 后 `f64.nearest`（ties-to-even）→
/// `i64.trunc_f64_u` 得定点整数 → 拆出整数/6 位小数 → 写入 NUM_BUF 后一次 fd_write。
fn print_f64(sink: &mut InstructionSink<'_>, locals: &LocalMap) {
    sink.local_set(locals.tmp_val_f64);

    // 记录符号到 tmp_cat_total（write_i64_digits_backwards 会覆写 tmp_neg）。
    sink.local_get(locals.tmp_val_f64);
    sink.f64_const(Ieee64::from(0.0f64));
    sink.f64_lt();
    sink.local_set(locals.tmp_cat_total);

    // 绝对值 → 定点缩放（6 位小数，ties-to-even）。
    sink.local_get(locals.tmp_val_f64);
    sink.f64_abs();
    sink.f64_const(Ieee64::from(1_000_000.0f64));
    sink.f64_mul();
    sink.f64_nearest();
    sink.local_set(locals.tmp_scaled_f64);

    sink.local_get(locals.tmp_scaled_f64);
    sink.i64_trunc_f64_u();
    sink.local_set(locals.tmp_val_i64);
    // tmp_frac_i64 = scaled % 1e6；tmp_val_i64 = scaled / 1e6（整数部分）。
    sink.local_get(locals.tmp_val_i64);
    sink.i64_const(1_000_000);
    sink.i64_rem_u();
    sink.local_set(locals.tmp_frac_i64);
    sink.local_get(locals.tmp_val_i64);
    sink.i64_const(1_000_000);
    sink.i64_div_u();
    sink.local_set(locals.tmp_val_i64);

    // 输出位置从 NUM_BUF 开始；负数先写 '-'。
    sink.i32_const(NUM_BUF);
    sink.local_set(locals.tmp_pos);
    sink.local_get(locals.tmp_cat_total);
    sink.if_(BlockType::Empty);
    sink.local_get(locals.tmp_pos);
    sink.i32_const(45); // '-'
    sink.i32_store8(memarg(0, 0));
    sink.local_get(locals.tmp_pos);
    sink.i32_const(1);
    sink.i32_add();
    sink.local_set(locals.tmp_pos);
    sink.end();

    // 整数部分：helper 会覆写 tmp_pos 作为反向游标，先用 tmp_base 保存输出位置。
    sink.local_get(locals.tmp_pos);
    sink.local_set(locals.tmp_base);
    sink.local_get(locals.tmp_val_i64);
    write_i64_digits_backwards(sink, locals);
    sink.i32_const(NUM_BUF_END);
    sink.local_get(locals.tmp_start);
    sink.i32_sub();
    sink.local_set(locals.tmp_len);
    sink.local_get(locals.tmp_base); // dst
    sink.local_get(locals.tmp_start); // src
    sink.local_get(locals.tmp_len); // len
    sink.memory_copy(0, 0);
    sink.local_get(locals.tmp_base);
    sink.local_get(locals.tmp_len);
    sink.i32_add();
    sink.local_set(locals.tmp_pos);

    // 小数点。
    sink.local_get(locals.tmp_pos);
    sink.i32_const(46); // '.'
    sink.i32_store8(memarg(0, 0));
    sink.local_get(locals.tmp_pos);
    sink.i32_const(1);
    sink.i32_add();
    sink.local_set(locals.tmp_pos);

    // 小数部分：从 100000 到 1 逐位取商，天然补足 6 位前导零。
    sink.i64_const(100_000);
    sink.local_set(locals.tmp_val_i64);
    sink.block(BlockType::Empty);
    sink.loop_(BlockType::Empty);
    sink.local_get(locals.tmp_val_i64);
    sink.i64_eqz();
    sink.br_if(1);
    // digit = (frac / divisor) % 10；先存商，避免把商当成余数再取模。
    sink.local_get(locals.tmp_frac_i64);
    sink.local_get(locals.tmp_val_i64);
    sink.i64_div_u();
    sink.local_set(locals.tmp_quot_i64);
    sink.local_get(locals.tmp_pos);
    sink.local_get(locals.tmp_quot_i64);
    sink.i64_const(10);
    sink.i64_rem_u();
    sink.i32_wrap_i64();
    sink.i32_const(48);
    sink.i32_add();
    sink.i32_store8(memarg(0, 0));
    sink.local_get(locals.tmp_pos);
    sink.i32_const(1);
    sink.i32_add();
    sink.local_set(locals.tmp_pos);
    sink.local_get(locals.tmp_val_i64);
    sink.i64_const(10);
    sink.i64_div_u();
    sink.local_set(locals.tmp_val_i64);
    sink.br(0);
    sink.end(); // loop
    sink.end(); // block

    // 一次性输出 NUM_BUF[0..tmp_pos]；do_write 期望栈序 [base, len]。
    sink.i32_const(NUM_BUF); // base
    sink.local_get(locals.tmp_pos);
    sink.i32_const(NUM_BUF);
    sink.i32_sub(); // len
    do_write(sink, locals);
}

fn encode_print(
    callee: &str,
    args: &[Operand],
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
) -> Result<(), CodegenError> {
    match callee {
        "ix_print_nl" => {
            sink.i32_const(NUM_BUF);
            sink.i32_const(10);
            sink.i32_store8(memarg(0, 0));
            sink.i32_const(NUM_BUF);
            sink.i32_const(1);
            do_write(sink, locals);
        }
        "ix_print_space" => {
            sink.i32_const(NUM_BUF);
            sink.i32_const(32);
            sink.i32_store8(memarg(0, 0));
            sink.i32_const(NUM_BUF);
            sink.i32_const(1);
            do_write(sink, locals);
        }
        "ix_print_i32" => {
            if let Some(a) = args.first() {
                lower_operand(a, locals, sink)?;
                print_i32(sink, locals);
            }
        }
        "ix_print_i64" => {
            if let Some(a) = args.first() {
                lower_operand(a, locals, sink)?;
                print_i64(sink, locals);
            }
        }
        "ix_print_f64" => {
            if let Some(a) = args.first() {
                lower_operand(a, locals, sink)?;
                print_f64(sink, locals);
            }
        }
        "ix_print_bool" => {
            if let Some(a) = args.first() {
                lower_operand(a, locals, sink)?;
                sink.if_(BlockType::Empty);
                // "true"
                for (i, b) in [116u8, 114, 117, 101].iter().enumerate() {
                    sink.i32_const(NUM_BUF + i as i32);
                    sink.i32_const(*b as i32);
                    sink.i32_store8(memarg(0, 0));
                }
                sink.i32_const(NUM_BUF);
                sink.i32_const(4);
                do_write(sink, locals);
                sink.else_();
                // "false"
                for (i, b) in [102u8, 97, 108, 115, 101].iter().enumerate() {
                    sink.i32_const(NUM_BUF + i as i32);
                    sink.i32_const(*b as i32);
                    sink.i32_store8(memarg(0, 0));
                }
                sink.i32_const(NUM_BUF);
                sink.i32_const(5);
                do_write(sink, locals);
                sink.end();
            }
        }
        "ix_print_str" => {
            if let Some(a) = args.first() {
                lower_operand(a, locals, sink)?;
                sink.local_set(locals.tmp_val);
                // do_write 期望栈序 [base, len]（栈顶为 len）。
                sink.local_get(locals.tmp_val);
                // 长度 = i32.load(str_base + STR_LEN_OFFSET)
                sink.local_get(locals.tmp_val);
                sink.i32_const(STR_LEN_OFFSET);
                sink.i32_add();
                sink.i32_load(memarg(2, 0));
                do_write(sink, locals);
            }
        }
        _ => return Err(err(format!("未知 print 辅助函数 {}", callee))),
    }
    Ok(())
}
