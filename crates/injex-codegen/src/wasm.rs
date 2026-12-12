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
    Function as WasmFunction, FunctionSection, ImportSection, InstructionSink, MemArg,
    MemArgTarget, MemorySection, MemoryType, Module as WasmModule, TypeSection, ValType,
};

use injex_ir::{
    symbiosis_signature, BinOp, BlockId, Function as IxFunction, Global, Instr, IrType,
    Module as IxModule, Operand, Terminator, UnOp, VarId,
};

use crate::CodegenError;

const FD_WRITE_INDEX: u32 = 0;
const MEMORY_PAGES: u64 = 2;

// symbiosis host function import 索引（紧跟 fd_write 之后）。
const SYMBIOSIS_MODULE: &str = "symbiosis";
const HOST_LIST_INDEX: u32 = 1;
const HOST_ATTACH_INDEX: u32 = 2;
const MEM_READ_INDEX: u32 = 3;
const MEM_WRITE_INDEX: u32 = 4;
const INJECT_LIBRARY_INDEX: u32 = 5;
const NET_REQUEST_INDEX: u32 = 6;
const HOST_SPAWN_INDEX: u32 = 7;
/// Injex 函数的起始索引 = import 数量（1 个 WASI + 7 个 symbiosis）。
const INJEX_FUNC_BASE: u32 = 8;

// 内存布局：字符串区从 0 开始，每槽 128 字节（前 124 字节内容 + 4 字节长度）
const STR_BASE: i32 = 0;
const STR_SLOT: i32 = 128;
const STR_LEN_OFFSET: i32 = 124;
const NUM_BUF: i32 = 16384;
const NUM_BUF_END: i32 = NUM_BUF + 16;
const IOV_BASE: i32 = 24576;
const NWRITTEN: i32 = 32768;
/// symbiosis 字符串结果槽（host 写入内容 + 长度，布局同静态字符串槽）。
const HOST_STR_SLOT: i32 = 40960;
/// struct 实例区：SP 槽（4 字节）+ 实例堆。2 页共 131072 字节，预留 64 KiB。
const STRUCT_SP_ADDR: i32 = 65536;
const STRUCT_BASE: i32 = 65540;
const STRUCT_END: i32 = 131072;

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

/// main 与有返回值的 Injex 函数在 WASM 层统一返回 i32。
fn returns_i32(f: &IxFunction) -> bool {
    f.name == "main" || f.ret != IrType::Void
}

/// 将 IxIR 模块编码为 wasm32-wasi 二进制。
pub fn emit_wasm(ix: &IxModule) -> Result<Vec<u8>, CodegenError> {
    let mut module = WasmModule::new();

    // 类型段：type 0 为 WASI fd_write，type 1 为 symbiosis host 函数，其余为 Injex 函数。
    let mut types = TypeSection::new();
    types.ty().function([ValType::I32; 4], [ValType::I32]); // fd_write
    types.ty().function([ValType::I32; 4], [ValType::I32]); // symbiosis 统一签名
    for f in &ix.functions {
        let params = vec![ValType::I32; f.params.len()];
        let results: Vec<ValType> = if returns_i32(f) {
            vec![ValType::I32]
        } else {
            vec![]
        };
        types.ty().function(params, results);
    }
    module.section(&types);

    let mut imports = ImportSection::new();
    imports.import("wasi_snapshot_preview1", "fd_write", EntityType::Function(0));
    for name in [
        "host_list",
        "host_attach",
        "mem_read",
        "mem_write",
        "inject_library",
        "net_request",
        "host_spawn",
    ] {
        imports.import(SYMBIOSIS_MODULE, name, EntityType::Function(1));
    }
    module.section(&imports);

    let mut func_section = FunctionSection::new();
    for i in 0..ix.functions.len() {
        // Injex 函数类型索引 = 2 + 函数序号（前面有 fd_write + symbiosis 两个类型）。
        func_section.function(2 + i as u32);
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
        code.function(&encode_function(f, &ix.globals, &func_indices)?);
    }
    module.section(&code);

    // 字符串常量：每槽 [124 字节内容][4 字节小端长度]。
    // Data section (id 11) 必须在 Code section (id 10) 之后。
    let mut data = DataSection::new();
    // struct bump 分配器 SP 初值 = STRUCT_BASE（小端 i32）。
    data.active(0, &ConstExpr::i32_const(STRUCT_SP_ADDR), STRUCT_BASE.to_le_bytes());
    for (idx, s) in ix.strings.iter().enumerate() {
        let base = STR_BASE + (idx as i32) * STR_SLOT;
        let mut bytes = vec![0u8; STR_SLOT as usize];
        let len = s.len().min(STR_LEN_OFFSET as usize);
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
    tmp_pos: u32,
    tmp_start: u32,
    tmp_neg: u32,
    tmp_base: u32,
    tmp_len: u32,
    /// struct 分配器临时指针（源指针，不可被分配器覆盖）。
    tmp_struct: u32,
    /// struct 分配器内部临时（old_sp）。
    tmp_alloc: u32,
}

impl LocalMap {
    fn new(param_count: usize) -> Self {
        let mut decls = Vec::new();
        let mut next = param_count as u32;
        let tmp_val = next;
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
        decls.push((8, ValType::I32));
        Self {
            regs: HashMap::new(),
            decls,
            next,
            tmp_val,
            tmp_pos,
            tmp_start,
            tmp_neg,
            tmp_base,
            tmp_len,
            tmp_struct,
            tmp_alloc,
        }
    }

    fn register(&mut self, id: VarId) {
        let idx = self.next;
        self.next += 1;
        self.decls.push((1, ValType::I32));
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
) -> Result<WasmFunction, CodegenError> {
    let mut locals = LocalMap::new(f.params.len());
    for (n, id) in f.param_ids.iter().enumerate() {
        locals.regs.insert(*id, n as u32);
    }
    // 全局变量在每个函数入口初始化为独立副本（v0.1 语义足够）。
    for g in globals {
        locals.register(g.id);
    }
    for b in &f.blocks {
        for instr in &b.instrs {
            let id = match instr {
                Instr::Alloca { id, .. }
                | Instr::Load { id, .. }
                | Instr::Bin { id, .. }
                | Instr::Unary { id, .. }
                | Instr::StructNew { id, .. }
                | Instr::FieldLoad { id, .. }
                | Instr::StructCopy { id, .. }
                | Instr::Cast { id, .. } => Some(*id),
                Instr::Call { id: Some(id), .. } => Some(*id),
                _ => None,
            };
            if let Some(id) = id {
                if !locals.regs.contains_key(&id) {
                    locals.register(id);
                }
            }
        }
    }

    let mut wasm_func = WasmFunction::new(locals.decls.clone());
    {
        let mut sink = wasm_func.instructions();
        for g in globals {
            lower_operand(&g.init, &locals, &mut sink)?;
            sink.local_set(locals.get(g.id)?);
        }
        let index = index_blocks(f);
        emit_from(f, 0, &index, &locals, &mut sink, func_indices, &mut Vec::new())?;
        if returns_i32(f) {
            sink.i32_const(0);
        }
        sink.end();
    }
    Ok(wasm_func)
}

fn index_blocks(f: &IxFunction) -> HashMap<BlockId, usize> {
    f.blocks.iter().enumerate().map(|(i, b)| (b.id, i)).collect()
}

fn emit_from(
    f: &IxFunction,
    start: usize,
    index: &HashMap<BlockId, usize>,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
    func_indices: &HashMap<String, u32>,
    visited: &mut Vec<usize>,
) -> Result<(), CodegenError> {
    let mut idx = start;
    loop {
        if idx >= f.blocks.len() || visited.contains(&idx) {
            return Ok(());
        }
        visited.push(idx);
        let b = &f.blocks[idx];
        for instr in &b.instrs {
            encode_instr(instr, locals, sink, func_indices)?;
        }

        match &b.term {
            Some(Terminator::Ret(op)) => {
                if returns_i32(f) {
                    match op {
                        Some(o) => lower_operand(o, locals, sink)?,
                        None => {
                            sink.i32_const(0);
                        }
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
                                encode_instr(instr, locals, sink, func_indices)?;
                            }
                            lower_operand(cond, locals, sink)?;
                            sink.i32_eqz();
                            sink.br_if(1); // 条件为假 → 退出 block
                            for instr in &f.blocks[body_idx].instrs {
                                encode_instr(instr, locals, sink, func_indices)?;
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
                        encode_instr(instr, locals, sink, func_indices)?;
                    }
                    visited.push(t_idx);
                    sink.else_();
                    for instr in &f.blocks[e_idx].instrs {
                        encode_instr(instr, locals, sink, func_indices)?;
                    }
                    visited.push(e_idx);
                    sink.end();
                    idx = *index.get(&merge_id).ok_or_else(|| err("merge 块不存在"))?;
                    continue;
                }
                return Err(err("WASM：无法识别的条件控制流模式"));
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

fn br_target(term: &Option<Terminator>) -> Option<BlockId> {
    match term {
        Some(Terminator::Br(t)) => Some(*t),
        _ => None,
    }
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
        Operand::ConstBool(v) => {
            sink.i32_const(if *v { 1 } else { 0 });
        }
        Operand::Str(idx) => {
            sink.i32_const(STR_BASE + (*idx as i32) * STR_SLOT);
        }
        Operand::Var(id) => {
            sink.local_get(locals.get(*id)?);
        }
        Operand::Void => return Err(err("void 不能作为操作数")),
    }
    Ok(())
}

fn encode_instr(
    instr: &Instr,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
    func_indices: &HashMap<String, u32>,
) -> Result<(), CodegenError> {
    match instr {
        Instr::Alloca { .. } => {}
        Instr::Store { ptr, val } => {
            lower_operand(val, locals, sink)?;
            sink.local_set(locals.get(*ptr)?);
        }
        Instr::Load { id, ptr, .. } => {
            sink.local_get(locals.get(*ptr)?);
            sink.local_set(locals.get(*id)?);
        }
        Instr::Bin { id, op, lhs, rhs, .. } => {
            lower_operand(lhs, locals, sink)?;
            lower_operand(rhs, locals, sink)?;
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
            }
            sink.local_set(locals.get(*id)?);
        }
        Instr::Unary { id, op, val, .. } => {
            match op {
                UnOp::Neg => {
                    // i32.sub 的栈序为 [lhs, rhs] → lhs - rhs，故先压 0。
                    sink.i32_const(0);
                    lower_operand(val, locals, sink)?;
                    sink.i32_sub();
                }
                UnOp::Not => {
                    lower_operand(val, locals, sink)?;
                    sink.i32_eqz();
                }
            }
            sink.local_set(locals.get(*id)?);
        }
        Instr::Call { id, callee, args, .. } => {
            if callee.starts_with("ix_print") {
                encode_print(callee, args, locals, sink)?;
                return Ok(());
            }
            if symbiosis_signature(callee).is_some() {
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
                sink.local_set(locals.get(*id)?);
            }
        }
        Instr::StructNew {
            id, fields,
            field_offsets,
            ..
        } => {
            if fields.len() != field_offsets.len() {
                return Err(err("StructNew 字段与偏移数量不一致"));
            }
            // 分配一块 size 字节的实例内存，指针留在栈上。
            let size = field_offsets.len() as i32 * 4;
            emit_struct_alloc(size, locals, sink);
            // 用 tmp_struct 持有基址，逐字段 store。
            sink.local_set(locals.tmp_struct);
            for (val, offset) in fields.iter().zip(field_offsets.iter()) {
                sink.local_get(locals.tmp_struct);
                lower_operand(val, locals, sink)?;
                sink.i32_store(memarg(2, *offset as u64));
            }
            sink.local_get(locals.tmp_struct);
            sink.local_set(locals.get(*id)?);
        }
        Instr::FieldLoad {
            id, base, offset, ..
        } => {
            lower_operand(base, locals, sink)?;
            sink.i32_load(memarg(2, *offset as u64));
            sink.local_set(locals.get(*id)?);
        }
        Instr::FieldStore {
            base, offset, val, ..
        } => {
            lower_operand(base, locals, sink)?;
            lower_operand(val, locals, sink)?;
            sink.i32_store(memarg(2, *offset as u64));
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
        Instr::Cast { id, op, val } => {
            lower_operand(val, locals, sink)?;
            match op {
                injex_ir::CastOp::U8ToI32 => {
                    // 已在 i32 中，恒等。
                }
                injex_ir::CastOp::I32ToU8 => {
                    sink.i32_const(255);
                    sink.i32_and();
                }
            }
            sink.local_set(locals.get(*id)?);
        }
    }
    Ok(())
}

/// symbiosis host 调用。host ABI 统一为 (a, b, c, d) → i32；
/// 字符串结果由 host 写入 HOST_STR_SLOT（布局同静态字符串槽）并返回该地址。
/// - `host_list(slot, cap, _, _) -> slot_ptr`
/// - `host_attach(pid, _, _, _) -> handle`
/// - `mem_read(handle, addr, len, slot) -> slot_ptr`
/// - 占位 API 参数忽略，返回 0
fn encode_symbiosis_call(
    callee: &str,
    args: &[Operand],
    id: &Option<VarId>,
    locals: &LocalMap,
    sink: &mut InstructionSink<'_>,
) -> Result<(), CodegenError> {
    let func_index: u32 = match callee {
        "host::list" => HOST_LIST_INDEX,
        "host::attach" => HOST_ATTACH_INDEX,
        "mem::read" => MEM_READ_INDEX,
        "mem::write" => MEM_WRITE_INDEX,
        "inject::library" => INJECT_LIBRARY_INDEX,
        "net::request" => NET_REQUEST_INDEX,
        "host::spawn" => HOST_SPAWN_INDEX,
        _ => return Err(err(format!("未知的 symbiosis API {}", callee))),
    };

    // 压入恰好 4 个 i32 参数：先实际参数，再补字符串槽地址/容量，最后补 0。
    let mut pushed = 0usize;
    for a in args.iter().take(4) {
        lower_operand(a, locals, sink)?;
        pushed += 1;
    }
    // 字符串返回类 API 需要额外传入结果槽与容量。
    if (callee == "host::list" || callee == "net::request") && pushed < 2 {
        sink.i32_const(HOST_STR_SLOT);
        pushed += 1;
        sink.i32_const(STR_LEN_OFFSET);
        pushed += 1;
    } else if callee == "mem::read" && pushed < 4 {
        sink.i32_const(HOST_STR_SLOT);
        pushed += 1;
    }
    while pushed < 4 {
        sink.i32_const(0);
        pushed += 1;
    }
    sink.call(func_index);
    if let Some(id) = id {
        // host 返回的值（句柄或字符串指针）存入结果 local。
        sink.local_set(locals.get(*id)?);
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
