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
use inkwell::targets::{
    CodeModel, FileType, InitializationConfig, RelocMode, Target, TargetTriple,
};
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum, FunctionType};
use inkwell::values::{
    BasicMetadataValueEnum, BasicValueEnum, FunctionValue, IntValue, PointerValue, ValueKind,
};
use inkwell::{AddressSpace, DLLStorageClass, FloatPredicate, IntPredicate, OptimizationLevel};

use injex_ir::{
    BinOp, BlockId, ExternDecl, Instr, IrType, Module as IxModule, Operand, StructInfo, Terminator,
    UnOp, VarId,
};
use injex_std::{MAX_STR_SLOT, MAX_STR_VEC_SEGMENTS};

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
    /// Linux ELF（如 x86_64-unknown-linux-gnu）。
    Elf,
    /// Windows PE（如 x86_64-pc-windows-msvc）。
    Exe,
    /// macOS Mach-O（如 aarch64-apple-darwin）。
    MachO,
    /// Windows 动态库（PE DLL；仅 Windows native）。
    Dll,
}

/// 当前主机架构在 LLVM triple / target machine 中的规范名。
/// 禁止写死 x86_64：Apple Silicon CI 与 Intel CI 必须各自生成正确架构的产物。
fn host_arch() -> Result<&'static str, CodegenError> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("x86_64"),
        "aarch64" => Ok("aarch64"),
        other => Err(CodegenError {
            message: format!("暂不支持的主机架构: {}", other),
        }),
    }
}

/// 返回目标对应的 LLVM triple 字符串；架构由 `std::env::consts::ARCH` 决定。
pub fn target_triple(target: CodegenTarget) -> Result<String, CodegenError> {
    let arch = host_arch()?;
    Ok(match target {
        CodegenTarget::Elf => format!("{}-unknown-linux-gnu", arch),
        CodegenTarget::Exe | CodegenTarget::Dll => format!("{}-pc-windows-msvc", arch),
        CodegenTarget::MachO => format!("{}-apple-darwin", arch),
    })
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

    Target::initialize_x86(&InitializationConfig::default());
    // Apple Silicon 需要注册原生 AArch64 target。用 initialize_native 而非引入
    // inkwell 的 target-aarch64 feature：后者会让未装 LLVM 19 的 Linux runner
    // 在链接通用 libLLVM 时缺少 AArch64 初始化符号。
    #[cfg(target_os = "macos")]
    Target::initialize_native(&InitializationConfig::default())
        .map_err(|e| CodegenError { message: format!("初始化原生 LLVM target 失败: {}", e) })?;
    let arch = host_arch()?;
    let triple_str = target_triple(target)?;
    let triple = TargetTriple::create(&triple_str);
    let target = Target::from_triple(&triple).map_err(|e| CodegenError {
        message: format!("无法获取目标平台: {}", e),
    })?;
    // x86_64 用 "x86-64"，aarch64 用 "generic"，避免把 CPU 写死为 x86-64。
    let cpu = if arch == "aarch64" { "generic" } else { "x86-64" };
    let tm = target
        .create_target_machine(
            &triple,
            cpu,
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
/// - MachO（macOS）：用 clang（Xcode Command Line Tools），`-Wl,-no_pie` 对齐 IR 的绝对地址重定位。
pub fn link_executable(object: &Path, output: &Path, target: CodegenTarget) -> Result<(), CodegenError> {
    let (linker, mut args): (std::path::PathBuf, Vec<String>) = match target {
        CodegenTarget::MachO => {
            if cfg!(not(target_os = "macos")) {
                return Err(CodegenError {
                    message: "Mach-O 只能在 macOS 本机链接（需 Xcode Command Line Tools）。\n目标文件已生成，请在 macOS 上运行 injex build -m macho。".to_owned(),
                });
            }
            let clang = find_in_path(&["clang"]).or_else(|| {
                let p = std::path::PathBuf::from("/usr/bin/clang");
                if p.exists() { Some(p) } else { None }
            }).ok_or_else(|| CodegenError {
                message: "找不到 clang。请安装 Xcode Command Line Tools（xcode-select --install）。".to_owned(),
            })?;
            (clang, vec!["-Wl,-no_pie".to_owned()])
        }
        CodegenTarget::Exe => {
            let clang = find_clang().ok_or_else(|| CodegenError {
                message: "找不到 clang。请安装 LLVM 19 并将其 bin 目录加入 PATH。".to_owned(),
            })?;
            (clang, vec![])
        }
        CodegenTarget::Dll => {
            if cfg!(not(target_os = "windows")) {
                return Err(CodegenError {
                    message: "DLL 产物仅 Windows native 支持（需 clang + MSVC CRT）。".to_owned(),
                });
            }
            let clang = find_clang().ok_or_else(|| CodegenError {
                message: "找不到 clang。请安装 LLVM 19 并将其 bin 目录加入 PATH。".to_owned(),
            })?;
            (clang, vec!["-shared".to_owned()])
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
    // WinApi 原语需要 Win32 导入库；仅 Windows native exe 添加。
    if matches!(target, CodegenTarget::Exe) && cfg!(target_os = "windows") {
        args.push("-luser32".to_owned());
        args.push("-lkernel32".to_owned());
        args.push("-lgdi32".to_owned());
        args.push("-lshell32".to_owned());
    }
    // math_* 内建调用 libm；Windows CRT 自带这些函数，不需要也不应加 -lm。
    if matches!(target, CodegenTarget::Elf | CodegenTarget::MachO) {
        args.push("-lm".to_owned());
    }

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

/// math_* 内建映射到 C/libm 符号；未列出的名字不视为内建，走普通函数解析。
fn math_libm_symbol(name: &str) -> Option<&'static str> {
    match name {
        "math_sqrt" => Some("sqrt"),
        "math_pow" => Some("pow"),
        "math_abs" => Some("fabs"),
        "math_floor" => Some("floor"),
        "math_ceil" => Some("ceil"),
        "math_sin" => Some("sin"),
        "math_cos" => Some("cos"),
        "math_tan" => Some("tan"),
        _ => None,
    }
}

/// WinApi 原语 → Win32 导出符号；仅 Windows native exe 使用。
fn winapi_external_symbol(name: &str) -> Option<&'static str> {
    match name {
        "ffi_win_get_std_handle" => Some("GetStdHandle"),
        "ffi_win_message_box_a" => Some("MessageBoxA"),
        _ => None,
    }
}

/// 声明 WinApi 原语用到的 Win32 外部函数。非 Windows 宿主不声明，调用点会走撤载常量。
fn declare_winapi_externs<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>) {
    if !cfg!(target_os = "windows") {
        return;
    }
    let ptr = ctx.ptr_type(AddressSpace::default()).into();
    module.add_function(
        "MessageBoxA",
        ctx.i32_type().fn_type(
            &[ctx.i64_type().into(), ptr, ptr, ctx.i32_type().into()],
            false,
        ),
        Some(Linkage::External),
    );
    module.add_function(
        "GetStdHandle",
        ctx.i64_type().fn_type(&[ctx.i32_type().into()], false),
        Some(Linkage::External),
    );
}

/// 声明源码 `extern fn` 对应的外部符号；已由 WinApi 内建声明的同名符号跳过。
fn declare_externs<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    externs: &[ExternDecl],
) {
    for ext in externs {
        if module.get_function(&ext.name).is_some() {
            continue;
        }
        let params: Vec<BasicMetadataTypeEnum<'ctx>> = ext
            .params
            .iter()
            .map(|ty| ir_basic_type(ctx, ty).into())
            .collect();
        let fn_ty = if ext.ret == IrType::Void {
            ctx.void_type().fn_type(&params, false)
        } else {
            ir_basic_type(ctx, &ext.ret).fn_type(&params, false)
        };
        module.add_function(&ext.name, fn_ty, Some(Linkage::External));
    }
}

/// 字符串内建 callee → native 侧 LLVM IR helper 名。
/// helper 由本后端直接生成 IR（仅调用 libc 原语），不引入 C 源码编译链。
fn native_str_symbol(name: &str) -> Option<&'static str> {
    match name {
        "strlen" => Some("ix_str_len"),
        "str_at" => Some("ix_str_at"),
        "str_slice" => Some("ix_str_slice"),
        "str_find" => Some("ix_str_find"),
        "str_trim" => Some("ix_str_trim"),
        "parse_i32" => Some("ix_parse_i32"),
        "parse_i64" => Some("ix_parse_i64"),
        "parse_f64" => Some("ix_parse_f64"),
        "to_string_i32" => Some("ix_to_string_i32"),
        "to_string_i64" => Some("ix_to_string_i64"),
        "to_string_u8" => Some("ix_to_string_u8"),
        "to_string_f64" => Some("ix_to_string_f64"),
        "to_string_bool" => Some("ix_to_string_bool"),
        "str_escape" => Some("ix_str_escape"),
        "str_unescape" => Some("ix_str_unescape"),
        "str_split" => Some("ix_str_split"),
        "str_bytes" => Some("ix_str_bytes"),
        "str_from_bytes" => Some("ix_str_from_bytes"),
        _ => None,
    }
}

/// 声明 libm 函数（ELF/Mach-O 链接时补 `-lm`；Windows CRT 自带同名数学函数）。
fn declare_math_libm<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>) {
    let f64ty = ctx.f64_type();
    for symbol in ["sqrt", "fabs", "floor", "ceil", "sin", "cos", "tan"] {
        module.add_function(
            symbol,
            f64ty.fn_type(&[BasicMetadataTypeEnum::from(f64ty)], false),
            Some(Linkage::External),
        );
    }
    module.add_function(
        "pow",
        f64ty.fn_type(
            &[BasicMetadataTypeEnum::from(f64ty), BasicMetadataTypeEnum::from(f64ty)],
            false,
        ),
        Some(Linkage::External),
    );
}

/// `ix_str_concat` 内部 helper 使用的 libc 声明（size_t 按目标 64 位处理）。
fn declare_str_runtime<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>) {
    let i8ptr = ctx.ptr_type(AddressSpace::default());
    let size_ty = ctx.i64_type();
    module.add_function(
        "strlen",
        size_ty.fn_type(&[i8ptr.into()], false),
        Some(Linkage::External),
    );
    // 字符串 ==/!= 比较：C strcmp 返回 0 表示相等。
    module.add_function(
        "strcmp",
        ctx.i32_type().fn_type(&[i8ptr.into(), i8ptr.into()], false),
        Some(Linkage::External),
    );
    module.add_function(
        "memcpy",
        i8ptr.fn_type(&[i8ptr.into(), i8ptr.into(), size_ty.into()], false),
        Some(Linkage::External),
    );
    // 字符串内建 helper 只借用 libc 原语；函数体仍由本后端生成 LLVM IR。
    module.add_function(
        "strstr",
        i8ptr.fn_type(&[i8ptr.into(), i8ptr.into()], false),
        Some(Linkage::External),
    );
    module.add_function(
        "strtoll",
        ctx.i64_type().fn_type(&[i8ptr.into(), i8ptr.into(), ctx.i32_type().into()], false),
        Some(Linkage::External),
    );
    module.add_function(
        "strtod",
        ctx.f64_type().fn_type(&[i8ptr.into(), i8ptr.into()], false),
        Some(Linkage::External),
    );
    let snprintf_ty = ctx
        .i32_type()
        .fn_type(&[i8ptr.into(), size_ty.into(), i8ptr.into()], true);
    module.add_function("snprintf", snprintf_ty, Some(Linkage::External));
}

/// 原生后端的错误槽：与 WASM 线性内存错误槽语义等价，用 LLVM 全局变量实现。
/// IR 层已把异常控制流显式化（IsError/CondBr 跳转到 catch 分派块），
/// 后端只需实现槽的读写，无需 setjmp/longjmp 栈展开。
struct ErrorSlots<'ctx> {
    flag: PointerValue<'ctx>,
    ty: PointerValue<'ctx>,
    value: PointerValue<'ctx>,
    name: PointerValue<'ctx>,
    msg: PointerValue<'ctx>,
    /// 指向 [N x i64] 匹配位图常量数组。
    match_bits: PointerValue<'ctx>,
}

/// 创建错误槽全局变量与匹配位图常量。
fn declare_error_slots<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    ix: &IxModule,
) -> Result<ErrorSlots<'ctx>, CodegenError> {
    let i32ty = ctx.i32_type();
    let ptrty = ctx.ptr_type(AddressSpace::default());

    let mk_i32 = |name: &str| -> PointerValue<'ctx> {
        let g = module.add_global(i32ty, None, name);
        g.set_initializer(&i32ty.const_zero());
        g.as_pointer_value()
    };
    let mk_ptr = |name: &str| -> PointerValue<'ctx> {
        let g = module.add_global(ptrty, None, name);
        g.set_initializer(&ptrty.const_null());
        g.as_pointer_value()
    };

    let flag = mk_i32("ix_err_flag");
    let ty = mk_i32("ix_err_type");
    let value = mk_ptr("ix_err_value");
    let name = mk_ptr("ix_err_name");
    let msg = mk_ptr("ix_err_msg");

    // 匹配位图：至少 1 个元素，避免零长数组。
    let n = ix.exception_match_bits.len().max(1);
    let arr_ty = ctx.i64_type().array_type(n as u32);
    let arr_val: BasicValueEnum<'ctx> = if ix.exception_match_bits.is_empty() {
        arr_ty.const_zero().into()
    } else {
        let vals: Vec<IntValue<'ctx>> = (0..n)
            .map(|i| {
                let bits = ix.exception_match_bits.get(i).copied().unwrap_or(0);
                ctx.i64_type().const_int(bits, false)
            })
            .collect();
        ctx.i64_type().const_array(&vals).into()
    };
    let bits_global = module.add_global(arr_ty, None, "ix_err_match_bits");
    bits_global.set_initializer(&arr_val);
    bits_global.set_constant(true);
    let match_bits = bits_global.as_pointer_value();

    Ok(ErrorSlots { flag, ty, value, name, msg, match_bits })
}

/// 为 symbiosis 宿主 API 生成原生 stub：原生后端没有宿主实现，
/// 默认全部拒绝 —— stub 写 PermissionDenied 错误槽并返回零值。
/// IR 在调用后插入的 IsError 检查会把异常分派到 catch，与解释器/WASM 语义一致。
fn define_symbiosis_stubs<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    ix: &IxModule,
    error_slots: &ErrorSlots<'ctx>,
) -> Result<(), CodegenError> {
    let i32ty = ctx.i32_type();
    let ptrty = ctx.ptr_type(AddressSpace::default());

    // PermissionDenied 的 struct id 与其类型名字符串指针。
    let denied_id = ix
        .structs
        .iter()
        .position(|s| s.name == "PermissionDenied")
        .ok_or_else(|| CodegenError { message: "缺少内置异常类 PermissionDenied".to_owned() })?;
    let name_id = ix
        .exception_name_string_ids
        .get(denied_id)
        .copied()
        .unwrap_or(usize::MAX);
    let denied_name = module
        .get_global(&format!(".str{}", name_id));

    for (api, class) in injex_std::API_PERMISSIONS {
        let sig = injex_ir::symbiosis_signature(api, &ix.structs);
        let (ret_ty, llvm_ret): (IrType, Option<BasicTypeEnum<'ctx>>) = match &sig {
            Some((_, r)) => (r.clone(), Some(ir_basic_type(ctx, r))),
            None => (IrType::Void, None),
        };
        // 用 IR 签名的真实参数类型，保证与调用点的 LLVM ABI 一致。
        let param_types: Vec<BasicMetadataTypeEnum<'ctx>> = match &sig {
            Some((params, _)) => params
                .iter()
                .map(|p| BasicMetadataTypeEnum::from(ir_basic_type(ctx, p)))
                .collect(),
            None => Vec::new(),
        };
        let fn_ty = match &llvm_ret {
            Some(t) => t.fn_type(&param_types, false),
            None => ctx.void_type().fn_type(&param_types, false),
        };
        let stub = module.add_function(api, fn_ty, None);
        let bb = ctx.append_basic_block(stub, "entry");
        builder.position_at_end(bb);

        // 构造 PermissionDenied 消息：'api' 需要权限 'field'（manifest [permissions].field 为 false）
        let field = class.field_name();
        let message = format!(
            "'{}' 需要权限 '{}'（manifest [permissions].{} 为 false）",
            api, field, field
        );
        let msg_ptr = builder
            .build_global_string_ptr(&message, &format!("denied_{}", api.replace("::", "_")))
            .map_err(builder_err)?
            .as_pointer_value();

        // 分配异常实例：malloc(16)，offset 0 写 message 指针。
        let size = ctx.i64_type().const_int(16, false);
        let instance = call_malloc(ctx, builder, module, size, "denied_instance")?;
        builder.build_store(instance, msg_ptr).map_err(builder_err)?;

        builder
            .build_store(error_slots.value, instance)
            .map_err(builder_err)?;
        builder
            .build_store(error_slots.ty, i32ty.const_int(denied_id as u64, false))
            .map_err(builder_err)?;
        builder.build_store(error_slots.msg, msg_ptr).map_err(builder_err)?;
        if let Some(g) = denied_name {
            let np = builder
                .build_load(ptrty, g.as_pointer_value(), "denied_name")
                .map_err(builder_err)?;
            builder.build_store(error_slots.name, np).map_err(builder_err)?;
        }
        builder
            .build_store(error_slots.flag, i32ty.const_int(1, false))
            .map_err(builder_err)?;

        // 返回零值（调用方通过 IsError 分派到 catch，不使用该返回值）。
        match &llvm_ret {
            Some(t) => {
                let zero = zero_value(ctx, &ret_ty);
                let _ = t;
                builder.build_return(Some(&zero)).map_err(builder_err)?;
            }
            None => {
                builder.build_return(None).map_err(builder_err)?;
            }
        }
    }
    Ok(())
}

/// 定义未捕获异常上报 helper：`ix_report_uncaught(name, msg)` 打印到 stderr。
/// 使用 `fprintf(stderr, "Uncaught %s: %s\n", name, msg)`，与解释器/WASM 输出一致。
fn define_report_uncaught<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    target: CodegenTarget,
) -> Result<(), CodegenError> {
    let i8ptr = ctx.ptr_type(AddressSpace::default());
    // fprintf(i8* stream, i8* fmt, ...) -> i32
    let fprintf_ty = ctx
        .i32_type()
        .fn_type(&[i8ptr.into(), i8ptr.into()], true);
    let fprintf = module
        .get_function("fprintf")
        .unwrap_or_else(|| module.add_function("fprintf", fprintf_ty, Some(Linkage::External)));

    let reporter_ty = ctx.void_type().fn_type(&[i8ptr.into(), i8ptr.into()], false);
    let reporter = module.add_function("ix_report_uncaught", reporter_ty, None);
    let bb = ctx.append_basic_block(reporter, "entry");
    builder.position_at_end(bb);
    let name = reporter.get_nth_param(0).unwrap();
    let msg = reporter.get_nth_param(1).unwrap();
    let fmt_ptr = builder
        .build_global_string_ptr("Uncaught %s: %s\n", "uncaught_fmt")
        .map_err(builder_err)?
        .as_pointer_value();
    // stderr 的取法随 CRT 不同：
    //  - glibc：导出全局 FILE* stderr，直接 load 该全局。
    //  - macOS(libSystem)：没有 _stderr 符号；stderr 是宏 (*__stderrp)，
    //    真正导出的是 FILE** __stderrp，需 load `__stderrp` 得到 FILE*。
    //  - MSVC（VS2015+ UCRT）：stderr 是宏 __acrt_iob_func(2)，不导出同名符号，
    //    直接引用会 LNK2019，改调用该函数。
    let stderr_val: BasicValueEnum<'ctx> = match target {
        CodegenTarget::Elf => {
            let stderr = module
                .get_global("stderr")
                .unwrap_or_else(|| module.add_global(i8ptr, None, "stderr"));
            builder
                .build_load(i8ptr, stderr.as_pointer_value(), "stderr_val")
                .map_err(builder_err)?
        }
        CodegenTarget::MachO => {
            let stderrp = module
                .get_global("__stderrp")
                .unwrap_or_else(|| module.add_global(i8ptr, None, "__stderrp"));
            builder
                .build_load(i8ptr, stderrp.as_pointer_value(), "stderr_val")
                .map_err(builder_err)?
        }
        CodegenTarget::Exe | CodegenTarget::Dll => {
            let i32ty = ctx.i32_type();
            let iob_ty = i8ptr.fn_type(&[i32ty.into()], false);
            let iob = module.get_function("__acrt_iob_func").unwrap_or_else(|| {
                module.add_function("__acrt_iob_func", iob_ty, Some(Linkage::External))
            });
            let call = builder
                .build_call(iob, &[i32ty.const_int(2, false).into()], "stderr_val")
                .map_err(builder_err)?;
            match call.try_as_basic_value() {
                ValueKind::Basic(v) => v,
                ValueKind::Instruction(_) => {
                    return Err(CodegenError { message: "__acrt_iob_func 无返回值".to_owned() });
                }
            }
        }
    };
    builder
        .build_call(
            fprintf,
            &[stderr_val.into(), fmt_ptr.into(), name.into(), msg.into()],
            "report",
        )
        .map_err(builder_err)?;
    builder.build_return(None).map_err(builder_err)?;
    Ok(())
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

/// 原生后端元素/字段槽位字节数：指针、i64、f64 用 8 字节，其余用 4 字节。
fn native_elem_size(ty: &IrType) -> u64 {
    match ty {
        IrType::I64 | IrType::F64 | IrType::Str | IrType::Struct(_) | IrType::Vec(_) | IrType::Fn(_, _) | IrType::Ptr(_, _) => 8,
        IrType::U16 => 2,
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
        IrType::I64 | IrType::F64 | IrType::Str | IrType::Struct(_) | IrType::Vec(_) | IrType::Fn(_, _) | IrType::Ptr(_, _) => 8,
        IrType::U16 => 2,
        _ => 4,
    }
}

fn align_up(value: u64, align: u64) -> u64 {
    (value.saturating_add(align - 1)) & !(align - 1)
}

fn native_struct_layout(info: &StructInfo) -> NativeStructLayout {
    if info.repr_c {
        return NativeStructLayout {
            offsets: info.fields.iter().map(|f| f.offset as u64).collect(),
            size: info.size as u64,
        };
    }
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
        Operand::ConstU16(_) => Ok(IrType::U16),
        Operand::ConstU32(_) => Ok(IrType::U32),
        Operand::ConstI64(_) => Ok(IrType::I64),
        Operand::ConstF64(_) => Ok(IrType::F64),
        Operand::ConstBool(_) => Ok(IrType::Bool),
        Operand::NullPtr => Ok(IrType::Ptr(Box::new(IrType::Void), false)),
        Operand::Str(_) => Ok(IrType::Str),
        Operand::WideStr(_) => Ok(IrType::Ptr(Box::new(IrType::U16), false)),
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
fn mask_i32<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    v: IntValue<'ctx>,
    bits: u32,
    signed: bool,
) -> Result<IntValue<'ctx>, CodegenError> {
    if bits == 0 || bits >= 32 { return Ok(v); }
    let ty = ctx.i32_type();
    let mask = (1u64 << bits) - 1;
    let masked = builder.build_and(v, ty.const_int(mask, false), "scalar_mask").map_err(builder_err)?;
    if !signed { return Ok(masked); }
    let sign_bit = 1u64 << (bits - 1);
    let x = builder.build_xor(masked, ty.const_int(sign_bit, false), "scalar_sign_xor").map_err(builder_err)?;
    builder.build_int_sub(x, ty.const_int(sign_bit, false), "scalar_sext").map_err(builder_err)
}

fn mask_i64<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    v: IntValue<'ctx>,
    bits: u32,
    signed: bool,
) -> Result<IntValue<'ctx>, CodegenError> {
    if bits == 0 || bits >= 64 { return Ok(v); }
    let ty = ctx.i64_type();
    let mask = (1u128 << bits) - 1;
    let masked = builder.build_and(v, ty.const_int(mask as u64, false), "scalar_mask64").map_err(builder_err)?;
    if !signed { return Ok(masked); }
    let sign_bit = 1u128 << (bits - 1);
    let x = builder.build_xor(masked, ty.const_int(sign_bit as u64, false), "scalar_sign_xor64").map_err(builder_err)?;
    builder.build_int_sub(x, ty.const_int(sign_bit as u64, false), "scalar_sext64").map_err(builder_err)
}

fn mask_scalar_native<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    v: IntValue<'ctx>,
    shape: &(u32, bool),
) -> Result<IntValue<'ctx>, CodegenError> {
    if shape.0 > 32 {
        mask_i64(ctx, builder, v, shape.0, shape.1)
    } else {
        mask_i32(ctx, builder, v, shape.0, shape.1)
    }
}

fn record_result_type(instr: &Instr, value_types: &mut HashMap<VarId, IrType>) {
    let result = match instr {
        Instr::Load { id, ty, .. }
        | Instr::Bin { id, ty, .. }
        | Instr::Unary { id, ty, .. }
        | Instr::FieldLoad { id, ty, .. }
        | Instr::PtrFromStruct { id, ty, .. } => Some((*id, ty.clone())),
        Instr::Call { id: Some(id), ty, .. } if *ty != IrType::Void => Some((*id, ty.clone())),
        Instr::IndirectCall { id: Some(id), ty, .. } if *ty != IrType::Void => Some((*id, ty.clone())),
        Instr::StructNew { id, struct_id, .. } => Some((*id, IrType::Struct(*struct_id))),
        Instr::StructCopy { id, src, .. } => operand_ir_type(src, value_types).ok().map(|ty| (*id, ty)),
        Instr::VecNew { id, elem_ty, .. } => {
            Some((*id, IrType::Vec(Box::new(elem_ty.clone()))))
        }
        Instr::VecLen { id, .. } => Some((*id, IrType::I32)),
        Instr::VecGet { id, elem_ty, .. } => Some((*id, elem_ty.clone())),
        Instr::Cast { id, op, .. } => Some((*id, op.result_type())),
        Instr::FuncAddr { id, ty, .. } => Some((*id, ty.clone())),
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
    let triple_str = target_triple(target)?;
    module.set_triple(&TargetTriple::create(&triple_str));
    let builder = ctx.create_builder();

    declare_printf(ctx, &module);
    declare_malloc(ctx, &module);
    declare_str_runtime(ctx, &module);
    declare_math_libm(ctx, &module);
    declare_winapi_externs(ctx, &module);
    declare_externs(ctx, &module, &ix.externs);
    let error_slots = declare_error_slots(ctx, &module, ix)?;
    define_print_helpers(ctx, &module, &builder)?;
    define_str_concat(ctx, &module, &builder)?;
    define_report_uncaught(ctx, &module, &builder, target)?;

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
    for (idx, units) in ix.wide_strings.iter().enumerate() {
        let values: Vec<_> = units
            .iter()
            .map(|u| ctx.i16_type().const_int(u64::from(*u), false))
            .collect();
        let array_ty = ctx.i16_type().array_type(values.len() as u32);
        let gv = module.add_global(array_ty, Some(AddressSpace::default()), &format!(".wstr{}", idx));
        gv.set_initializer(&ctx.i16_type().const_array(&values));
        gv.set_constant(true);
        let ptr = gv.as_pointer_value();
        let i16_ptr = builder
            .build_bit_cast(ptr, ctx.ptr_type(AddressSpace::default()), &format!("wstr_cast{}", idx))
            .map_err(builder_err)?
            .into_pointer_value();
        string_ptrs.insert(wide_key(idx), i16_ptr);
    }

    // 宿主 API 原生 stub（默认拒绝 → PermissionDenied 错误槽）。
    define_symbiosis_stubs(ctx, &module, &builder, ix, &error_slots)?;
    // 字符串内建：纯 LLVM IR helper（错误写 InvalidArgument 槽）。
    define_str_builtins(ctx, &module, &builder, ix, &error_slots, &string_ptrs)?;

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
        if f.is_export {
            fv.as_global_value().set_dll_storage_class(DLLStorageClass::Export);
        }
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
                    &value_types, &error_slots, &ix.exception_name_string_ids,
                    &ix.exception_ordinals,
                )?;
                record_result_type(instr, &mut value_types);
            }
            let term = b.term.as_ref().ok_or_else(|| CodegenError {
                message: format!("函数 {} 的基本块 {} 缺少终止符", f.name, b.id),
            })?;
            lower_terminator(
                ctx, &builder, &module, term, &block_map, &values, &string_ptrs, &f.ret, &f.name,
                &error_slots,
            )?;
        }
    }

    // ISSUE-36 拆半：DLL 产物若未定义用户 DllMain，合成库内默认入口（返回 TRUE=1）。
    // 已定义 #[export] pub fn DllMain(...) 时跳过，由用户入口替换默认入口。
    if target == CodegenTarget::Dll && module.get_function("DllMain").is_none() {
        let i64_ty = ctx.i64_type();
        let i32_ty = ctx.i32_type();
        let fn_ty = i32_ty.fn_type(
            &[i64_ty.into(), i32_ty.into(), i64_ty.into()],
            false,
        );
        let fv = module.add_function("DllMain", fn_ty, None);
        fv.as_global_value().set_dll_storage_class(DLLStorageClass::Export);
        let bb = ctx.append_basic_block(fv, "entry");
        builder.position_at_end(bb);
        builder.build_return(Some(&i32_ty.const_int(1, false)))
            .map_err(builder_err)?;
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
    error_slots: &ErrorSlots<'ctx>,
    exception_name_string_ids: &[usize],
    exception_ordinals: &[usize],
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
        Instr::Bin { id, op, lhs, rhs, ty, operand_ty } => {
            let result = lower_bin(
                ctx, builder, module, *op, lhs, rhs, ty.clone(), operand_ty.clone(), values,
                string_ptrs,
            )?;
            values.insert(*id, result);
        }
        Instr::Unary { id, op, val, ty } => {
            let result = lower_unary(ctx, builder, *op, val, ty.clone(), values, string_ptrs)?;
            values.insert(*id, result);
        }
        Instr::IndirectCall { id, callee, args, ty } => {
            let ptr = lower_operand(ctx, callee, values, string_ptrs)?.into_pointer_value();
            let param_types: Vec<BasicMetadataTypeEnum<'ctx>> = args
                .iter()
                .map(|a| {
                    operand_ir_type(a, value_types)
                        .map(|t| BasicMetadataTypeEnum::from(ir_basic_type(ctx, &t)))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let fn_ty = if *ty == IrType::Void {
                ctx.void_type().fn_type(&param_types, false)
            } else {
                ir_basic_type(ctx, ty).fn_type(&param_types, false)
            };
            let call_args: Vec<BasicMetadataValueEnum<'ctx>> = args
                .iter()
                .map(|a| lower_operand(ctx, a, values, string_ptrs).map(BasicMetadataValueEnum::from))
                .collect::<Result<Vec<_>, _>>()?;
            let call = builder
                .build_indirect_call(fn_ty, ptr, &call_args, "indirect_call")
                .map_err(builder_err)?;
            if let Some(id) = id {
                match call.try_as_basic_value() {
                    ValueKind::Basic(v) => { values.insert(*id, v); }
                    ValueKind::Instruction(_) => {
                        return Err(CodegenError { message: "间接调用无返回值".to_owned() });
                    }
                }
            }
        }
        Instr::FuncAddr { id, name, .. } => {
            let fv = func_values.get(name).copied().or_else(|| module.get_function(name)).ok_or_else(|| {
                CodegenError { message: format!("函数 '{}' 未声明，无法取地址", name) }
            })?;
            values.insert(*id, fv.as_global_value().as_pointer_value().into());
        }
        Instr::Call { id, callee, args, ty } => {
            // WinApi 最小 FFI 原语：仅 Windows native exe 承诺实际调用；
            // 其它宿主在编译期警告并降级为撤载常量，避免生成无法链接的符号。
            if injex_ir::winapi_signature(callee).is_some() {
                let basic = if !cfg!(target_os = "windows") {
                    if callee == "ffi_winapi_available" {
                        eprintln!(
                            "injex: 警告: WinApi 原语 '{}' 仅 Windows native exe 支持，已取消调用",
                            callee
                        );
                    }
                    match ty {
                        IrType::I64 => ctx.i64_type().const_zero().into(),
                        _ => ctx.i32_type().const_zero().into(),
                    }
                } else if callee == "ffi_winapi_available" {
                    ctx.i32_type().const_int(1, false).into()
                } else if let Some(symbol) = winapi_external_symbol(callee) {
                    let fv = module.get_function(symbol).ok_or_else(|| {
                        CodegenError { message: format!("WinApi 符号 {} 未声明", symbol) }
                    })?;
                    let mut call_args: Vec<BasicMetadataValueEnum<'ctx>> = args
                        .iter()
                        .map(|a| {
                            lower_operand(ctx, a, values, string_ptrs).map(BasicMetadataValueEnum::from)
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    if symbol == "MessageBoxA" {
                        call_args.insert(0, ctx.i64_type().const_zero().into());
                    }
                    let call = builder
                        .build_call(fv, &call_args, &format!("call_{}", symbol))
                        .map_err(builder_err)?;
                    match call.try_as_basic_value() {
                        ValueKind::Basic(v) => v,
                        ValueKind::Instruction(_) => {
                            return Err(CodegenError {
                                message: format!("WinApi 函数 {} 未返回值", symbol),
                            })
                        }
                    }
                } else {
                    return Err(CodegenError {
                        message: format!("未实现的 WinApi 原语 {}", callee),
                    });
                };
                if let Some(id) = id {
                    values.insert(*id, basic);
                }
                return Ok(());
            }
            // math_* 内建优先：即使源码定义了同名函数，也只解析到 libm 声明。
            let fv = if let Some(symbol) = native_str_symbol(callee) {
                module
                    .get_function(symbol)
                    .ok_or_else(|| CodegenError { message: format!("字符串内建 {} 未定义", symbol) })?
            } else if let Some(symbol) = math_libm_symbol(callee) {
                module
                    .get_function(symbol)
                    .ok_or_else(|| CodegenError { message: format!("libm 函数 {} 未声明", symbol) })?
            } else {
                func_values
                    .get(callee)
                    .copied()
                    .or_else(|| module.get_function(callee))
                    .ok_or_else(|| CodegenError { message: format!("未声明的函数 {}", callee) })?
            };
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
        Instr::FieldStore { base, offset, val, .. } => {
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
            let len_slot = build_offset_ptr(ctx, builder, desc, 8, "vec_len_slot")?;
            let len = builder
                .build_load(ctx.i32_type(), len_slot, "vec_len")
                .map_err(builder_err)?
                .into_int_value();
            let index = lower_operand(ctx, index, values, string_ptrs)?.into_int_value();
            let f = builder
                .get_insert_block()
                .and_then(|bb| bb.get_parent())
                .ok_or_else(|| CodegenError { message: "Vec 下标检查缺少当前函数".to_owned() })?;
            let oob_bb = ctx.append_basic_block(f, "vec_get_oob");
            let ok_bb = ctx.append_basic_block(f, "vec_get_ok");
            let done_bb = ctx.append_basic_block(f, "vec_get_done");

            let neg = builder
                .build_int_compare(IntPredicate::SLT, index, ctx.i32_type().const_zero(), "vec_idx_neg")
                .map_err(builder_err)?;
            let too_large = builder
                .build_int_compare(IntPredicate::SGE, index, len, "vec_idx_oob")
                .map_err(builder_err)?;
            let oob = builder.build_or(neg, too_large, "vec_oob").map_err(builder_err)?;
            builder
                .build_conditional_branch(oob, oob_bb, ok_bb)
                .map_err(builder_err)?;

            // 越界：写可 catch 的 InvalidArgument 错误槽，结果为类型正确的零值。
            builder.position_at_end(oob_bb);
            let invalid_id = structs
                .iter()
                .position(|s| s.name == "InvalidArgument")
                .ok_or_else(|| CodegenError { message: "缺少内置异常类 InvalidArgument".to_owned() })?;
            let name_id = exception_name_string_ids
                .get(invalid_id)
                .copied()
                .ok_or_else(|| CodegenError { message: "InvalidArgument 缺少类型名字符串".to_owned() })?;
            let name_ptr = string_ptrs.get(&name_id).copied().ok_or_else(|| CodegenError {
                message: "InvalidArgument 类型名指针缺失".to_owned(),
            })?;
            let msg_ptr = builder
                .build_global_string_ptr("Vec 下标越界", "vec_oob_msg")
                .map_err(builder_err)?
                .as_pointer_value();
            let instance = call_malloc(ctx, builder, module, ctx.i64_type().const_int(16, false), "vec_oob_instance")?;
            builder.build_store(instance, msg_ptr).map_err(builder_err)?;
            builder.build_store(error_slots.value, instance).map_err(builder_err)?;
            builder
                .build_store(error_slots.ty, ctx.i32_type().const_int(invalid_id as u64, false))
                .map_err(builder_err)?;
            builder.build_store(error_slots.msg, msg_ptr).map_err(builder_err)?;
            builder.build_store(error_slots.name, name_ptr).map_err(builder_err)?;
            builder
                .build_store(error_slots.flag, ctx.i32_type().const_int(1, false))
                .map_err(builder_err)?;
            builder.build_unconditional_branch(done_bb).map_err(builder_err)?;

            // 正常路径：保持原下标读取。
            builder.position_at_end(ok_bb);
            let data = load_vec_data(ctx, builder, desc)?;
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
            builder.build_unconditional_branch(done_bb).map_err(builder_err)?;

            builder.position_at_end(done_bb);
            let phi = builder
                .build_phi(ir_basic_type(ctx, elem_ty), "vec_get_res")
                .map_err(builder_err)?;
            let zero = zero_value(ctx, elem_ty);
            phi.add_incoming(&[(&zero, oob_bb), (&v, ok_bb)]);
            values.insert(*id, phi.as_basic_value());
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
        Instr::PtrFromStruct { id, val, .. } => {
            let v = lower_operand(ctx, val, values, string_ptrs)?;
            values.insert(*id, v);
        }
        Instr::Cast { id, op, val } => {
            use injex_ir::CastOp;
            let v = lower_operand(ctx, val, values, string_ptrs)?.into_int_value();
            let i32ty = ctx.i32_type();
            let i64ty = ctx.i64_type();
            let result = match op {
                CastOp::U8ToI32 => v,
                CastOp::I32ToU8 => {
                    builder.build_and(v, i32ty.const_int(255, false), "u8_trunc").map_err(builder_err)?
                }
                CastOp::I64ToI32 => {
                    builder.build_int_truncate(v, i32ty, "i64_trunc").map_err(builder_err)?
                }
                CastOp::ScalarToI32 { bits, signed } => {
                    if *bits <= 32 {
                        mask_i32(ctx, builder, v, *bits, *signed)?
                    } else {
                        let masked = mask_i64(ctx, builder, v, *bits, *signed)?;
                        builder.build_int_truncate(masked, i32ty, "scalar64_trunc").map_err(builder_err)?
                    }
                }
                CastOp::ScalarToU8 { bits, signed } => {
                    let m = if *bits <= 32 {
                        mask_i32(ctx, builder, v, *bits, *signed)?
                    } else {
                        let masked = mask_i64(ctx, builder, v, *bits, *signed)?;
                        builder.build_int_truncate(masked, i32ty, "scalar64_trunc").map_err(builder_err)?
                    };
                    builder.build_and(m, i32ty.const_int(255, false), "u8_trunc").map_err(builder_err)?
                }
                CastOp::ScalarToI64 { bits, signed } => {
                    if *bits <= 32 {
                        let masked = mask_i32(ctx, builder, v, *bits, *signed)?;
                        if *signed {
                            builder.build_int_s_extend(masked, i64ty, "scalar_sext64").map_err(builder_err)?
                        } else {
                            builder.build_int_z_extend(masked, i64ty, "scalar_zext64").map_err(builder_err)?
                        }
                    } else {
                        mask_i64(ctx, builder, v, *bits, *signed)?
                    }
                }
                CastOp::I32ToScalar { bits, signed } => {
                    if *bits <= 32 {
                        mask_i32(ctx, builder, v, *bits, *signed)?
                    } else {
                        let ext = if *signed {
                            builder.build_int_s_extend(v, i64ty, "i32_sext64").map_err(builder_err)?
                        } else {
                            builder.build_int_z_extend(v, i64ty, "i32_zext64").map_err(builder_err)?
                        };
                        mask_i64(ctx, builder, ext, *bits, *signed)?
                    }
                }
                CastOp::U8ToScalar { bits, signed } => {
                    let u = mask_i32(ctx, builder, v, 8, false)?;
                    if *bits <= 32 {
                        mask_i32(ctx, builder, u, *bits, *signed)?
                    } else {
                        let ext = builder.build_int_z_extend(u, i64ty, "u8_zext64").map_err(builder_err)?;
                        mask_i64(ctx, builder, ext, *bits, *signed)?
                    }
                }
                CastOp::I64ToScalar { bits, signed } => {
                    if *bits <= 32 {
                        let t = builder.build_int_truncate(v, i32ty, "i64_trunc").map_err(builder_err)?;
                        mask_i32(ctx, builder, t, *bits, *signed)?
                    } else {
                        mask_i64(ctx, builder, v, *bits, *signed)?
                    }
                }
                CastOp::ScalarToScalar { from, to } => {
                    let src = mask_scalar_native(ctx, builder, v, from)?;
                    if from.0 <= 32 && to.0 > 32 {
                        let ext = if from.1 {
                            builder.build_int_s_extend(src, i64ty, "scalar_sext64").map_err(builder_err)?
                        } else {
                            builder.build_int_z_extend(src, i64ty, "scalar_zext64").map_err(builder_err)?
                        };
                        mask_i64(ctx, builder, ext, to.0, to.1)?
                    } else if from.0 > 32 && to.0 <= 32 {
                        let t = builder.build_int_truncate(src, i32ty, "scalar64_trunc").map_err(builder_err)?;
                        mask_i32(ctx, builder, t, to.0, to.1)?
                    } else {
                        mask_scalar_native(ctx, builder, src, to)?
                    }
                }
            };
            values.insert(*id, result.into());
        }
        Instr::SetError { struct_id, value } => {
            // 异常实例是指向 struct 堆块的 i8*；Error.message 为偏移 0 的 string 字段。
            let v = lower_operand(ctx, value, values, string_ptrs)?;
            let v_ptr = as_pointer(v)?;
            let i32ty = ctx.i32_type();
            let ptrty = ctx.ptr_type(AddressSpace::default());
            builder.build_store(error_slots.value, v_ptr).map_err(builder_err)?;
            builder
                .build_store(error_slots.ty, i32ty.const_int(*struct_id as u64, false))
                .map_err(builder_err)?;
            // ERR_MSG = load(value + 0)：message 字段（string 槽指针，即 i8*）。
            let msg = builder
                .build_load(ptrty, v_ptr, "err_msg")
                .map_err(builder_err)?;
            builder.build_store(error_slots.msg, msg).map_err(builder_err)?;
            // ERR_NAME = 类型名字符串池指针。
            let name_id = exception_name_string_ids
                .get(*struct_id)
                .copied()
                .unwrap_or(usize::MAX);
            let name_ptr = string_ptrs.get(&name_id).copied().ok_or_else(|| CodegenError {
                message: format!("异常类型 #{} 缺少类型名字符串", struct_id),
            })?;
            builder.build_store(error_slots.name, name_ptr).map_err(builder_err)?;
            // ERR_FLAG = 1（最后写，作为发布屏障）。
            builder
                .build_store(error_slots.flag, i32ty.const_int(1, false))
                .map_err(builder_err)?;
        }
        Instr::IsError { id } => {
            let flag = builder
                .build_load(ctx.i32_type(), error_slots.flag, "is_err")
                .map_err(builder_err)?;
            values.insert(*id, flag);
        }
        Instr::ClearError => {
            builder
                .build_store(error_slots.flag, ctx.i32_type().const_zero())
                .map_err(builder_err)?;
        }
        Instr::ErrorMatches { id, struct_id } => {
            // bits = match_bits[type_id]; matched = (bits >> ordinal(struct_id)) & 1。
            // 位移用异常类序号而非 struct 全局下标（根因修复，避免 1u64 << 64 溢出）。
            let ordinal = exception_ordinals
                .get(*struct_id)
                .copied()
                .unwrap_or(usize::MAX);
            let i32ty = ctx.i32_type();
            let i64ty = ctx.i64_type();
            let type_id = builder
                .build_load(i32ty, error_slots.ty, "err_type")
                .map_err(builder_err)?
                .into_int_value();
            let arr_ty = i64ty.array_type(exception_name_string_ids.len().max(1) as u32);
            let slot = unsafe {
                builder.build_gep(
                    arr_ty,
                    error_slots.match_bits,
                    &[i32ty.const_zero(), type_id],
                    "bits_slot",
                )
            }
            .map_err(builder_err)?;
            let bits = builder
                .build_load(i64ty, slot, "bits")
                .map_err(builder_err)?
                .into_int_value();
            let shifted = builder
                .build_right_shift(bits, i64ty.const_int(ordinal as u64, false), false, "shift")
                .map_err(builder_err)?;
            let masked = builder
                .build_and(shifted, i64ty.const_int(1, false), "matched")
                .map_err(builder_err)?;
            let matched_i32 = builder
                .build_int_truncate(masked, i32ty, "matched_i32")
                .map_err(builder_err)?;
            values.insert(*id, matched_i32.into());
        }
        Instr::BindCaught { id, .. } => {
            let ptrty = ctx.ptr_type(AddressSpace::default());
            let caught = builder
                .build_load(ptrty, error_slots.value, "caught")
                .map_err(builder_err)?;
            values.insert(*id, caught);
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn lower_bin<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    module: &Module<'ctx>,
    op: BinOp,
    lhs: &Operand,
    rhs: &Operand,
    ty: IrType,
    operand_ty: IrType,
    values: &HashMap<VarId, BasicValueEnum<'ctx>>,
    string_ptrs: &HashMap<usize, PointerValue<'ctx>>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // 字符串比较：operand_ty=Str、结果 ty=Bool；strcmp 返回 0 表示相等。
    // 必须在下面的 ty==Str 拼接分支与整数路径之前处理。
    if operand_ty == IrType::Str && matches!(op, BinOp::Eq | BinOp::Ne) {
        let l = lower_operand(ctx, lhs, values, string_ptrs)?.into_pointer_value();
        let r = lower_operand(ctx, rhs, values, string_ptrs)?.into_pointer_value();
        let strcmp = module
            .get_function("strcmp")
            .ok_or_else(|| CodegenError { message: "strcmp 未声明".to_owned() })?;
        let call = builder
            .build_call(strcmp, &[l.into(), r.into()], "strcmp")
            .map_err(builder_err)?;
        let cmp = match call.try_as_basic_value() {
            ValueKind::Basic(v) => v.into_int_value(),
            ValueKind::Instruction(_) => {
                return Err(CodegenError { message: "strcmp 未返回结果".to_owned() })
            }
        };
        let zero = ctx.i32_type().const_zero();
        let eq = builder
            .build_int_compare(IntPredicate::EQ, cmp, zero, "str_eq")
            .map_err(builder_err)?;
        let result = if op == BinOp::Eq {
            eq
        } else {
            // eq 是 i1，直接取反；不能再与 i32 零比较。
            builder.build_not(eq, "str_ne").map_err(builder_err)?
        };
        return Ok(result.into());
    }

    // 字符串 ABI 为 i8*，不能走下面的 into_int_value 整数路径。
    if ty == IrType::Str {
        if op != BinOp::Add {
            return Err(CodegenError { message: "字符串只支持 '+' 拼接".to_owned() });
        }
        let l = lower_operand(ctx, lhs, values, string_ptrs)?.into_pointer_value();
        let r = lower_operand(ctx, rhs, values, string_ptrs)?.into_pointer_value();
        let concat = module
            .get_function("ix_str_concat")
            .ok_or_else(|| CodegenError { message: "ix_str_concat 未定义".to_owned() })?;
        return match builder
            .build_call(concat, &[l.into(), r.into()], "concat")
            .map_err(builder_err)?
            .try_as_basic_value()
        {
            ValueKind::Basic(value) => Ok(value),
            ValueKind::Instruction(_) => {
                Err(CodegenError { message: "字符串拼接未返回结果".to_owned() })
            }
        };
    }

    // f64 路径：算术保持 FloatValue；比较产出 i1（IR 结果类型 Bool），
    // 不能对 FloatValue 调 into_int_value。
    if operand_ty == IrType::F64 {
        let l = lower_operand(ctx, lhs, values, string_ptrs)?.into_float_value();
        let r = lower_operand(ctx, rhs, values, string_ptrs)?.into_float_value();
        return match op {
            BinOp::Add => Ok(builder.build_float_add(l, r, "fadd").map_err(builder_err)?.into()),
            BinOp::Sub => Ok(builder.build_float_sub(l, r, "fsub").map_err(builder_err)?.into()),
            BinOp::Mul => Ok(builder.build_float_mul(l, r, "fmul").map_err(builder_err)?.into()),
            BinOp::Div => Ok(builder.build_float_div(l, r, "fdiv").map_err(builder_err)?.into()),
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Gt | BinOp::Le | BinOp::Ge => {
                let pred = match op {
                    BinOp::Eq => FloatPredicate::OEQ,
                    BinOp::Ne => FloatPredicate::ONE,
                    BinOp::Lt => FloatPredicate::OLT,
                    BinOp::Gt => FloatPredicate::OGT,
                    BinOp::Le => FloatPredicate::OLE,
                    BinOp::Ge => FloatPredicate::OGE,
                    _ => unreachable!(),
                };
                Ok(builder
                    .build_float_compare(pred, l, r, "fcmp")
                    .map_err(builder_err)?
                    .into())
            }
            _ => Err(CodegenError { message: "运算符不支持 f64 操作数".to_owned() }),
        };
    }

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
        BinOp::BitAnd => builder.build_and(l, r, "bitand").map_err(builder_err)?,
        BinOp::BitOr => builder.build_or(l, r, "bitor").map_err(builder_err)?,
        BinOp::BitXor => builder.build_xor(l, r, "bitxor").map_err(builder_err)?,
        BinOp::Shl => builder.build_left_shift(l, r, "shl").map_err(builder_err)?,
        BinOp::Shr => builder.build_right_shift(l, r, true, "shr").map_err(builder_err)?,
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
    if ty == IrType::F64 {
        if op != UnOp::Neg {
            return Err(CodegenError { message: "'!' 需要 bool 类型".to_owned() });
        }
        let v = lower_operand(ctx, val, values, string_ptrs)?.into_float_value();
        return Ok(builder.build_float_neg(v, "fneg").map_err(builder_err)?.into());
    }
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
        Operand::ConstU16(v) => Ok(ctx.i16_type().const_int(u64::from(*v), false).into()),
        Operand::ConstU32(v) => Ok(ctx.i32_type().const_int(u64::from(*v), false).into()),
        Operand::ConstI64(v) => Ok(ctx.i64_type().const_int(*v as u64, true).into()),
        Operand::ConstF64(v) => Ok(ctx.f64_type().const_float(*v).into()),
        Operand::ConstBool(v) => Ok(ctx.bool_type().const_int(u64::from(*v), false).into()),
        Operand::NullPtr => Ok(ctx.ptr_type(AddressSpace::default()).const_null().into()),
        Operand::Str(idx) => {
            let ptr = *string_ptrs
                .get(idx)
                .ok_or_else(|| CodegenError { message: format!("未定义的字符串常量 {}", idx) })?;
            Ok(ptr.into())
        }
        Operand::WideStr(idx) => {
            let ptr = *string_ptrs
                .get(&wide_key(*idx))
                .ok_or_else(|| CodegenError { message: format!("未定义的宽字符串常量 {}", idx) })?;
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
    module: &Module<'ctx>,
    term: &Terminator,
    block_map: &HashMap<BlockId, BasicBlock<'ctx>>,
    values: &HashMap<VarId, BasicValueEnum<'ctx>>,
    string_ptrs: &HashMap<usize, PointerValue<'ctx>>,
    fn_ret: &IrType,
    fn_name: &str,
    error_slots: &ErrorSlots<'ctx>,
) -> Result<(), CodegenError> {
    match term {
        Terminator::Ret(op) => {
            if fn_name == "main" {
                build_main_return(ctx, builder, module, error_slots)?;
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
            let raw = match cond {
                Operand::Var(id) => values
                    .get(id)
                    .copied()
                    .ok_or_else(|| CodegenError { message: "条件值未定义".to_owned() })?
                    .into_int_value(),
                Operand::ConstBool(b) => ctx.bool_type().const_int(u64::from(*b), false),
                _ => return Err(CodegenError { message: "条件必须是 bool".to_owned() }),
            };
            // 异常分派条件（IsError/ErrorMatches）在 IR 中是 i32，LLVM 分支需要 i1。
            let cv = if raw.get_type().get_bit_width() == 1 {
                raw
            } else {
                let zero = raw.get_type().const_zero();
                builder
                    .build_int_compare(IntPredicate::NE, raw, zero, "cond_i1")
                    .map_err(builder_err)?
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
            // 错误槽已由 SetError 填好，终止符只需按函数签名返回。
            // 调用方在 Call 后由 IR 插入的 IsError 检查负责分派到 catch 或继续上抛。
            if fn_name == "main" {
                // main 内直接抛出且未被 catch：统一走未捕获上报。
                build_main_return(ctx, builder, module, error_slots)?;
                return Ok(());
            }
            if *fn_ret == IrType::Void {
                builder.build_return(None).map_err(builder_err)?;
            } else {
                let zero = zero_value(ctx, fn_ret);
                builder.build_return(Some(&zero)).map_err(builder_err)?;
            }
        }
    }
    Ok(())
}

/// main 的返回：若错误槽残留未捕获异常，打印 `Uncaught T: msg` 到 stderr 并返回 1，
/// 否则返回 0。与解释器/WASM runtime 的未捕获异常行为对齐。
fn build_main_return<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    module: &Module<'ctx>,
    slots: &ErrorSlots<'ctx>,
) -> Result<(), CodegenError> {
    let i32ty = ctx.i32_type();
    let flag = builder
        .build_load(i32ty, slots.flag, "uncaught_flag")
        .map_err(builder_err)?
        .into_int_value();
    let zero = i32ty.const_zero();
    let cond = builder
        .build_int_compare(IntPredicate::NE, flag, zero, "uncaught_cond")
        .map_err(builder_err)?;
    let catch_bb = ctx.append_basic_block(builder.get_insert_block().unwrap().get_parent().unwrap(), "uncaught");
    let normal_bb = ctx.append_basic_block(builder.get_insert_block().unwrap().get_parent().unwrap(), "normal_ret");
    builder
        .build_conditional_branch(cond, catch_bb, normal_bb)
        .map_err(builder_err)?;

    builder.position_at_end(catch_bb);
    let reporter = module
        .get_function("ix_report_uncaught")
        .ok_or_else(|| CodegenError { message: "ix_report_uncaught 未声明".to_owned() })?;
    let name = builder
        .build_load(ctx.ptr_type(AddressSpace::default()), slots.name, "uncaught_name")
        .map_err(builder_err)?;
    let msg = builder
        .build_load(ctx.ptr_type(AddressSpace::default()), slots.msg, "uncaught_msg")
        .map_err(builder_err)?;
    builder
        .build_call(reporter, &[name.into(), msg.into()], "report")
        .map_err(builder_err)?;
    let one = i32ty.const_int(1, false);
    builder.build_return(Some(&one)).map_err(builder_err)?;

    builder.position_at_end(normal_bb);
    builder.build_return(Some(&zero)).map_err(builder_err)?;
    Ok(())
}

/// 返回类型的零值（用于异常路径的占位返回）。
fn zero_value<'ctx>(ctx: &'ctx Context, ty: &IrType) -> BasicValueEnum<'ctx> {
    match ty {
        IrType::I32 | IrType::U8 | IrType::U32 => ctx.i32_type().const_zero().into(),
        IrType::U16 => ctx.i16_type().const_zero().into(),
        IrType::I64 => ctx.i64_type().const_zero().into(),
        IrType::F64 => ctx.f64_type().const_zero().into(),
        IrType::Bool => ctx.bool_type().const_zero().into(),
        IrType::Str | IrType::Struct(_) | IrType::Vec(_) | IrType::Fn(_, _) | IrType::Ptr(_, _) => {
            ctx.ptr_type(AddressSpace::default()).const_null().into()
        }
        IrType::Void => ctx.i32_type().const_zero().into(),
    }
}

fn declare_printf<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>) {
    let printf_ty = ctx
        .i32_type()
        .fn_type(&[ctx.ptr_type(AddressSpace::default()).into()], true);
    module.add_function("printf", printf_ty, Some(Linkage::External));
}

/// 定义内部字符串拼接 helper：`ix_str_concat(i8*, i8*) -> i8*`。
/// 结果由 malloc 分配（len1+len2+1 字节），保持字符串 ABI 为以 NUL 结尾的 i8*。
fn define_str_concat<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
) -> Result<(), CodegenError> {
    let i8ptr = ctx.ptr_type(AddressSpace::default());
    let i64ty = ctx.i64_type();
    let concat_fn = module.add_function(
        "ix_str_concat",
        i8ptr.fn_type(&[i8ptr.into(), i8ptr.into()], false),
        Some(Linkage::External),
    );
    let bb = ctx.append_basic_block(concat_fn, "entry");
    builder.position_at_end(bb);
    let lhs = concat_fn.get_nth_param(0).unwrap().into_pointer_value();
    let rhs = concat_fn.get_nth_param(1).unwrap().into_pointer_value();
    let strlen = module
        .get_function("strlen")
        .ok_or_else(|| CodegenError { message: "strlen 未声明".to_owned() })?;
    let memcpy = module
        .get_function("memcpy")
        .ok_or_else(|| CodegenError { message: "memcpy 未声明".to_owned() })?;

    let strlen_len = |ptr: PointerValue<'ctx>, name: &str| -> Result<IntValue<'ctx>, CodegenError> {
        let value = match builder
            .build_call(strlen, &[ptr.into()], name)
            .map_err(builder_err)?
            .try_as_basic_value()
        {
            ValueKind::Basic(v) => v,
            ValueKind::Instruction(_) => {
                return Err(CodegenError { message: "strlen 未返回长度".to_owned() });
            }
        };
        match value {
            BasicValueEnum::IntValue(v) => Ok(v),
            _ => Err(CodegenError { message: "strlen 返回值类型错误".to_owned() }),
        }
    };

    let lhs_len = strlen_len(lhs, "len1")?;
    let rhs_len = strlen_len(rhs, "len2")?;
    let total = builder
        .build_int_add(lhs_len, rhs_len, "concat_len")
        .map_err(builder_err)?;
    let size = builder
        .build_int_add(total, i64ty.const_int(1, false), "concat_size")
        .map_err(builder_err)?;
    let dst = call_malloc(ctx, builder, module, size, "concat_buf")?;
    builder
        .build_call(memcpy, &[dst.into(), lhs.into(), lhs_len.into()], "copy_lhs")
        .map_err(builder_err)?;
    // SAFETY: GEP 仅按字节偏移计算 rhs 拷贝目标地址，写入长度由 strlen 结果保证。
    let dst_tail = unsafe {
        builder.build_gep(ctx.i8_type(), dst, &[lhs_len], "concat_tail")
    }
    .map_err(builder_err)?;
    builder
        .build_call(memcpy, &[dst_tail.into(), rhs.into(), rhs_len.into()], "copy_rhs")
        .map_err(builder_err)?;
    // SAFETY: GEP 仅计算 total 处的 NUL 字节地址，缓冲区已由 malloc(total+1) 分配。
    let nul_ptr = unsafe {
        builder.build_gep(ctx.i8_type(), dst, &[total], "concat_nul")
    }
    .map_err(builder_err)?;
    builder
        .build_store(nul_ptr, ctx.i8_type().const_zero())
        .map_err(builder_err)?;
    builder.build_return(Some(&dst)).map_err(builder_err)?;
    Ok(())
}

/// 取内建调用的基本返回值（字符串内建没有 void 调用）。
fn str_call_value<'ctx>(
    call: inkwell::values::CallSiteValue<'ctx>,
    name: &str,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    match call.try_as_basic_value() {
        ValueKind::Basic(v) => Ok(v),
        ValueKind::Instruction(_) => {
            Err(CodegenError { message: format!("{} 未返回值", name) })
        }
    }
}

/// 写 InvalidArgument 错误槽并从当前 helper 返回零值；IR 的 IsError 分派据此进 catch。
#[allow(clippy::too_many_arguments)]
fn build_str_builtin_fail<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    module: &Module<'ctx>,
    error_slots: &ErrorSlots<'ctx>,
    invalid_id: usize,
    name_ptr: PointerValue<'ctx>,
    ret_ty: &IrType,
    msg: &str,
) -> Result<(), CodegenError> {
    let i32ty = ctx.i32_type();
    let msg_ptr = builder
        .build_global_string_ptr(msg, "str_err_msg")
        .map_err(builder_err)?
        .as_pointer_value();
    let instance = call_malloc(ctx, builder, module, ctx.i64_type().const_int(16, false), "str_err_instance")?;
    builder.build_store(instance, msg_ptr).map_err(builder_err)?;
    builder.build_store(error_slots.value, instance).map_err(builder_err)?;
    builder
        .build_store(error_slots.ty, i32ty.const_int(invalid_id as u64, false))
        .map_err(builder_err)?;
    builder.build_store(error_slots.msg, msg_ptr).map_err(builder_err)?;
    builder.build_store(error_slots.name, name_ptr).map_err(builder_err)?;
    builder.build_store(error_slots.flag, i32ty.const_int(1, false)).map_err(builder_err)?;
    builder.build_return(Some(&zero_value(ctx, ret_ty))).map_err(builder_err)?;
    Ok(())
}

/// 定义 15 个标量字符串内建的纯 LLVM IR helper（不编译 C 源文件）。
/// libc 只提供 strlen / memcpy / strstr / strtoll / strtod / snprintf 原语，
/// 其余字节扫描、转义、错误槽写入均在 IR 中生成。
#[allow(clippy::too_many_arguments)]
fn define_str_builtins<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    ix: &IxModule,
    error_slots: &ErrorSlots<'ctx>,
    string_ptrs: &HashMap<usize, PointerValue<'ctx>>,
) -> Result<(), CodegenError> {
    let i8ty = ctx.i8_type();
    let i8ptr = ctx.ptr_type(AddressSpace::default());
    let i32ty = ctx.i32_type();
    let i64ty = ctx.i64_type();
    let f64ty = ctx.f64_type();

    let invalid_id = ix
        .structs
        .iter()
        .position(|s| s.name == "InvalidArgument")
        .ok_or_else(|| CodegenError { message: "缺少内置异常类 InvalidArgument".to_owned() })?;
    let name_id = ix
        .exception_name_string_ids
        .get(invalid_id)
        .copied()
        .ok_or_else(|| CodegenError { message: "InvalidArgument 缺少类型名字符串".to_owned() })?;
    let name_ptr = *string_ptrs
        .get(&name_id)
        .ok_or_else(|| CodegenError { message: "InvalidArgument 类型名指针缺失".to_owned() })?;

    let get_fn = |name: &str| -> Result<FunctionValue<'ctx>, CodegenError> {
        module
            .get_function(name)
            .ok_or_else(|| CodegenError { message: format!("{} 未声明", name) })
    };
    let strlen = get_fn("strlen")?;
    let memcpy = get_fn("memcpy")?;
    let strstr = get_fn("strstr")?;
    let strtoll = get_fn("strtoll")?;
    let strtod = get_fn("strtod")?;
    let snprintf = get_fn("snprintf")?;

    let str_len = |ptr: PointerValue<'ctx>| -> Result<IntValue<'ctx>, CodegenError> {
        let call = builder
            .build_call(strlen, &[ptr.into()], "str_len")
            .map_err(builder_err)?;
        match str_call_value(call, "strlen")? {
            BasicValueEnum::IntValue(v) => Ok(v),
            _ => Err(CodegenError { message: "strlen 返回值类型错误".to_owned() }),
        }
    };

    // 分配 len+1 字节并复制源字节，末尾写 NUL。
    let copy_new = |src: PointerValue<'ctx>, len: IntValue<'ctx>, name: &str| -> Result<PointerValue<'ctx>, CodegenError> {
        let size = builder.build_int_add(len, i64ty.const_int(1, false), "copy_size").map_err(builder_err)?;
        let dst = call_malloc(ctx, builder, module, size, name)?;
        builder
            .build_call(memcpy, &[dst.into(), src.into(), len.into()], "copy_bytes")
            .map_err(builder_err)?;
        // SAFETY: GEP 仅计算 dst[len] 的 NUL 地址，缓冲区已分配 len+1 字节。
        let nul = unsafe { builder.build_gep(i8ty, dst, &[len], "copy_nul") }.map_err(builder_err)?;
        builder.build_store(nul, i8ty.const_zero()).map_err(builder_err)?;
        Ok(dst)
    };

    let is_ws = |c: IntValue<'ctx>| -> Result<IntValue<'ctx>, CodegenError> {
        let mut acc = builder.build_int_compare(IntPredicate::EQ, c, i8ty.const_int(b' ' as u64, false), "ws").map_err(builder_err)?;
        for b in [b'\t', b'\r', b'\n', 0x0b, 0x0c] {
            let eq = builder.build_int_compare(IntPredicate::EQ, c, i8ty.const_int(b as u64, false), "ws").map_err(builder_err)?;
            acc = builder.build_or(acc, eq, "ws_or").map_err(builder_err)?;
        }
        Ok(acc)
    };

    let byte_at = |ptr: PointerValue<'ctx>, idx: IntValue<'ctx>, name: &str| -> Result<IntValue<'ctx>, CodegenError> {
        // SAFETY: GEP 只计算指针偏移；调用点保证 idx 在已分配范围内。
        let slot = unsafe { builder.build_gep(i8ty, ptr, &[idx], name) }.map_err(builder_err)?;
        Ok(builder.build_load(i8ty, slot, name).map_err(builder_err)?.into_int_value())
    };

    // 字节映射表：转义首字节/次字节、反转义目标字节。常量数组，避免逐字节分支。
    let make_table = |name: &str, values: [u8; 256]| -> Result<(BasicTypeEnum<'ctx>, PointerValue<'ctx>), CodegenError> {
        let arr_ty = i8ty.array_type(256);
        let consts: Vec<IntValue<'ctx>> = values.iter().map(|b| i8ty.const_int(*b as u64, false)).collect();
        let global = module.add_global(arr_ty, None, name);
        let arr_val: BasicValueEnum<'ctx> = i8ty.const_array(&consts).into();
        global.set_initializer(&arr_val);
        Ok((arr_ty.into(), global.as_pointer_value()))
    };
    let mut esc1 = [0u8; 256];
    let mut esc2 = [0u8; 256];
    let mut unesc = [0u8; 256];
    for (i, slot) in esc1.iter_mut().enumerate() {
        *slot = i as u8;
    }
    for (from, to) in [(b'\n', b'n'), (b'\t', b't'), (b'\r', b'r'), (b'"', b'"'), (b'\\', b'\\')] {
        esc1[from as usize] = b'\\';
        esc2[from as usize] = to;
        unesc[to as usize] = from;
    }
    let (esc1_ty, esc1_ptr) = make_table("ix_escape_first", esc1)?;
    let (esc2_ty, esc2_ptr) = make_table("ix_escape_second", esc2)?;
    let (unesc_ty, unesc_ptr) = make_table("ix_unescape_map", unesc)?;
    let table_byte = |arr_ty: BasicTypeEnum<'ctx>, ptr: PointerValue<'ctx>, idx: IntValue<'ctx>, name: &str| -> Result<IntValue<'ctx>, CodegenError> {
        let arr = arr_ty.into_array_type();
        // SAFETY: idx 来自 0..256 的表查找，数组已初始化为 256 项。
        let slot = unsafe {
            builder.build_gep(arr, ptr, &[i32ty.const_zero(), idx], name)
        }.map_err(builder_err)?;
        Ok(builder.build_load(i8ty, slot, name).map_err(builder_err)?.into_int_value())
    };
    let emit_and_loop = |value: IntValue<'ctx>, dst: PointerValue<'ctx>, op: PointerValue<'ctx>, loop_bb: BasicBlock<'ctx>| -> Result<(), CodegenError> {
        let o = builder.build_load(i64ty, op, "o").map_err(builder_err)?.into_int_value();
        // SAFETY: o 严格小于已分配输出缓冲区长度。
        let slot = unsafe { builder.build_gep(i8ty, dst, &[o], "out") }.map_err(builder_err)?;
        builder.build_store(slot, value).map_err(builder_err)?;
        let o1 = builder.build_int_add(o, i64ty.const_int(1, false), "o1").map_err(builder_err)?;
        builder.build_store(op, o1).map_err(builder_err)?;
        builder.build_unconditional_branch(loop_bb).map_err(builder_err)?;
        Ok(())
    };
    // native Vec 描述符 {ptr:i64, len:i32, cap:i32}，与 VecNew 布局一致。
    let make_vec_desc = |data: PointerValue<'ctx>, count: IntValue<'ctx>, name: &str| -> Result<PointerValue<'ctx>, CodegenError> {
        let desc = call_malloc(ctx, builder, module, i64ty.const_int(16, false), name)?;
        let data_slot = build_offset_ptr(ctx, builder, desc, 0, "vec_data_slot")?;
        builder.build_store(data_slot, data).map_err(builder_err)?;
        let len_slot = build_offset_ptr(ctx, builder, desc, 8, "vec_len_slot")?;
        builder.build_store(len_slot, count).map_err(builder_err)?;
        let cap_slot = build_offset_ptr(ctx, builder, desc, 12, "vec_cap_slot")?;
        builder.build_store(cap_slot, count).map_err(builder_err)?;
        Ok(desc)
    };
    // native string 是 NUL 结尾的 i8*（没有 wasm 的长度字段槽）；分配 len+1，复制并写 NUL。
    let make_native_string = |src: PointerValue<'ctx>, len: IntValue<'ctx>, name: &str| -> Result<PointerValue<'ctx>, CodegenError> {
        let size = builder.build_int_add(len, i64ty.const_int(1, false), "str_size").map_err(builder_err)?;
        let buf = call_malloc(ctx, builder, module, size, name)?;
        builder
            .build_call(memcpy, &[buf.into(), src.into(), len.into()], "copy_bytes")
            .map_err(builder_err)?;
        // SAFETY: 已分配 len+1 字节，buf[len] 是合法 NUL 位置。
        let nul = unsafe { builder.build_gep(i8ty, buf, &[len], "str_nul") }.map_err(builder_err)?;
        builder.build_store(nul, i8ty.const_zero()).map_err(builder_err)?;
        Ok(buf)
    };

    // 1) strlen
    {
        let f = module.add_function("ix_str_len", i32ty.fn_type(&[i8ptr.into()], false), Some(Linkage::Internal));
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let s = f.get_nth_param(0).unwrap().into_pointer_value();
        let len = str_len(s)?;
        let ret = builder.build_int_truncate(len, i32ty, "len32").map_err(builder_err)?;
        let ret_val: BasicValueEnum<'ctx> = ret.into();
        builder.build_return(Some(&ret_val)).map_err(builder_err)?;
    }

    // 2) str_at：无符号比较同时覆盖负数与越界。
    {
        let f = module.add_function("ix_str_at", i32ty.fn_type(&[i8ptr.into(), i32ty.into()], false), Some(Linkage::Internal));
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let (s, i) = (f.get_nth_param(0).unwrap().into_pointer_value(), f.get_nth_param(1).unwrap().into_int_value());
        let len = builder.build_int_truncate(str_len(s)?, i32ty, "len32").map_err(builder_err)?;
        let ok_bb = ctx.append_basic_block(f, "in_range");
        let fail_bb = ctx.append_basic_block(f, "oob");
        let in_range = builder.build_int_compare(IntPredicate::ULT, i, len, "in_range").map_err(builder_err)?;
        builder.build_conditional_branch(in_range, ok_bb, fail_bb).map_err(builder_err)?;
        builder.position_at_end(ok_bb);
        let c = byte_at(s, i, "byte")?;
        let ret = builder.build_int_z_extend(c, i32ty, "u8_value").map_err(builder_err)?;
        builder.build_return(Some(&ret)).map_err(builder_err)?;
        builder.position_at_end(fail_bb);
        build_str_builtin_fail(ctx, builder, module, error_slots, invalid_id, name_ptr, &IrType::U8, "str_at 下标越界")?;
    }

    // 3) str_slice
    {
        let f = module.add_function(
            "ix_str_slice",
            i8ptr.fn_type(&[i8ptr.into(), i32ty.into(), i32ty.into()], false),
            Some(Linkage::Internal),
        );
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let s = f.get_nth_param(0).unwrap().into_pointer_value();
        let a = f.get_nth_param(1).unwrap().into_int_value();
        let b = f.get_nth_param(2).unwrap().into_int_value();
        let len = builder.build_int_truncate(str_len(s)?, i32ty, "len32").map_err(builder_err)?;
        let a_neg = builder.build_int_compare(IntPredicate::SLT, a, i32ty.const_zero(), "a_neg").map_err(builder_err)?;
        let b_lt_a = builder.build_int_compare(IntPredicate::SLT, b, a, "b_lt_a").map_err(builder_err)?;
        let b_gt_len = builder.build_int_compare(IntPredicate::SGT, b, len, "b_gt_len").map_err(builder_err)?;
        let bad = builder.build_or(builder.build_or(a_neg, b_lt_a, "bad_lo").map_err(builder_err)?, b_gt_len, "bad").map_err(builder_err)?;
        let ok_bb = ctx.append_basic_block(f, "valid");
        let fail_bb = ctx.append_basic_block(f, "oob");
        builder.build_conditional_branch(bad, fail_bb, ok_bb).map_err(builder_err)?;
        builder.position_at_end(ok_bb);
        let a64 = builder.build_int_s_extend(a, i64ty, "a64").map_err(builder_err)?;
        let b64 = builder.build_int_s_extend(b, i64ty, "b64").map_err(builder_err)?;
        let n = builder.build_int_sub(b64, a64, "slice_len").map_err(builder_err)?;
        // SAFETY: a/b 已校验在 [0, len] 内，GEP 仅计算切片起点。
        let src = unsafe { builder.build_gep(i8ty, s, &[a64], "slice_src") }.map_err(builder_err)?;
        let dst = copy_new(src, n, "slice_buf")?;
        builder.build_return(Some(&dst)).map_err(builder_err)?;
        builder.position_at_end(fail_bb);
        build_str_builtin_fail(ctx, builder, module, error_slots, invalid_id, name_ptr, &IrType::Str, "str_slice 区间越界")?;
    }

    // 4) str_find：libc strstr + 指针差；未命中 -1。
    {
        let f = module.add_function(
            "ix_str_find",
            i32ty.fn_type(&[i8ptr.into(), i8ptr.into()], false),
            Some(Linkage::Internal),
        );
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let s = f.get_nth_param(0).unwrap().into_pointer_value();
        let sub = f.get_nth_param(1).unwrap().into_pointer_value();
        let call = builder.build_call(strstr, &[s.into(), sub.into()], "found").map_err(builder_err)?;
        let found = str_call_value(call, "strstr")?.into_pointer_value();
        let null = i8ptr.const_null();
        let is_null = builder.build_int_compare(IntPredicate::EQ, found, null, "not_found").map_err(builder_err)?;
        let hit_bb = ctx.append_basic_block(f, "hit");
        let miss_bb = ctx.append_basic_block(f, "miss");
        builder.build_conditional_branch(is_null, miss_bb, hit_bb).map_err(builder_err)?;
        builder.position_at_end(hit_bb);
        let found_int = builder.build_ptr_to_int(found, i64ty, "found_int").map_err(builder_err)?;
        let base_int = builder.build_ptr_to_int(s, i64ty, "base_int").map_err(builder_err)?;
        let pos64 = builder.build_int_sub(found_int, base_int, "pos64").map_err(builder_err)?;
        let pos = builder.build_int_truncate(pos64, i32ty, "pos32").map_err(builder_err)?;
        builder.build_return(Some(&pos)).map_err(builder_err)?;
        builder.position_at_end(miss_bb);
        let miss_val = i32ty.const_int(-1i64 as u64, true);
        builder.build_return(Some(&miss_val)).map_err(builder_err)?;
    }

    // 5) str_trim：两端扫描空白并复制中间区间。
    {
        let f = module.add_function("ix_str_trim", i8ptr.fn_type(&[i8ptr.into()], false), Some(Linkage::Internal));
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let s = f.get_nth_param(0).unwrap().into_pointer_value();
        let len = str_len(s)?;
        let lo_p = builder.build_alloca(i64ty, "lo").map_err(builder_err)?;
        let hi_p = builder.build_alloca(i64ty, "hi").map_err(builder_err)?;
        builder.build_store(lo_p, i64ty.const_zero()).map_err(builder_err)?;
        builder.build_store(hi_p, len).map_err(builder_err)?;
        let scan_lo = ctx.append_basic_block(f, "scan_lo");
        let scan_hi = ctx.append_basic_block(f, "scan_hi");
        let done = ctx.append_basic_block(f, "trim_done");
        builder.build_unconditional_branch(scan_lo).map_err(builder_err)?;
        builder.position_at_end(scan_lo);
        let lo = builder.build_load(i64ty, lo_p, "lo").map_err(builder_err)?.into_int_value();
        let hi = builder.build_load(i64ty, hi_p, "hi").map_err(builder_err)?.into_int_value();
        let empty = builder.build_int_compare(IntPredicate::SGE, lo, hi, "empty").map_err(builder_err)?;
        let lo_body = ctx.append_basic_block(f, "lo_body");
        builder.build_conditional_branch(empty, done, lo_body).map_err(builder_err)?;
        builder.position_at_end(lo_body);
        let c = byte_at(s, lo, "lo_byte")?;
        let ws = is_ws(c)?;
        let keep = ctx.append_basic_block(f, "lo_keep");
        let skip = ctx.append_basic_block(f, "lo_skip");
        builder.build_conditional_branch(ws, skip, keep).map_err(builder_err)?;
        builder.position_at_end(skip);
        let lo1 = builder.build_int_add(lo, i64ty.const_int(1, false), "lo1").map_err(builder_err)?;
        builder.build_store(lo_p, lo1).map_err(builder_err)?;
        builder.build_unconditional_branch(scan_lo).map_err(builder_err)?;
        builder.position_at_end(keep);
        builder.build_unconditional_branch(scan_hi).map_err(builder_err)?;

        builder.position_at_end(scan_hi);
        let lo2 = builder.build_load(i64ty, lo_p, "lo2").map_err(builder_err)?.into_int_value();
        let hi2 = builder.build_load(i64ty, hi_p, "hi2").map_err(builder_err)?.into_int_value();
        let done_hi = builder.build_int_compare(IntPredicate::SGE, lo2, hi2, "hi_empty").map_err(builder_err)?;
        let hi_body = ctx.append_basic_block(f, "hi_body");
        builder.build_conditional_branch(done_hi, done, hi_body).map_err(builder_err)?;
        builder.position_at_end(hi_body);
        let hi_index = builder.build_int_sub(hi2, i64ty.const_int(1, false), "hi_idx").map_err(builder_err)?;
        let c2 = byte_at(s, hi_index, "hi_byte")?;
        let ws2 = is_ws(c2)?;
        let hi_keep = ctx.append_basic_block(f, "hi_keep");
        let hi_skip = ctx.append_basic_block(f, "hi_skip");
        builder.build_conditional_branch(ws2, hi_skip, hi_keep).map_err(builder_err)?;
        builder.position_at_end(hi_skip);
        builder.build_store(hi_p, hi_index).map_err(builder_err)?;
        builder.build_unconditional_branch(scan_hi).map_err(builder_err)?;
        builder.position_at_end(hi_keep);
        builder.build_unconditional_branch(done).map_err(builder_err)?;

        builder.position_at_end(done);
        let lo3 = builder.build_load(i64ty, lo_p, "lo3").map_err(builder_err)?.into_int_value();
        let hi3 = builder.build_load(i64ty, hi_p, "hi3").map_err(builder_err)?.into_int_value();
        let n = builder.build_int_sub(hi3, lo3, "trim_len").map_err(builder_err)?;
        // SAFETY: 0 <= lo3 <= hi3 <= len，GEP 仅计算起点。
        let src = unsafe { builder.build_gep(i8ty, s, &[lo3], "trim_src") }.map_err(builder_err)?;
        let dst = copy_new(src, n, "trim_buf")?;
        builder.build_return(Some(&dst)).map_err(builder_err)?;
    }

    // 6/7) parse_i32 / parse_i64：strtoll + 首尾约束（拒空白与 '+' 前缀）。
    let define_parse_int = |name: &str, ret_ir: IrType, is_i32: bool| -> Result<(), CodegenError> {
        let ret_ty: BasicTypeEnum<'ctx> = if is_i32 { i32ty.into() } else { i64ty.into() };
        let f = module.add_function(name, ret_ty.fn_type(&[i8ptr.into()], false), Some(Linkage::Internal));
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let s = f.get_nth_param(0).unwrap().into_pointer_value();
        let first = byte_at(s, i64ty.const_zero(), "first")?;
        let is_nul = builder.build_int_compare(IntPredicate::EQ, first, i8ty.const_zero(), "empty").map_err(builder_err)?;
        let is_plus = builder.build_int_compare(IntPredicate::EQ, first, i8ty.const_int(b'+' as u64, false), "plus").map_err(builder_err)?;
        let ws = is_ws(first)?;
        let bad_prefix = builder.build_or(builder.build_or(is_nul, is_plus, "bad_pfx").map_err(builder_err)?, ws, "bad_pfx2").map_err(builder_err)?;
        let ok_bb = ctx.append_basic_block(f, "prefix_ok");
        let fail_bb = ctx.append_basic_block(f, "bad_arg");
        builder.build_conditional_branch(bad_prefix, fail_bb, ok_bb).map_err(builder_err)?;
        builder.position_at_end(ok_bb);
        let end_p = builder.build_alloca(i8ptr, "end_p").map_err(builder_err)?;
        let call = builder
            .build_call(strtoll, &[s.into(), end_p.into(), i32ty.const_int(10, false).into()], "parsed")
            .map_err(builder_err)?;
        let parsed = match str_call_value(call, "strtoll")? {
            BasicValueEnum::IntValue(v) => v,
            _ => return Err(CodegenError { message: "strtoll 返回值类型错误".to_owned() }),
        };
        let end = builder.build_load(i8ptr, end_p, "end").map_err(builder_err)?.into_pointer_value();
        let end_char = byte_at(end, i64ty.const_zero(), "end_char")?;
        let trailing = builder.build_int_compare(IntPredicate::NE, end_char, i8ty.const_zero(), "trailing").map_err(builder_err)?;
        let end_int = builder.build_ptr_to_int(end, i64ty, "end_int").map_err(builder_err)?;
        let s_int = builder.build_ptr_to_int(s, i64ty, "s_int").map_err(builder_err)?;
        let no_digits = builder.build_int_compare(IntPredicate::EQ, end_int, s_int, "no_digits").map_err(builder_err)?;
        let mut bad = builder.build_or(trailing, no_digits, "bad_tail").map_err(builder_err)?;
        if is_i32 {
            let too_small = builder.build_int_compare(IntPredicate::SLT, parsed, i64ty.const_int(i32::MIN as u64, true), "too_small").map_err(builder_err)?;
            let too_big = builder.build_int_compare(IntPredicate::SGT, parsed, i64ty.const_int(i32::MAX as u64, false), "too_big").map_err(builder_err)?;
            bad = builder.build_or(bad, builder.build_or(too_small, too_big, "range").map_err(builder_err)?, "bad_range").map_err(builder_err)?;
        }
        let good_bb = ctx.append_basic_block(f, "parsed_ok");
        builder.build_conditional_branch(bad, fail_bb, good_bb).map_err(builder_err)?;
        builder.position_at_end(good_bb);
        let ret: BasicValueEnum<'ctx> = if is_i32 {
            builder.build_int_truncate(parsed, i32ty, "i32").map_err(builder_err)?.into()
        } else {
            parsed.into()
        };
        builder.build_return(Some(&ret)).map_err(builder_err)?;
        builder.position_at_end(fail_bb);
        build_str_builtin_fail(ctx, builder, module, error_slots, invalid_id, name_ptr, &ret_ir, name)?;
        Ok(())
    };
    define_parse_int("ix_parse_i32", IrType::I32, true)?;
    define_parse_int("ix_parse_i64", IrType::I64, false)?;

    // 8) parse_f64
    {
        let f = module.add_function("ix_parse_f64", f64ty.fn_type(&[i8ptr.into()], false), Some(Linkage::Internal));
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let s = f.get_nth_param(0).unwrap().into_pointer_value();
        let first = byte_at(s, i64ty.const_zero(), "first")?;
        let is_nul = builder.build_int_compare(IntPredicate::EQ, first, i8ty.const_zero(), "empty").map_err(builder_err)?;
        let is_plus = builder.build_int_compare(IntPredicate::EQ, first, i8ty.const_int(b'+' as u64, false), "plus").map_err(builder_err)?;
        let ws = is_ws(first)?;
        let bad_prefix = builder.build_or(builder.build_or(is_nul, is_plus, "bad_pfx").map_err(builder_err)?, ws, "bad_pfx2").map_err(builder_err)?;
        let ok_bb = ctx.append_basic_block(f, "prefix_ok");
        let fail_bb = ctx.append_basic_block(f, "bad_arg");
        builder.build_conditional_branch(bad_prefix, fail_bb, ok_bb).map_err(builder_err)?;
        builder.position_at_end(ok_bb);
        let end_p = builder.build_alloca(i8ptr, "end_p").map_err(builder_err)?;
        let call = builder.build_call(strtod, &[s.into(), end_p.into()], "parsed").map_err(builder_err)?;
        let parsed = match str_call_value(call, "strtod")? {
            BasicValueEnum::FloatValue(v) => v,
            _ => return Err(CodegenError { message: "strtod 返回值类型错误".to_owned() }),
        };
        let end = builder.build_load(i8ptr, end_p, "end").map_err(builder_err)?.into_pointer_value();
        let end_char = byte_at(end, i64ty.const_zero(), "end_char")?;
        let trailing = builder.build_int_compare(IntPredicate::NE, end_char, i8ty.const_zero(), "trailing").map_err(builder_err)?;
        let end_int = builder.build_ptr_to_int(end, i64ty, "end_int").map_err(builder_err)?;
        let s_int = builder.build_ptr_to_int(s, i64ty, "s_int").map_err(builder_err)?;
        let no_digits = builder.build_int_compare(IntPredicate::EQ, end_int, s_int, "no_digits").map_err(builder_err)?;
        let bad = builder.build_or(trailing, no_digits, "bad").map_err(builder_err)?;
        let good_bb = ctx.append_basic_block(f, "parsed_ok");
        builder.build_conditional_branch(bad, fail_bb, good_bb).map_err(builder_err)?;
        builder.position_at_end(good_bb);
        builder.build_return(Some(&parsed)).map_err(builder_err)?;
        builder.position_at_end(fail_bb);
        build_str_builtin_fail(ctx, builder, module, error_slots, invalid_id, name_ptr, &IrType::F64, "parse_f64 无法解析")?;
    }

    // 9) to_string 五重载：snprintf 到 128 字节堆缓冲；bool 直接用全局串。
    let define_to_string = |name: &str, fmt: Option<&str>, arg_ty: BasicTypeEnum<'ctx>, ir_ty: IrType| -> Result<(), CodegenError> {
        let f = module.add_function(name, i8ptr.fn_type(&[arg_ty.into()], false), Some(Linkage::Internal));
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let v = f.get_nth_param(0).unwrap();
        if let Some(fmt) = fmt {
            let fmt_ptr = builder.build_global_string_ptr(fmt, "to_string_fmt").map_err(builder_err)?.as_pointer_value();
            let buf = call_malloc(ctx, builder, module, i64ty.const_int(128, false), "to_string_buf")?;
            let _ = builder
                .build_call(
                    snprintf,
                    &[buf.into(), i64ty.const_int(128, false).into(), fmt_ptr.into(), v.into()],
                    "formatted",
                )
                .map_err(builder_err)?;
            builder.build_return(Some(&buf)).map_err(builder_err)?;
        } else {
            let true_ptr = builder.build_global_string_ptr("true", "bool_true").map_err(builder_err)?.as_pointer_value();
            let false_ptr = builder.build_global_string_ptr("false", "bool_false").map_err(builder_err)?.as_pointer_value();
            let cond = v.into_int_value();
            let selected = builder.build_select(cond, true_ptr, false_ptr, "bool_str").map_err(builder_err)?;
            builder.build_return(Some(&selected)).map_err(builder_err)?;
        }
        let _ = ir_ty;
        Ok(())
    };
    define_to_string("ix_to_string_i32", Some("%d"), i32ty.into(), IrType::Str)?;
    define_to_string("ix_to_string_i64", Some("%lld"), i64ty.into(), IrType::Str)?;
    define_to_string("ix_to_string_u8", Some("%u"), i32ty.into(), IrType::Str)?;
    define_to_string("ix_to_string_f64", Some("%.6f"), f64ty.into(), IrType::Str)?;
    define_to_string("ix_to_string_bool", None, ctx.bool_type().into(), IrType::Str)?;

    // 10) str_escape：查表展开，结果长度 ≤ 2n+1。
    {
        let f = module.add_function("ix_str_escape", i8ptr.fn_type(&[i8ptr.into()], false), Some(Linkage::Internal));
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let s = f.get_nth_param(0).unwrap().into_pointer_value();
        let len = str_len(s)?;
        let size = builder
            .build_int_add(builder.build_int_mul(len, i64ty.const_int(2, false), "twice").map_err(builder_err)?, i64ty.const_int(1, false), "esc_size")
            .map_err(builder_err)?;
        let dst = call_malloc(ctx, builder, module, size, "esc_buf")?;
        let ip = builder.build_alloca(i64ty, "esc_i").map_err(builder_err)?;
        let op = builder.build_alloca(i64ty, "esc_o").map_err(builder_err)?;
        builder.build_store(ip, i64ty.const_zero()).map_err(builder_err)?;
        builder.build_store(op, i64ty.const_zero()).map_err(builder_err)?;
        let loop_bb = ctx.append_basic_block(f, "esc_loop");
        let body_bb = ctx.append_basic_block(f, "esc_body");
        let done_bb = ctx.append_basic_block(f, "esc_done");
        builder.build_unconditional_branch(loop_bb).map_err(builder_err)?;
        builder.position_at_end(loop_bb);
        let i = builder.build_load(i64ty, ip, "i").map_err(builder_err)?.into_int_value();
        let c = byte_at(s, i, "c")?;
        let is_end = builder.build_int_compare(IntPredicate::EQ, c, i8ty.const_zero(), "end").map_err(builder_err)?;
        builder.build_conditional_branch(is_end, done_bb, body_bb).map_err(builder_err)?;
        builder.position_at_end(body_bb);
        let c32 = builder.build_int_z_extend(c, i32ty, "c32").map_err(builder_err)?;
        let first = table_byte(esc1_ty, esc1_ptr, c32, "esc_first")?;
        let second = table_byte(esc2_ty, esc2_ptr, c32, "esc_second")?;
        let o = builder.build_load(i64ty, op, "o").map_err(builder_err)?.into_int_value();
        // SAFETY: o < 2*len，dst 已分配 2*len+1 字节。
        let out_p = unsafe { builder.build_gep(i8ty, dst, &[o], "out") }.map_err(builder_err)?;
        builder.build_store(out_p, first).map_err(builder_err)?;
        let needs_two = builder.build_int_compare(IntPredicate::EQ, first, i8ty.const_int(b'\\' as u64, false), "two").map_err(builder_err)?;
        let store_second = ctx.append_basic_block(f, "store_second");
        let inc_bb = ctx.append_basic_block(f, "esc_inc");
        builder.build_conditional_branch(needs_two, store_second, inc_bb).map_err(builder_err)?;
        builder.position_at_end(store_second);
        let o1 = builder.build_int_add(o, i64ty.const_int(1, false), "o1").map_err(builder_err)?;
        let out_p1 = unsafe { builder.build_gep(i8ty, dst, &[o1], "out1") }.map_err(builder_err)?;
        builder.build_store(out_p1, second).map_err(builder_err)?;
        builder.build_unconditional_branch(inc_bb).map_err(builder_err)?;
        builder.position_at_end(inc_bb);
        let i1 = builder.build_int_add(i, i64ty.const_int(1, false), "i1").map_err(builder_err)?;
        let step = builder.build_select(needs_two, i64ty.const_int(2, false), i64ty.const_int(1, false), "step").map_err(builder_err)?.into_int_value();
        let o2 = builder.build_int_add(o, step, "o2").map_err(builder_err)?;
        builder.build_store(ip, i1).map_err(builder_err)?;
        builder.build_store(op, o2).map_err(builder_err)?;
        builder.build_unconditional_branch(loop_bb).map_err(builder_err)?;
        builder.position_at_end(done_bb);
        let o_end = builder.build_load(i64ty, op, "o_end").map_err(builder_err)?.into_int_value();
        let nul = unsafe { builder.build_gep(i8ty, dst, &[o_end], "esc_nul") }.map_err(builder_err)?;
        builder.build_store(nul, i8ty.const_zero()).map_err(builder_err)?;
        builder.build_return(Some(&dst)).map_err(builder_err)?;
    }

    // 11) str_unescape：反斜杠查表映射，非法/截断抛 InvalidArgument。
    {
        let f = module.add_function("ix_str_unescape", i8ptr.fn_type(&[i8ptr.into()], false), Some(Linkage::Internal));
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let s = f.get_nth_param(0).unwrap().into_pointer_value();
        let len = str_len(s)?;
        let dst = call_malloc(ctx, builder, module, builder.build_int_add(len, i64ty.const_int(1, false), "unesc_size").map_err(builder_err)?, "unesc_buf")?;
        let ip = builder.build_alloca(i64ty, "unesc_i").map_err(builder_err)?;
        let op = builder.build_alloca(i64ty, "unesc_o").map_err(builder_err)?;
        builder.build_store(ip, i64ty.const_zero()).map_err(builder_err)?;
        builder.build_store(op, i64ty.const_zero()).map_err(builder_err)?;
        let loop_bb = ctx.append_basic_block(f, "unesc_loop");
        let body_bb = ctx.append_basic_block(f, "unesc_body");
        let esc_bb = ctx.append_basic_block(f, "unesc_escape");
        let plain_bb = ctx.append_basic_block(f, "unesc_plain");
        let done_bb = ctx.append_basic_block(f, "unesc_done");
        let fail_bb = ctx.append_basic_block(f, "unesc_fail");
        builder.build_unconditional_branch(loop_bb).map_err(builder_err)?;
        builder.position_at_end(loop_bb);
        let i = builder.build_load(i64ty, ip, "i").map_err(builder_err)?.into_int_value();
        let c = byte_at(s, i, "c")?;
        let is_end = builder.build_int_compare(IntPredicate::EQ, c, i8ty.const_zero(), "end").map_err(builder_err)?;
        builder.build_conditional_branch(is_end, done_bb, body_bb).map_err(builder_err)?;
        builder.position_at_end(body_bb);
        let is_slash = builder.build_int_compare(IntPredicate::EQ, c, i8ty.const_int(b'\\' as u64, false), "slash").map_err(builder_err)?;
        builder.build_conditional_branch(is_slash, esc_bb, plain_bb).map_err(builder_err)?;
        builder.position_at_end(plain_bb);
        builder.build_store(ip, builder.build_int_add(i, i64ty.const_int(1, false), "i1").map_err(builder_err)?).map_err(builder_err)?;
        emit_and_loop(c, dst, op, loop_bb)?;

        builder.position_at_end(esc_bb);
        let i1 = builder.build_int_add(i, i64ty.const_int(1, false), "i1").map_err(builder_err)?;
        let c2 = byte_at(s, i1, "c2")?;
        let truncated = builder.build_int_compare(IntPredicate::EQ, c2, i8ty.const_zero(), "truncated").map_err(builder_err)?;
        let map_bb = ctx.append_basic_block(f, "unesc_map");
        builder.build_conditional_branch(truncated, fail_bb, map_bb).map_err(builder_err)?;
        builder.position_at_end(map_bb);
        let c2_32 = builder.build_int_z_extend(c2, i32ty, "c2_32").map_err(builder_err)?;
        let mapped = table_byte(unesc_ty, unesc_ptr, c2_32, "mapped")?;
        let invalid = builder.build_int_compare(IntPredicate::EQ, mapped, i8ty.const_zero(), "invalid").map_err(builder_err)?;
        let emit_esc = ctx.append_basic_block(f, "unesc_emit");
        builder.build_conditional_branch(invalid, fail_bb, emit_esc).map_err(builder_err)?;
        builder.position_at_end(emit_esc);
        builder.build_store(ip, builder.build_int_add(i, i64ty.const_int(2, false), "i2").map_err(builder_err)?).map_err(builder_err)?;
        emit_and_loop(mapped, dst, op, loop_bb)?;

        builder.position_at_end(done_bb);
        let o_end = builder.build_load(i64ty, op, "o_end").map_err(builder_err)?.into_int_value();
        let nul = unsafe { builder.build_gep(i8ty, dst, &[o_end], "unesc_nul") }.map_err(builder_err)?;
        builder.build_store(nul, i8ty.const_zero()).map_err(builder_err)?;
        builder.build_return(Some(&dst)).map_err(builder_err)?;
        builder.position_at_end(fail_bb);
        build_str_builtin_fail(ctx, builder, module, error_slots, invalid_id, name_ptr, &IrType::Str, "str_unescape 非法转义序列")?;
    }

    // 12) str_bytes：Vec<u8> 每元素 4 字节槽（U8 零扩展），与 native_vec ABI 一致。
    {
        let f = module.add_function("ix_str_bytes", i8ptr.fn_type(&[i8ptr.into()], false), Some(Linkage::Internal));
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let s = f.get_nth_param(0).unwrap().into_pointer_value();
        let len = str_len(s)?;
        let data_bytes = builder.build_int_mul(len, i64ty.const_int(4, false), "bytes_size").map_err(builder_err)?;
        let data = call_malloc(ctx, builder, module, data_bytes, "bytes_data")?;
        let ip = builder.build_alloca(i64ty, "bytes_i").map_err(builder_err)?;
        builder.build_store(ip, i64ty.const_zero()).map_err(builder_err)?;
        let loop_bb = ctx.append_basic_block(f, "bytes_loop");
        let body_bb = ctx.append_basic_block(f, "bytes_body");
        let done_bb = ctx.append_basic_block(f, "bytes_done");
        builder.build_unconditional_branch(loop_bb).map_err(builder_err)?;
        builder.position_at_end(loop_bb);
        let i = builder.build_load(i64ty, ip, "i").map_err(builder_err)?.into_int_value();
        let is_end = builder.build_int_compare(IntPredicate::EQ, i, len, "end").map_err(builder_err)?;
        builder.build_conditional_branch(is_end, done_bb, body_bb).map_err(builder_err)?;
        builder.position_at_end(body_bb);
        let c = byte_at(s, i, "byte")?;
        let c32 = builder.build_int_z_extend(c, i32ty, "byte32").map_err(builder_err)?;
        let off = builder.build_int_mul(i, i64ty.const_int(4, false), "slot_off").map_err(builder_err)?;
        let slot = unsafe { builder.build_gep(i8ty, data, &[off], "slot") }.map_err(builder_err)?;
        builder.build_store(slot, c32).map_err(builder_err)?;
        let i1 = builder.build_int_add(i, i64ty.const_int(1, false), "i1").map_err(builder_err)?;
        builder.build_store(ip, i1).map_err(builder_err)?;
        builder.build_unconditional_branch(loop_bb).map_err(builder_err)?;
        builder.position_at_end(done_bb);
        let count = builder.build_int_truncate(len, i32ty, "count").map_err(builder_err)?;
        let desc = make_vec_desc(data, count, "bytes_desc")?;
        builder.build_return(Some(&desc)).map_err(builder_err)?;
    }

    // 13) str_from_bytes：读 native Vec 描述符，按 4 字节槽取低 8 位写 string 槽。
    {
        let f = module.add_function("ix_str_from_bytes", i8ptr.fn_type(&[i8ptr.into()], false), Some(Linkage::Internal));
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let desc = f.get_nth_param(0).unwrap().into_pointer_value();
        let data_slot = build_offset_ptr(ctx, builder, desc, 0, "vec_data")?;
        let data = builder.build_load(i8ptr, data_slot, "vec_data_val").map_err(builder_err)?.into_pointer_value();
        let len_slot = build_offset_ptr(ctx, builder, desc, 8, "vec_len")?;
        let len = builder.build_load(i32ty, len_slot, "vec_len_val").map_err(builder_err)?.into_int_value();
        let len64 = builder.build_int_z_extend(len, i64ty, "len64").map_err(builder_err)?;
        let too_long = builder
            .build_int_compare(IntPredicate::UGT, len64, i64ty.const_int(MAX_STR_SLOT as u64, false), "too_long")
            .map_err(builder_err)?;
        let ok_bb = ctx.append_basic_block(f, "from_bytes_ok");
        let fail_bb = ctx.append_basic_block(f, "from_bytes_fail");
        builder.build_conditional_branch(too_long, fail_bb, ok_bb).map_err(builder_err)?;
        builder.position_at_end(ok_bb);
        let size = builder.build_int_add(len64, i64ty.const_int(1, false), "str_size").map_err(builder_err)?;
        let slot = call_malloc(ctx, builder, module, size, "from_bytes_slot")?;
        let ip = builder.build_alloca(i64ty, "fb_i").map_err(builder_err)?;
        builder.build_store(ip, i64ty.const_zero()).map_err(builder_err)?;
        let loop_bb = ctx.append_basic_block(f, "fb_loop");
        let body_bb = ctx.append_basic_block(f, "fb_body");
        let done_bb = ctx.append_basic_block(f, "fb_done");
        builder.build_unconditional_branch(loop_bb).map_err(builder_err)?;
        builder.position_at_end(loop_bb);
        let i = builder.build_load(i64ty, ip, "i").map_err(builder_err)?.into_int_value();
        let is_end = builder.build_int_compare(IntPredicate::EQ, i, len64, "end").map_err(builder_err)?;
        builder.build_conditional_branch(is_end, done_bb, body_bb).map_err(builder_err)?;
        builder.position_at_end(body_bb);
        let off = builder.build_int_mul(i, i64ty.const_int(4, false), "slot_off").map_err(builder_err)?;
        let src = unsafe { builder.build_gep(i8ty, data, &[off], "src") }.map_err(builder_err)?;
        let word = builder.build_load(i32ty, src, "word").map_err(builder_err)?.into_int_value();
        let b = builder.build_int_truncate(word, i8ty, "byte").map_err(builder_err)?;
        let dst = unsafe { builder.build_gep(i8ty, slot, &[i], "dst") }.map_err(builder_err)?;
        builder.build_store(dst, b).map_err(builder_err)?;
        let i1 = builder.build_int_add(i, i64ty.const_int(1, false), "i1").map_err(builder_err)?;
        builder.build_store(ip, i1).map_err(builder_err)?;
        builder.build_unconditional_branch(loop_bb).map_err(builder_err)?;
        builder.position_at_end(done_bb);
        let nul = unsafe { builder.build_gep(i8ty, slot, &[len64], "str_nul") }.map_err(builder_err)?;
        builder.build_store(nul, i8ty.const_zero()).map_err(builder_err)?;
        builder.build_return(Some(&slot)).map_err(builder_err)?;
        builder.position_at_end(fail_bb);
        build_str_builtin_fail(ctx, builder, module, error_slots, invalid_id, name_ptr, &IrType::Str, "str_from_bytes 长度超过 string 槽上限")?;
    }

    // 14) str_split：按字节分隔符切分；连续分隔符产生空串；空 sep / 超长段抛异常。
    {
        let f = module.add_function(
            "ix_str_split",
            i8ptr.fn_type(&[i8ptr.into(), i8ptr.into()], false),
            Some(Linkage::Internal),
        );
        builder.position_at_end(ctx.append_basic_block(f, "entry"));
        let s = f.get_nth_param(0).unwrap().into_pointer_value();
        let sep = f.get_nth_param(1).unwrap().into_pointer_value();
        let sep_len = str_len(sep)?;
        let empty_sep = builder.build_int_compare(IntPredicate::EQ, sep_len, i64ty.const_zero(), "empty_sep").map_err(builder_err)?;
        let count_bb = ctx.append_basic_block(f, "split_count");
        let fail_bb = ctx.append_basic_block(f, "split_fail");
        builder.build_conditional_branch(empty_sep, fail_bb, count_bb).map_err(builder_err)?;

        builder.position_at_end(count_bb);
        let cur_p = builder.build_alloca(i8ptr, "split_cur").map_err(builder_err)?;
        let count_p = builder.build_alloca(i64ty, "split_count").map_err(builder_err)?;
        builder.build_store(cur_p, s).map_err(builder_err)?;
        builder.build_store(count_p, i64ty.const_int(1, false)).map_err(builder_err)?;
        let count_loop = ctx.append_basic_block(f, "count_loop");
        let count_body = ctx.append_basic_block(f, "count_body");
        let fill_start = ctx.append_basic_block(f, "fill_start");
        let fill_ok = ctx.append_basic_block(f, "fill_ok");
        builder.build_unconditional_branch(count_loop).map_err(builder_err)?;
        builder.position_at_end(count_loop);
        let cur = builder.build_load(i8ptr, cur_p, "cur").map_err(builder_err)?.into_pointer_value();
        let call = builder.build_call(strstr, &[cur.into(), sep.into()], "found").map_err(builder_err)?;
        let found = str_call_value(call, "strstr")?.into_pointer_value();
        let is_null = builder.build_int_compare(IntPredicate::EQ, found, i8ptr.const_null(), "not_found").map_err(builder_err)?;
        builder.build_conditional_branch(is_null, fill_start, count_body).map_err(builder_err)?;
        builder.position_at_end(count_body);
        let next = unsafe { builder.build_gep(i8ty, found, &[sep_len], "next") }.map_err(builder_err)?;
        builder.build_store(cur_p, next).map_err(builder_err)?;
        let cval = builder.build_load(i64ty, count_p, "count").map_err(builder_err)?.into_int_value();
        let c1 = builder.build_int_add(cval, i64ty.const_int(1, false), "count1").map_err(builder_err)?;
        builder.build_store(count_p, c1).map_err(builder_err)?;
        builder.build_unconditional_branch(count_loop).map_err(builder_err)?;

        builder.position_at_end(fill_start);
        let count = builder.build_load(i64ty, count_p, "count").map_err(builder_err)?.into_int_value();
        let too_many = ctx.append_basic_block(f, "split_too_many");
        let count_over = builder.build_int_compare(
            IntPredicate::UGT,
            count,
            i64ty.const_int(MAX_STR_VEC_SEGMENTS as u64, false),
            "count_over",
        ).map_err(builder_err)?;
        builder.build_conditional_branch(count_over, too_many, fill_ok).map_err(builder_err)?;
        builder.position_at_end(fill_ok);
        let data_bytes = builder.build_int_mul(count, i64ty.const_int(8, false), "ptr_bytes").map_err(builder_err)?;
        let data = call_malloc(ctx, builder, module, data_bytes, "split_data")?;
        let start_p = builder.build_alloca(i8ptr, "split_start").map_err(builder_err)?;
        let idx_p = builder.build_alloca(i64ty, "split_idx").map_err(builder_err)?;
        builder.build_store(start_p, s).map_err(builder_err)?;
        builder.build_store(idx_p, i64ty.const_zero()).map_err(builder_err)?;
        let fill_loop = ctx.append_basic_block(f, "fill_loop");
        let emit_part = ctx.append_basic_block(f, "emit_part");
        let tail = ctx.append_basic_block(f, "split_tail");
        let emit_part_ok = ctx.append_basic_block(f, "emit_part_ok");
        let tail_ok = ctx.append_basic_block(f, "tail_ok");
        let too_long = ctx.append_basic_block(f, "split_too_long");
        builder.build_unconditional_branch(fill_loop).map_err(builder_err)?;
        builder.position_at_end(fill_loop);
        let start = builder.build_load(i8ptr, start_p, "start").map_err(builder_err)?.into_pointer_value();
        let call = builder.build_call(strstr, &[start.into(), sep.into()], "found").map_err(builder_err)?;
        let found = str_call_value(call, "strstr")?.into_pointer_value();
        let is_null = builder.build_int_compare(IntPredicate::EQ, found, i8ptr.const_null(), "tail").map_err(builder_err)?;
        builder.build_conditional_branch(is_null, tail, emit_part).map_err(builder_err)?;
        builder.position_at_end(emit_part);
        let found_int = builder.build_ptr_to_int(found, i64ty, "found_int").map_err(builder_err)?;
        let start_int = builder.build_ptr_to_int(start, i64ty, "start_int").map_err(builder_err)?;
        let part_len = builder.build_int_sub(found_int, start_int, "part_len").map_err(builder_err)?;
        let over = builder.build_int_compare(IntPredicate::UGT, part_len, i64ty.const_int(MAX_STR_SLOT as u64, false), "part_over").map_err(builder_err)?;
        builder.build_conditional_branch(over, too_long, emit_part_ok).map_err(builder_err)?;
        builder.position_at_end(emit_part_ok);
        let slot = make_native_string(start, part_len, "part_slot")?;
        let idx = builder.build_load(i64ty, idx_p, "idx").map_err(builder_err)?.into_int_value();
        let off = builder.build_int_mul(idx, i64ty.const_int(8, false), "ptr_off").map_err(builder_err)?;
        let dst = unsafe { builder.build_gep(i8ty, data, &[off], "dst") }.map_err(builder_err)?;
        builder.build_store(dst, slot).map_err(builder_err)?;
        let next = unsafe { builder.build_gep(i8ty, found, &[sep_len], "next") }.map_err(builder_err)?;
        builder.build_store(start_p, next).map_err(builder_err)?;
        let idx1 = builder.build_int_add(idx, i64ty.const_int(1, false), "idx1").map_err(builder_err)?;
        builder.build_store(idx_p, idx1).map_err(builder_err)?;
        builder.build_unconditional_branch(fill_loop).map_err(builder_err)?;

        builder.position_at_end(tail);
        let last = builder.build_load(i8ptr, start_p, "last").map_err(builder_err)?.into_pointer_value();
        let last_len = str_len(last)?;
        let tail_over = builder.build_int_compare(IntPredicate::UGT, last_len, i64ty.const_int(MAX_STR_SLOT as u64, false), "tail_over").map_err(builder_err)?;
        builder.build_conditional_branch(tail_over, too_long, tail_ok).map_err(builder_err)?;
        builder.position_at_end(tail_ok);
        let last_slot = make_native_string(last, last_len, "tail_slot")?;
        let idx = builder.build_load(i64ty, idx_p, "idx").map_err(builder_err)?.into_int_value();
        let off = builder.build_int_mul(idx, i64ty.const_int(8, false), "ptr_off").map_err(builder_err)?;
        let dst = unsafe { builder.build_gep(i8ty, data, &[off], "dst") }.map_err(builder_err)?;
        builder.build_store(dst, last_slot).map_err(builder_err)?;
        let count32 = builder.build_int_truncate(count, i32ty, "count32").map_err(builder_err)?;
        let desc = make_vec_desc(data, count32, "split_desc")?;
        builder.build_return(Some(&desc)).map_err(builder_err)?;
        builder.position_at_end(too_long);
        build_str_builtin_fail(ctx, builder, module, error_slots, invalid_id, name_ptr, &IrType::Vec(Box::new(IrType::Str)), "str_split 单段超过 string 槽上限")?;
        builder.position_at_end(too_many);
        build_str_builtin_fail(ctx, builder, module, error_slots, invalid_id, name_ptr, &IrType::Vec(Box::new(IrType::Str)), "str_split 结果超过固定结果区上限")?;
        builder.position_at_end(fail_bb);
        build_str_builtin_fail(ctx, builder, module, error_slots, invalid_id, name_ptr, &IrType::Vec(Box::new(IrType::Str)), "str_split 分隔符不能为空串")?;
    }

    Ok(())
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

    // f64 三后端统一固定 6 位小数：Rust {:.6} / C printf("%.6f") / wasm 手写格式化。
    let f64_fn = module.add_function(
        "ix_print_f64",
        void_ty.fn_type(&[ctx.f64_type().into()], false),
        Some(Linkage::External),
    );
    let bb = ctx.append_basic_block(f64_fn, "entry");
    builder.position_at_end(bb);
    let v = f64_fn.get_nth_param(0).unwrap();
    emit_call("%.6f", Some(v.into()))?;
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

fn wide_key(idx: usize) -> usize {
    usize::MAX - idx
}

fn ir_basic_type<'ctx>(ctx: &'ctx Context, ty: &IrType) -> BasicTypeEnum<'ctx> {
    match ty {
        IrType::Void | IrType::I32 | IrType::U8 | IrType::U32 => ctx.i32_type().into(),
        IrType::U16 => ctx.i16_type().into(),
        IrType::I64 => ctx.i64_type().into(),
        IrType::F64 => ctx.f64_type().into(),
        IrType::Bool => ctx.bool_type().into(),
        IrType::Str | IrType::Ptr(_, _) => ctx.ptr_type(AddressSpace::default()).into(),
        // struct/Vec 在原生后端是指向 malloc 堆块的指针（64 位）。
        IrType::Struct(_) | IrType::Vec(_) | IrType::Fn(_, _) => ctx.ptr_type(AddressSpace::default()).into(),
    }
}

fn const_operand<'ctx>(ctx: &'ctx Context, op: &Operand) -> BasicValueEnum<'ctx> {
    match op {
        Operand::ConstI32(v) => ctx.i32_type().const_int(*v as u64, true).into(),
        Operand::ConstU8(v) => ctx.i32_type().const_int(u64::from(*v), false).into(),
        Operand::ConstU16(v) => ctx.i16_type().const_int(u64::from(*v), false).into(),
        Operand::ConstU32(v) => ctx.i32_type().const_int(u64::from(*v), false).into(),
        Operand::ConstI64(v) => ctx.i64_type().const_int(*v as u64, true).into(),
        Operand::ConstF64(v) => ctx.f64_type().const_float(*v).into(),
        Operand::ConstBool(v) => ctx.bool_type().const_int(u64::from(*v), false).into(),
        Operand::Str(_) | Operand::WideStr(_) | Operand::NullPtr => ctx.ptr_type(AddressSpace::default()).const_null().into(),
        Operand::Var(_) | Operand::Void => ctx.i32_type().const_zero().into(),
    }
}

fn builder_err(e: inkwell::builder::BuilderError) -> CodegenError {
    CodegenError { message: format!("Builder 错误: {:?}", e) }
}
