//! Injex 代码生成后端：将 IxIR 降级为 LLVM IR，并产出目标文件。
//!
//! 采用 inkwell（LLVM 19）。打印辅助函数由本 crate 生成 LLVM IR 实现
//! （基于 libc `printf`），因此产物只需标准 C 运行库即可链接。

mod pkg;
#[cfg(target_os = "windows")]
mod stubs;
mod wasm;

pub use pkg::{
    build_package, make_library_manifest, make_manifest, write_package, FORMAT_VERSION,
    MANIFEST_NAME, WASM_NAME,
};
pub use wasm::emit_wasm;

use std::collections::HashMap;
use std::path::Path;
use std::process::Command as ProcessCommand;

use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::{Linkage, Module};
use inkwell::targets::{CodeModel, FileType, InitializationConfig, RelocMode, TargetTriple};
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum, FunctionType};
use inkwell::values::{
    BasicMetadataValueEnum, BasicValueEnum, FunctionValue, IntValue, PointerValue, ValueKind,
};
use inkwell::{AddressSpace, IntPredicate, OptimizationLevel};

use injex_ir::{
    BinOp, BlockId, Instr, IrType, Module as IxModule, Operand, StructInfo, Terminator, UnOp, VarId,
};

/// 代码生成错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodegenError {
    /// 错误描述。
    pub message: String,
}

impl std::fmt::Display for CodegenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "代码生成错误: {}", self.message)
    }
}

/// 输出目标平台。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodegenTarget {
    /// Linux ELF（x86_64-unknown-linux-gnu）。
    Elf,
    /// Windows PE（x86_64-pc-windows-msvc）。
    Exe,
}

/// 返回目标对应的 LLVM triple 字符串。
pub fn target_triple(target: CodegenTarget) -> &'static str {
    match target {
        CodegenTarget::Elf => "x86_64-unknown-linux-gnu",
        CodegenTarget::Exe => "x86_64-pc-windows-msvc",
    }
}

/// 生成 LLVM IR 文本（主要供调试与测试）。
pub fn emit_ir_text(ix: &IxModule, target: CodegenTarget) -> Result<String, CodegenError> {
    let ctx = Context::create();
    let llvm_module = build_module(&ctx, ix, target)?;
    llvm_module
        .verify()
        .map_err(|e| CodegenError { message: format!("LLVM 模块校验失败: {}", e) })?;
    Ok(llvm_module.print_to_string().to_string())
}

/// 将 IxIR 编译为目标文件（`.o` / `.obj`）。
pub fn emit_object_file(
    ix: &IxModule,
    target: CodegenTarget,
    path: &Path,
) -> Result<(), CodegenError> {
    let ctx = Context::create();
    let llvm_module = build_module(&ctx, ix, target)?;
    llvm_module
        .verify()
        .map_err(|e| CodegenError { message: format!("LLVM 模块校验失败: {}", e) })?;

    inkwell::targets::Target::initialize_x86(&InitializationConfig::default());
    let triple = TargetTriple::create(target_triple(target));
    let target = inkwell::targets::Target::from_triple(&triple).map_err(|e| CodegenError {
        message: format!("无法获取目标平台: {}", e),
    })?;
    let tm = target
        .create_target_machine(
            &triple,
            "x86-64",
            "",
            OptimizationLevel::Default,
            RelocMode::Default,
            CodeModel::Default,
        )
        .ok_or_else(|| CodegenError { message: "无法创建目标机器".to_owned() })?;

    llvm_module.set_triple(&triple);
    llvm_module.set_data_layout(&tm.get_target_data().get_data_layout());
    tm.write_to_file(&llvm_module, FileType::Object, path)
        .map_err(|e| CodegenError { message: format!("写入目标文件失败: {}", e) })
}

/// 用系统链接器把目标文件链接为可执行文件。
///
/// - Exe（Windows PE）：用 clang（LLVM 19，需 VS Build Tools 提供 CRT）。
/// - Elf（Linux）：优先 clang，找不到则用 gcc/cc；产物为非 PIE（IR 使用绝对地址重定位）。
pub fn link_executable(object: &Path, output: &Path, target: CodegenTarget) -> Result<(), CodegenError> {
    let (linker, args): (std::path::PathBuf, Vec<String>) = match target {
        CodegenTarget::Exe => {
            let clang = find_clang().ok_or_else(|| CodegenError {
                message: "找不到 clang。请安装 LLVM 19 并将其 bin 目录加入 PATH。".to_owned(),
            })?;
            (clang, vec![])
        }
        CodegenTarget::Elf => {
            if cfg!(target_os = "windows") {
                // Windows 上的 clang/gcc 默认是 MSVC/MinGW 目标，无法链接 Linux ELF。
                // 此时 .o 已生成，提示用户在 Linux 本机链接。
                return Err(CodegenError {
                    message: "Windows 上无法直接链接 Linux ELF（缺 Linux CRT/sysroot）。\n目标文件已生成，请将其传到 Linux 机器后用 gcc -no-pie 链接，或在 Linux 上直接运行 injex build -m elf。".to_owned(),
                });
            }
            // Linux 本地：clang → gcc → cc；非 PIE 链接。
            if let Some(clang) = find_in_path(&["clang"]) {
                (clang, vec!["-no-pie".to_owned()])
            } else if let Some(gcc) = find_in_path(&["gcc"]) {
                (gcc, vec!["-no-pie".to_owned()])
            } else if let Some(cc) = find_in_path(&["cc"]) {
                (cc, vec!["-no-pie".to_owned()])
            } else {
                return Err(CodegenError {
                    message: "找不到 clang/gcc/cc 链接器。Linux 上请安装 build-essential 或 clang。".to_owned(),
                });
            }
        }
    };

    let mut cmd = ProcessCommand::new(&linker);
    cmd.arg(object);
    cmd.arg("-o").arg(output);
    for a in &args {
        cmd.arg(a);
    }
    let status = cmd.status().map_err(|e| CodegenError {
        message: format!("启动链接器 {} 失败: {}", linker.display(), e),
    })?;
    if !status.success() {
        return Err(CodegenError {
            message: format!(
                "链接失败（{}，退出码 {:?}）。\n提示：Windows Exe 需 VS Build Tools 提供 CRT；\nWindows 上交叉链接 ELF 需 Linux sysroot（请在 Linux 本机 -m elf 编译）。",
                linker.display(), status.code()
            ),
        });
    }
    Ok(())
}

fn find_in_path(names: &[&str]) -> Option<std::path::PathBuf> {
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(';').chain(path.split(':')) {
            for name in names {
                let candidate = std::path::Path::new(dir).join(name);
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn find_clang() -> Option<std::path::PathBuf> {
    find_in_path(&["clang.exe", "clang"]).or_else(|| {
        let default = std::path::PathBuf::from(r"C:\Program Files\LLVM\bin\clang.exe");
        if default.exists() { Some(default) } else { None }
    })
}

fn declare_malloc<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>) {
    let malloc_ty = ctx
        .ptr_type(AddressSpace::default())
        .fn_type(&[BasicMetadataTypeEnum::from(ctx.i64_type())], false);
    module.add_function("malloc", malloc_ty, Some(Linkage::External));
}

fn call_malloc<'ctx>(
    _ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    module: &Module<'ctx>,
    size: IntValue<'ctx>,
    name: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let malloc = module
        .get_function("malloc")
        .ok_or_else(|| CodegenError { message: "malloc 未声明".to_owned() })?;
    let value = match builder
        .build_call(malloc, &[BasicMetadataValueEnum::from(size)], name)
        .map_err(builder_err)?
        .try_as_basic_value()
    {
        ValueKind::Basic(v) => v,
        ValueKind::Instruction(_) => {
            return Err(CodegenError { message: "malloc 未返回指针".to_owned() });
        }
    };
    as_pointer(value)
}

fn as_pointer<'ctx>(value: BasicValueEnum<'ctx>) -> Result<PointerValue<'ctx>, CodegenError> {
    match value {
        BasicValueEnum::PointerValue(ptr) => Ok(ptr),
        _ => Err(CodegenError { message: "期望指针值，发现非指针值".to_owned() }),
    }
}

/// 原生后端元素/字段槽位字节数：指针与 i64 用 8 字节，其余用 4 字节。
fn native_elem_size(ty: &IrType) -> u64 {
    match ty {
        IrType::I64 | IrType::Str | IrType::Struct(_) | IrType::Vec(_) => 8,
        _ => 4,
    }
}

/// 原生后端 64 位结构体布局。IR 的偏移面向 WASM32（指针 4 字节），
/// 不能直接在 x86_64 上复用，故按字段类型重新计算偏移。
#[derive(Debug, Clone)]
struct NativeStructLayout {
    offsets: Vec<u64>,
    size: u64,
}

fn native_align(ty: &IrType) -> u64 {
    match ty {
        IrType::I64 | IrType::Str | IrType::Struct(_) | IrType::Vec(_) => 8,
        _ => 4,
    }
}

fn align_up(value: u64, align: u64) -> u64 {
    (value.saturating_add(align - 1)) & !(align - 1)
}

fn native_struct_layout(info: &StructInfo) -> NativeStructLayout {
    let mut cursor = 0u64;
    let mut offsets = Vec::with_capacity(info.fields.len());
    for f in &info.fields {
        cursor = align_up(cursor, native_align(&f.ty));
        offsets.push(cursor);
        cursor = cursor.saturating_add(native_elem_size(&f.ty));
    }
    NativeStructLayout { offsets, size: align_up(cursor.max(1), 8) }
}

fn native_field_offset(
    info: &StructInfo,
    layout: &NativeStructLayout,
    ir_offset: u32,
) -> Result<u64, CodegenError> {
    info.fields
        .iter()
        .zip(layout.offsets.iter())
        .find(|(f, _)| f.offset == ir_offset)
        .map(|(_, off)| *off)
        .ok_or_else(|| CodegenError {
            message: format!("struct '{}' 无 IR 偏移 {} 对应的字段", info.name, ir_offset),
        })
}

fn operand_ir_type(
    op: &Operand,
    value_types: &HashMap<VarId, IrType>,
) -> Result<IrType, CodegenError> {
    match op {
        Operand::ConstI32(_) => Ok(IrType::I32),
        Operand::ConstU8(_) => Ok(IrType::U8),
        Operand::ConstI64(_) => Ok(IrType::I64),
        Operand::ConstBool(_) => Ok(IrType::Bool),
        Operand::Str(_) => Ok(IrType::Str),
        Operand::Var(id) => value_types.get(id).cloned().ok_or_else(|| {
            CodegenError { message: format!("值 v{} 缺少 IR 类型信息", id) }
        }),
        Operand::Void => Err(CodegenError { message: "void 不能作为操作数".to_owned() }),
    }
}

fn resolve_native_field_offset(
    base: &Operand,
    ir_offset: u32,
    structs: &[StructInfo],
    native_layouts: &[NativeStructLayout],
    value_types: &HashMap<VarId, IrType>,
) -> Result<u64, CodegenError> {
    let struct_id = match operand_ir_type(base, value_types)? {
        IrType::Struct(id) => id,
        other => {
            return Err(CodegenError {
                message: format!("字段访问需要 struct 值，发现 {}", other),
            });
        }
    };
    let info = structs.get(struct_id).ok_or_else(|| CodegenError {
        message: format!("未定义的 struct #{}", struct_id),
    })?;
    let layout = native_layouts.get(struct_id).ok_or_else(|| CodegenError {
        message: format!("未定义的原生 struct 布局 #{}", struct_id),
    })?;
    native_field_offset(info, layout, ir_offset)
}

/// 记录每条产生值的指令结果类型，供后续字段访问定位所属 struct。
fn record_result_type(instr: &Instr, value_types: &mut HashMap<VarId, IrType>) {
    let result = match instr {
        Instr::Load { id, ty, .. }
        | Instr::Bin { id, ty, .. }
        | Instr::Unary { id, ty, .. }
        | Instr::FieldLoad { id, ty, .. } => Some((*id, ty.clone())),
        Instr::Call { id: Some(id), ty, .. } if *ty != IrType::Void => Some((*id, ty.clone())),
        Instr::StructNew { id, struct_id, .. } => Some((*id, IrType::Struct(*struct_id))),
        Instr::StructCopy { id, src, .. } => operand_ir_type(src, value_types).ok().map(|ty| (*id, ty)),
        Instr::VecNew { id, elem_ty, .. } => {
            Some((*id, IrType::Vec(Box::new(elem_ty.clone()))))
        }
        Instr::VecLen { id, .. } => Some((*id, IrType::I32)),
        Instr::VecGet { id, elem_ty, .. } => Some((*id, elem_ty.clone())),
        Instr::Cast { id, op, .. } => {
            let ty = match op {
                injex_ir::CastOp::U8ToI32 | injex_ir::CastOp::I32ToU8 | injex_ir::CastOp::I64ToI32 => {
                    IrType::I32
                }
            };
            Some((*id, ty))
        }
        _ => None,
    };
    if let Some((id, ty)) = result {
        value_types.insert(id, ty);
    }
}

fn build_offset_ptr<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    base: PointerValue<'ctx>,
    offset: u64,
    name: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let offset = ctx.i64_type().const_int(offset, false);
    // SAFETY: LLVM GEP 只计算 i8* + 字节偏移，不读写内存；调用点紧随 build_load/store。
    let ptr = unsafe { builder.build_gep(ctx.i8_type(), base, &[offset], name) }
        .map_err(builder_err)?;
    Ok(ptr)
}

fn load_vec_data<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    desc: PointerValue<'ctx>,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let slot = build_offset_ptr(ctx, builder, desc, 0, "vec_data_slot")?;
    let value = builder
        .build_load(ctx.ptr_type(AddressSpace::default()), slot, "vec_data")
        .map_err(builder_err)?;
    as_pointer(value)
}

fn build_elem_ptr<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    data: PointerValue<'ctx>,
    index: IntValue<'ctx>,
    elem_bytes: u64,
    name: &str,
) -> Result<PointerValue<'ctx>, CodegenError> {
    let index64 = if index.get_type().get_bit_width() == 64 {
        index
    } else {
        builder
            .build_int_z_extend(index, ctx.i64_type(), "index64")
            .map_err(builder_err)?
    };
    let scale = ctx.i64_type().const_int(elem_bytes, false);
    let byte_offset = builder
        .build_int_mul(index64, scale, "byte_offset")
        .map_err(builder_err)?;
    // SAFETY: 同上，GEP 仅计算地址；调用点保证 data 来自 malloc 的描述符。
    let ptr = unsafe { builder.build_gep(ctx.i8_type(), data, &[byte_offset], name) }
        .map_err(builder_err)?;
    Ok(ptr)
}

fn build_module<'ctx>(
    ctx: &'ctx Context,
    ix: &IxModule,
    target: CodegenTarget,
) -> Result<Module<'ctx>, CodegenError> {
    let module = ctx.create_module("injex");
    module.set_triple(&TargetTriple::create(target_triple(target)));
    let builder = ctx.create_builder();

    declare_printf(ctx, &module);
    declare_malloc(ctx, &module);
    define_print_helpers(ctx, &module, &builder)?;

    let native_layouts: Vec<NativeStructLayout> =
        ix.structs.iter().map(native_struct_layout).collect();
    let mut global_types: HashMap<VarId, IrType> = HashMap::new();

    let mut string_ptrs: HashMap<usize, PointerValue<'ctx>> = HashMap::new();
    for (idx, s) in ix.strings.iter().enumerate() {
        let gv = builder
            .build_global_string_ptr(s, &format!(".str{}", idx))
            .map_err(builder_err)?;
        string_ptrs.insert(idx, gv.as_pointer_value());
    }

    let mut slot_ptrs: HashMap<VarId, PointerValue<'ctx>> = HashMap::new();
    for g in &ix.globals {
        let ty = ir_basic_type(ctx, &g.ty);
        let global = module.add_global(ty, Some(AddressSpace::default()), &g.name);
        global.set_initializer(&const_operand(ctx, &g.init));
        slot_ptrs.insert(g.id, global.as_pointer_value());
        global_types.insert(g.id, g.ty.clone());
    }

    let mut func_values: HashMap<String, FunctionValue<'ctx>> = HashMap::new();
    for f in &ix.functions {
        let param_types: Vec<BasicMetadataTypeEnum<'ctx>> = f
            .param_types
            .iter()
            .map(|ty| BasicMetadataTypeEnum::from(ir_basic_type(ctx, ty)))
            .collect();
        let fn_ty: FunctionType<'ctx> = if f.name == "main" {
            ctx.i32_type().fn_type(&param_types, false)
        } else if f.ret == IrType::Void {
            ctx.void_type().fn_type(&param_types, false)
        } else {
            ir_basic_type(ctx, &f.ret).fn_type(&param_types, false)
        };
        let fv = module.add_function(&f.name, fn_ty, None);
        func_values.insert(f.name.clone(), fv);
    }

    for f in &ix.functions {
        let fv = *func_values
            .get(&f.name)
            .ok_or_else(|| CodegenError { message: format!("未找到函数 {}", f.name) })?;
        let mut block_map: HashMap<BlockId, BasicBlock<'ctx>> = HashMap::new();
        for b in &f.blocks {
            block_map.insert(b.id, ctx.append_basic_block(fv, &format!("bb{}", b.id)));
        }
        let entry = *block_map
            .get(&0)
            .ok_or_else(|| CodegenError { message: "函数缺少入口基本块".to_owned() })?;
        builder.position_at_end(entry);

        let mut values: HashMap<VarId, BasicValueEnum<'ctx>> = HashMap::new();
        let mut value_types: HashMap<VarId, IrType> = global_types.clone();
        for (n, id) in f.param_ids.iter().enumerate() {
            if let Some(v) = fv.get_nth_param(n as u32) {
                values.insert(*id, v);
            }
            if let Some(ty) = f.param_types.get(n) {
                value_types.insert(*id, ty.clone());
            }
        }

        for b in &f.blocks {
            let bb = *block_map
                .get(&b.id)
                .ok_or_else(|| CodegenError { message: format!("缺少基本块 {}", b.id) })?;
            builder.position_at_end(bb);
            for instr in &b.instrs {
                lower_instr(
                    ctx, &builder, &module, instr, &mut values, &mut slot_ptrs,
                    &string_ptrs, &func_values, &ix.structs, &native_layouts,
                    &value_types,
                )?;
                record_result_type(instr, &mut value_types);
            }
            let term = b.term.as_ref().ok_or_else(|| CodegenError {
                message: format!("函数 {} 的基本块 {} 缺少终止符", f.name, b.id),
            })?;
            lower_terminator(
                ctx, &builder, term, &block_map, &values, &string_ptrs, &f.ret, &f.name,
            )?;
        }
    }

    Ok(module)
}

#[allow(clippy::too_many_arguments)]
fn lower_instr<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    module: &Module<'ctx>,
    instr: &Instr,
    values: &mut HashMap<VarId, BasicValueEnum<'ctx>>,
    slot_ptrs: &mut HashMap<VarId, PointerValue<'ctx>>,
    string_ptrs: &HashMap<usize, PointerValue<'ctx>>,
    func_values: &HashMap<String, FunctionValue<'ctx>>,
    structs: &[StructInfo],
    native_layouts: &[NativeStructLayout],
    value_types: &HashMap<VarId, IrType>,
) -> Result<(), CodegenError> {
    match instr {
        Instr::Alloca { id, ty } => {
            let ptr = builder
                .build_alloca(ir_basic_type(ctx, ty), &format!("v{}", id))
                .map_err(builder_err)?;
            slot_ptrs.insert(*id, ptr);
        }
        Instr::Load { id, ptr, ty } => {
            let ptr_val = *slot_ptrs
                .get(ptr)
                .ok_or_else(|| CodegenError { message: format!("加载未定义的槽位 v{}", ptr) })?;
            let val = builder
                .build_load(ir_basic_type(ctx, ty), ptr_val, &format!("v{}", id))
                .map_err(builder_err)?;
            values.insert(*id, val);
        }
        Instr::Store { ptr, val } => {
            let ptr_val = *slot_ptrs
                .get(ptr)
                .ok_or_else(|| CodegenError { message: format!("存储到未定义的槽位 v{}", ptr) })?;
            let value = lower_operand(ctx, val, values, string_ptrs)?;
            builder.build_store(ptr_val, value).map_err(builder_err)?;
        }
        Instr::Bin { id, op, lhs, rhs, ty } => {
            let result = lower_bin(ctx, builder, *op, lhs, rhs, ty.clone(), values, string_ptrs)?;
            values.insert(*id, result);
        }
        Instr::Unary { id, op, val, ty } => {
            let result = lower_unary(ctx, builder, *op, val, ty.clone(), values, string_ptrs)?;
            values.insert(*id, result);
        }
        Instr::Call { id, callee, args, ty } => {
            let fv = func_values
                .get(callee)
                .copied()
                .or_else(|| module.get_function(callee))
                .ok_or_else(|| CodegenError { message: format!("未声明的函数 {}", callee) })?;
            let call_args: Vec<BasicMetadataValueEnum<'ctx>> = args
                .iter()
                .map(|a| lower_operand(ctx, a, values, string_ptrs).map(BasicMetadataValueEnum::from))
                .collect::<Result<Vec<_>, _>>()?;
            let call = builder
                .build_call(fv, &call_args, &format!("call_{}", callee))
                .map_err(builder_err)?;
            if let (Some(id), true) = (id, *ty != IrType::Void) {
                let v = match call.try_as_basic_value() {
                    ValueKind::Basic(v) => v,
                    ValueKind::Instruction(_) => {
                        return Err(CodegenError {
                            message: format!("函数 {} 未返回值", callee),
                        });
                    }
                };
                values.insert(*id, v);
            }
        }
        Instr::StructNew { id, struct_id, fields, field_offsets } => {
            if fields.len() != field_offsets.len() {
                return Err(CodegenError { message: "StructNew 字段与偏移数量不一致".to_owned() });
            }
            let info = structs.get(*struct_id).ok_or_else(|| CodegenError {
                message: format!("未定义的 struct #{}", struct_id),
            })?;
            let layout = native_layouts.get(*struct_id).ok_or_else(|| CodegenError {
                message: format!("未定义的原生 struct 布局 #{}", struct_id),
            })?;
            let inst = call_malloc(
                ctx,
                builder,
                module,
                ctx.i64_type().const_int(layout.size, false),
                "struct_new",
            )?;
            for (val, ir_offset) in fields.iter().zip(field_offsets.iter()) {
                let offset = native_field_offset(info, layout, *ir_offset)?;
                let slot = build_offset_ptr(ctx, builder, inst, offset, "field_slot")?;
                let v = lower_operand(ctx, val, values, string_ptrs)?;
                builder.build_store(slot, v).map_err(builder_err)?;
            }
            values.insert(*id, inst.into());
        }
        Instr::FieldLoad { id, base, offset, ty } => {
            let offset = resolve_native_field_offset(
                base, *offset, structs, native_layouts, value_types,
            )?;
            let base = as_pointer(lower_operand(ctx, base, values, string_ptrs)?)?;
            let slot = build_offset_ptr(ctx, builder, base, offset, "field_slot")?;
            let v = builder
                .build_load(ir_basic_type(ctx, ty), slot, "field_load")
                .map_err(builder_err)?;
            values.insert(*id, v);
        }
        Instr::FieldStore { base, offset, val } => {
            let offset = resolve_native_field_offset(
                base, *offset, structs, native_layouts, value_types,
            )?;
            let base = as_pointer(lower_operand(ctx, base, values, string_ptrs)?)?;
            let slot = build_offset_ptr(ctx, builder, base, offset, "field_slot")?;
            let v = lower_operand(ctx, val, values, string_ptrs)?;
            builder.build_store(slot, v).map_err(builder_err)?;
        }
        Instr::StructCopy { id, src, .. } => {
            let struct_id = match operand_ir_type(src, value_types)? {
                IrType::Struct(id) => id,
                other => {
                    return Err(CodegenError {
                        message: format!("struct 拷贝需要 struct 值，发现 {}", other),
                    });
                }
            };
            let layout = native_layouts.get(struct_id).ok_or_else(|| CodegenError {
                message: format!("未定义的原生 struct 布局 #{}", struct_id),
            })?;
            let src = as_pointer(lower_operand(ctx, src, values, string_ptrs)?)?;
            let bytes = ctx.i64_type().const_int(layout.size, false);
            let dst = call_malloc(ctx, builder, module, bytes, "struct_copy")?;
            builder.build_memcpy(dst, 8, src, 8, bytes).map_err(builder_err)?;
            values.insert(*id, dst.into());
        }
        Instr::VecNew { id, elem_ty, items } => {
            let elem_bytes = native_elem_size(elem_ty);
            let data_bytes = (items.len() as u64).saturating_mul(elem_bytes).max(1);
            let data = call_malloc(
                ctx,
                builder,
                module,
                ctx.i64_type().const_int(data_bytes, false),
                "vec_data",
            )?;
            // 原生 ABI：描述符 {ptr: i64, len: i32, cap: i32}，共 16 字节。
            let desc = call_malloc(
                ctx,
                builder,
                module,
                ctx.i64_type().const_int(16, false),
                "vec_desc",
            )?;
            let data_slot = build_offset_ptr(ctx, builder, desc, 0, "vec_data_slot")?;
            builder.build_store(data_slot, data).map_err(builder_err)?;
            let len = ctx.i32_type().const_int(items.len() as u64, false);
            let len_slot = build_offset_ptr(ctx, builder, desc, 8, "vec_len_slot")?;
            builder.build_store(len_slot, len).map_err(builder_err)?;
            let cap_slot = build_offset_ptr(ctx, builder, desc, 12, "vec_cap_slot")?;
            builder.build_store(cap_slot, len).map_err(builder_err)?;
            for (i, val) in items.iter().enumerate() {
                let slot = build_elem_ptr(
                    ctx,
                    builder,
                    data,
                    ctx.i32_type().const_int(i as u64, false),
                    elem_bytes,
                    "vec_slot",
                )?;
                let v = lower_operand(ctx, val, values, string_ptrs)?;
                builder.build_store(slot, v).map_err(builder_err)?;
            }
            values.insert(*id, desc.into());
        }
        Instr::VecLen { id, base } => {
            let desc = as_pointer(lower_operand(ctx, base, values, string_ptrs)?)?;
            let slot = build_offset_ptr(ctx, builder, desc, 8, "vec_len_slot")?;
            let len = builder
                .build_load(ctx.i32_type(), slot, "vec_len")
                .map_err(builder_err)?;
            values.insert(*id, len);
        }
        Instr::VecGet { id, base, index, elem_ty } => {
            let desc = as_pointer(lower_operand(ctx, base, values, string_ptrs)?)?;
            let data = load_vec_data(ctx, builder, desc)?;
            let index = lower_operand(ctx, index, values, string_ptrs)?.into_int_value();
            let slot = build_elem_ptr(
                ctx,
                builder,
                data,
                index,
                native_elem_size(elem_ty),
                "vec_elem",
            )?;
            let v = builder
                .build_load(ir_basic_type(ctx, elem_ty), slot, "vec_get")
                .map_err(builder_err)?;
            values.insert(*id, v);
        }
        Instr::VecPush { base, item, elem_ty } => {
            // 原生端没有 bump 分配器：每次 push 都 malloc 新数据区、memcpy 旧元素，
            // 再更新描述符 ptr/len/cap。语义上等价于 WASM 的扩容路径。
            let desc = as_pointer(lower_operand(ctx, base, values, string_ptrs)?)?;
            let len_slot = build_offset_ptr(ctx, builder, desc, 8, "vec_len_slot")?;
            let len = builder
                .build_load(ctx.i32_type(), len_slot, "vec_len")
                .map_err(builder_err)?
                .into_int_value();
            let new_len = builder
                .build_int_add(len, ctx.i32_type().const_int(1, false), "new_len")
                .map_err(builder_err)?;
            let elem_bytes = native_elem_size(elem_ty);
            let scale = ctx.i64_type().const_int(elem_bytes, false);
            let len64 = builder
                .build_int_z_extend(len, ctx.i64_type(), "len64")
                .map_err(builder_err)?;
            let new_len64 = builder
                .build_int_z_extend(new_len, ctx.i64_type(), "new_len64")
                .map_err(builder_err)?;
            let new_bytes = builder
                .build_int_mul(new_len64, scale, "new_bytes")
                .map_err(builder_err)?;
            let new_data = call_malloc(ctx, builder, module, new_bytes, "vec_grow")?;
            let old_data = load_vec_data(ctx, builder, desc)?;
            let copy_bytes = builder
                .build_int_mul(len64, scale, "copy_bytes")
                .map_err(builder_err)?;
            builder
                .build_memcpy(new_data, 8, old_data, 8, copy_bytes)
                .map_err(builder_err)?;
            let item = lower_operand(ctx, item, values, string_ptrs)?;
            let slot = build_elem_ptr(ctx, builder, new_data, len, elem_bytes, "push_slot")?;
            builder.build_store(slot, item).map_err(builder_err)?;
            let data_slot = build_offset_ptr(ctx, builder, desc, 0, "vec_data_slot")?;
            builder.build_store(data_slot, new_data).map_err(builder_err)?;
            let len_slot = build_offset_ptr(ctx, builder, desc, 8, "vec_len_slot")?;
            builder.build_store(len_slot, new_len).map_err(builder_err)?;
            let cap_slot = build_offset_ptr(ctx, builder, desc, 12, "vec_cap_slot")?;
            builder.build_store(cap_slot, new_len).map_err(builder_err)?;
        }
        Instr::VecSet { base, index, item, elem_ty } => {
            let desc = as_pointer(lower_operand(ctx, base, values, string_ptrs)?)?;
            let data = load_vec_data(ctx, builder, desc)?;
            let index = lower_operand(ctx, index, values, string_ptrs)?.into_int_value();
            let slot = build_elem_ptr(
                ctx,
                builder,
                data,
                index,
                native_elem_size(elem_ty),
                "vec_elem",
            )?;
            let item = lower_operand(ctx, item, values, string_ptrs)?;
            builder.build_store(slot, item).map_err(builder_err)?;
        }
        Instr::Cast { id, op, val } => {
            // u8 在 LLVM 侧以 i32 承载：u8_to_i32 恒等，i32_to_u8 截断到低 8 位。
            let v = lower_operand(ctx, val, values, string_ptrs)?.into_int_value();
            let result = match op {
                injex_ir::CastOp::U8ToI32 => v,
                injex_ir::CastOp::I32ToU8 => {
                    let mask = ctx.i32_type().const_int(255, false);
                    builder
                        .build_and(v, mask, "u8_trunc")
                        .map_err(builder_err)?
                }
                injex_ir::CastOp::I64ToI32 => {
                    builder
                        .build_int_truncate(v, ctx.i32_type(), "i64_trunc")
                        .map_err(builder_err)?
                }
            };
            values.insert(*id, result.into());
        }
        Instr::SetError { .. }
        | Instr::IsError { .. }
        | Instr::ClearError
        | Instr::ErrorMatches { .. }
        | Instr::BindCaught { .. } => {
            return Err(CodegenError { message: "原生后端暂不支持异常；请使用解释器或 -m pkg".to_owned() });
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn lower_bin<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    op: BinOp,
    lhs: &Operand,
    rhs: &Operand,
    ty: IrType,
    values: &HashMap<VarId, BasicValueEnum<'ctx>>,
    string_ptrs: &HashMap<usize, PointerValue<'ctx>>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let is_logic = matches!(op, BinOp::And | BinOp::Or);
    if is_logic || ty == IrType::Bool {
        let l = lower_operand(ctx, lhs, values, string_ptrs)?.into_int_value();
        let r = lower_operand(ctx, rhs, values, string_ptrs)?.into_int_value();
        let result: IntValue<'ctx> = match op {
            BinOp::And => builder.build_and(l, r, "and").map_err(builder_err)?,
            BinOp::Or => builder.build_or(l, r, "or").map_err(builder_err)?,
            BinOp::Eq => builder.build_int_compare(IntPredicate::EQ, l, r, "eq").map_err(builder_err)?,
            BinOp::Ne => builder.build_int_compare(IntPredicate::NE, l, r, "ne").map_err(builder_err)?,
            BinOp::Lt => builder.build_int_compare(IntPredicate::SLT, l, r, "lt").map_err(builder_err)?,
            BinOp::Gt => builder.build_int_compare(IntPredicate::SGT, l, r, "gt").map_err(builder_err)?,
            BinOp::Le => builder.build_int_compare(IntPredicate::SLE, l, r, "le").map_err(builder_err)?,
            BinOp::Ge => builder.build_int_compare(IntPredicate::SGE, l, r, "ge").map_err(builder_err)?,
            _ => return Err(CodegenError { message: "布尔类型不支持该运算符".to_owned() }),
        };
        return Ok(result.into());
    }

    let l = lower_operand(ctx, lhs, values, string_ptrs)?.into_int_value();
    let r = lower_operand(ctx, rhs, values, string_ptrs)?.into_int_value();
    let result: IntValue<'ctx> = match op {
        BinOp::Add => builder.build_int_add(l, r, "add").map_err(builder_err)?,
        BinOp::Sub => builder.build_int_sub(l, r, "sub").map_err(builder_err)?,
        BinOp::Mul => builder.build_int_mul(l, r, "mul").map_err(builder_err)?,
        BinOp::Div => builder.build_int_signed_div(l, r, "div").map_err(builder_err)?,
        BinOp::Mod => builder.build_int_signed_rem(l, r, "mod").map_err(builder_err)?,
        _ => return Err(CodegenError { message: "i32 类型不支持该运算符".to_owned() }),
    };
    Ok(result.into())
}

fn lower_unary<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    op: UnOp,
    val: &Operand,
    ty: IrType,
    values: &HashMap<VarId, BasicValueEnum<'ctx>>,
    string_ptrs: &HashMap<usize, PointerValue<'ctx>>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let v = lower_operand(ctx, val, values, string_ptrs)?.into_int_value();
    let result: IntValue<'ctx> = match op {
        UnOp::Neg => builder.build_int_neg(v, "neg").map_err(builder_err)?,
        UnOp::Not => {
            if ty != IrType::Bool {
                return Err(CodegenError { message: "'!' 需要 bool 类型".to_owned() });
            }
            builder.build_not(v, "not").map_err(builder_err)?
        }
    };
    Ok(result.into())
}

fn lower_operand<'ctx>(
    ctx: &'ctx Context,
    op: &Operand,
    values: &HashMap<VarId, BasicValueEnum<'ctx>>,
    string_ptrs: &HashMap<usize, PointerValue<'ctx>>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match op {
        Operand::ConstI32(v) => Ok(ctx.i32_type().const_int(*v as u64, true).into()),
        Operand::ConstU8(v) => Ok(ctx.i32_type().const_int(u64::from(*v), false).into()),
        Operand::ConstI64(v) => Ok(ctx.i64_type().const_int(*v as u64, true).into()),
        Operand::ConstBool(v) => Ok(ctx.bool_type().const_int(u64::from(*v), false).into()),
        Operand::Str(idx) => {
            let ptr = *string_ptrs
                .get(idx)
                .ok_or_else(|| CodegenError { message: format!("未定义的字符串常量 {}", idx) })?;
            Ok(ptr.into())
        }
        Operand::Var(id) => values
            .get(id)
            .copied()
            .ok_or_else(|| CodegenError { message: format!("未定义的值 v{}", id) }),
        Operand::Void => Err(CodegenError { message: "void 不能作为操作数".to_owned() }),
    }
}

#[allow(clippy::too_many_arguments)]
fn lower_terminator<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    term: &Terminator,
    block_map: &HashMap<BlockId, BasicBlock<'ctx>>,
    values: &HashMap<VarId, BasicValueEnum<'ctx>>,
    string_ptrs: &HashMap<usize, PointerValue<'ctx>>,
    fn_ret: &IrType,
    fn_name: &str,
) -> Result<(), CodegenError> {
    match term {
        Terminator::Ret(op) => {
            if fn_name == "main" {
                let zero = ctx.i32_type().const_zero();
                builder.build_return(Some(&zero)).map_err(builder_err)?;
                return Ok(());
            }
            if *fn_ret == IrType::Void {
                builder.build_return(None).map_err(builder_err)?;
                return Ok(());
            }
            let v = match op {
                Some(o) => lower_operand(ctx, o, values, string_ptrs)?,
                None => return Err(CodegenError { message: "非 void 函数缺少返回值".to_owned() }),
            };
            builder.build_return(Some(&v)).map_err(builder_err)?;
        }
        Terminator::Br(target) => {
            let bb = *block_map
                .get(target)
                .ok_or_else(|| CodegenError { message: format!("跳转目标不存在 bb{}", target) })?;
            builder.build_unconditional_branch(bb).map_err(builder_err)?;
        }
        Terminator::CondBr { cond, then_bb, else_bb } => {
            let cv = match cond {
                Operand::Var(id) => values
                    .get(id)
                    .copied()
                    .ok_or_else(|| CodegenError { message: "条件值未定义".to_owned() })?
                    .into_int_value(),
                Operand::ConstBool(b) => ctx.bool_type().const_int(u64::from(*b), false),
                _ => return Err(CodegenError { message: "条件必须是 bool".to_owned() }),
            };
            let t = *block_map
                .get(then_bb)
                .ok_or_else(|| CodegenError { message: "then 分支不存在".to_owned() })?;
            let e = *block_map
                .get(else_bb)
                .ok_or_else(|| CodegenError { message: "else 分支不存在".to_owned() })?;
            builder.build_conditional_branch(cv, t, e).map_err(builder_err)?;
        }
        Terminator::Throw { .. } | Terminator::Rethrow => {
            return Err(CodegenError {
                message: "原生后端暂不支持异常；请使用解释器或 -m pkg".to_owned(),
            });
        }
    }
    Ok(())
}

fn declare_printf<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>) {
    let printf_ty = ctx
        .i32_type()
        .fn_type(&[ctx.ptr_type(AddressSpace::default()).into()], true);
    module.add_function("printf", printf_ty, Some(Linkage::External));
}

fn define_print_helpers<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
) -> Result<(), CodegenError> {
    let printf = module
        .get_function("printf")
        .ok_or_else(|| CodegenError { message: "printf 未声明".to_owned() })?;
    let void_ty = ctx.void_type();
    let i8ptr = ctx.ptr_type(AddressSpace::default());

    let emit_call = |fmt: &str, extra: Option<BasicMetadataValueEnum<'_>>| -> Result<(), CodegenError> {
        let fmt_ptr = builder
            .build_global_string_ptr(fmt, "fmt")
            .map_err(builder_err)?
            .as_pointer_value();
        let mut args: Vec<BasicMetadataValueEnum<'_>> = vec![fmt_ptr.into()];
        if let Some(v) = extra {
            args.push(v);
        }
        builder.build_call(printf, &args, "call").map_err(builder_err)?;
        Ok(())
    };

    let i32_fn = module.add_function(
        "ix_print_i32",
        void_ty.fn_type(&[ctx.i32_type().into()], false),
        Some(Linkage::External),
    );
    let bb = ctx.append_basic_block(i32_fn, "entry");
    builder.position_at_end(bb);
    let v = i32_fn.get_nth_param(0).unwrap();
    emit_call("%d", Some(v.into()))?;
    builder.build_return(None).map_err(builder_err)?;

    // i64 用 %lld 完整打印，不再截断到低 32 位。
    let i64_fn = module.add_function(
        "ix_print_i64",
        void_ty.fn_type(&[ctx.i64_type().into()], false),
        Some(Linkage::External),
    );
    let bb = ctx.append_basic_block(i64_fn, "entry");
    builder.position_at_end(bb);
    let v = i64_fn.get_nth_param(0).unwrap();
    emit_call("%lld", Some(v.into()))?;
    builder.build_return(None).map_err(builder_err)?;

    let str_fn = module.add_function(
        "ix_print_str",
        void_ty.fn_type(&[i8ptr.into()], false),
        Some(Linkage::External),
    );
    let bb = ctx.append_basic_block(str_fn, "entry");
    builder.position_at_end(bb);
    let v = str_fn.get_nth_param(0).unwrap();
    emit_call("%s", Some(v.into()))?;
    builder.build_return(None).map_err(builder_err)?;

    let bool_fn = module.add_function(
        "ix_print_bool",
        void_ty.fn_type(&[ctx.bool_type().into()], false),
        Some(Linkage::External),
    );
    let bb_entry = ctx.append_basic_block(bool_fn, "entry");
    let bb_true = ctx.append_basic_block(bool_fn, "true");
    let bb_false = ctx.append_basic_block(bool_fn, "false");
    let bb_merge = ctx.append_basic_block(bool_fn, "merge");
    builder.position_at_end(bb_entry);
    let bv = bool_fn.get_nth_param(0).unwrap().into_int_value();
    let one = ctx.bool_type().const_int(1, false);
    let cond = builder
        .build_int_compare(IntPredicate::EQ, bv, one, "cond")
        .map_err(builder_err)?;
    builder
        .build_conditional_branch(cond, bb_true, bb_false)
        .map_err(builder_err)?;
    builder.position_at_end(bb_true);
    emit_call("true", None)?;
    builder.build_unconditional_branch(bb_merge).map_err(builder_err)?;
    builder.position_at_end(bb_false);
    emit_call("false", None)?;
    builder.build_unconditional_branch(bb_merge).map_err(builder_err)?;
    builder.position_at_end(bb_merge);
    builder.build_return(None).map_err(builder_err)?;

    for name in ["ix_print_space", "ix_print_nl"] {
        let f = module.add_function(name, void_ty.fn_type(&[], false), Some(Linkage::External));
        let bb = ctx.append_basic_block(f, "entry");
        builder.position_at_end(bb);
        emit_call(if name == "ix_print_nl" { "\n" } else { " " }, None)?;
        builder.build_return(None).map_err(builder_err)?;
    }

    Ok(())
}

fn ir_basic_type<'ctx>(ctx: &'ctx Context, ty: &IrType) -> BasicTypeEnum<'ctx> {
    match ty {
        IrType::Void | IrType::I32 | IrType::U8 => ctx.i32_type().into(),
        IrType::I64 => ctx.i64_type().into(),
        IrType::Bool => ctx.bool_type().into(),
        IrType::Str => ctx.ptr_type(AddressSpace::default()).into(),
        // struct/Vec 在原生后端是指向 malloc 堆块的指针（64 位）。
        IrType::Struct(_) | IrType::Vec(_) => ctx.ptr_type(AddressSpace::default()).into(),
    }
}

fn const_operand<'ctx>(ctx: &'ctx Context, op: &Operand) -> BasicValueEnum<'ctx> {
    match op {
        Operand::ConstI32(v) => ctx.i32_type().const_int(*v as u64, true).into(),
        Operand::ConstU8(v) => ctx.i32_type().const_int(u64::from(*v), false).into(),
        Operand::ConstI64(v) => ctx.i64_type().const_int(*v as u64, true).into(),
        Operand::ConstBool(v) => ctx.bool_type().const_int(u64::from(*v), false).into(),
        Operand::Str(_) => ctx.ptr_type(AddressSpace::default()).const_null().into(),
        Operand::Var(_) | Operand::Void => ctx.i32_type().const_zero().into(),
    }
}

fn builder_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError { message: format!("Builder 错误: {:?}", e) }
}
