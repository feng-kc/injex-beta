//! injex —— Injex 语言编译器命令行入口。
//!
//! `run` 子命令使用树遍历解释器执行 `.ix` 源码；
//! `build` 子命令走 IxIR → LLVM → 目标文件 → 可执行文件流程。

use clap::{Parser, Subcommand, ValueEnum};
use injex_codegen::{
    self as codegen, CodegenError, CodegenTarget, ExportedMacro, LibraryRegistry, LoadOptions,
};
use injex_interp::{Interpreter, RuntimeError};
use injex_ir::{self as ir, LowerError};
use injex_lexer::{LexError, Lexer};
use injex_std::{PermissionClass, PermissionSet, QualifiedPermission, TargetOs};
use injex_transpile::{Language as TranspileLanguage, TranspileError};
use injex_parser::{
    append_macro_trace, scan_use_modules, MacroDef, MacroRule, ParseError, Parser as IxParser,
};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;

/// Injex 编译器与运行工具
#[derive(Debug, Parser)]
#[command(name = "injex", version, about, long_about = None)]
struct Cli {
    /// `.ixlib` 搜索路径，可多次指定；优先级高于当前目录与全局缓存
    #[arg(long = "lib-path", global = true, value_name = "DIR")]
    lib_paths: Vec<PathBuf>,

    /// 装载库时打印详细日志（库名 + 版本 + 来源路径）
    #[arg(long, short = 'v', global = true)]
    verbose: bool,

    /// 要执行的子命令
    #[command(subcommand)]
    command: Command,
}

/// injex 支持的子命令
#[derive(Debug, Subcommand)]
enum Command {
    /// 编译 Injex 源文件为可执行文件
    Build {
        /// 要编译的 .ix 源文件路径
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// 输出模式
        #[arg(short = 'm', long = "mode", value_enum, value_name = "MODE")]
        mode: BuildMode,

        /// 输出文件路径（默认与源文件同目录、同名）
        #[arg(short = 'o', long = "output", value_name = "OUT")]
        output: Option<PathBuf>,

        /// 授予的权限（可多次指定；默认全部拒绝）
        #[arg(long = "allow", value_name = "PERM")]
        allow: Vec<PermissionArg>,

        /// .injx 包仅限运行的系统（默认 any 不限制；仅 -m pkg 有效）
        #[arg(long = "target-os", value_enum, value_name = "OS", default_value = "any")]
        target_os: TargetOsArg,
    },

    /// 仅检查 Injex 源文件的词法、语法与静态语义，不执行、不生成产物
    Check {
        /// 要检查的 .ix 源文件路径
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },

    /// 解释执行 Injex 源文件
    Run {
        /// 要运行的 .ix 源文件路径
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// 授予的权限（可多次指定；默认全部拒绝）
        #[arg(long = "allow", value_name = "PERM")]
        allow: Vec<PermissionArg>,
    },

    /// 将受限 C / Python 子集转译为 Injex 源码
    Transpile {
        /// 输入源文件（单文件）或源目录（批量）
        #[arg(value_name = "PATH")]
        input: PathBuf,

        /// 输出 .ix 文件（单文件）或输出目录（批量）
        #[arg(short = 'o', long = "output", value_name = "OUT")]
        output: PathBuf,

        /// 源语言；单文件时可省略并按扩展名推断
        #[arg(long = "lang", value_enum, value_name = "LANG")]
        lang: Option<TranspileLang>,
    },
}

/// `injex transpile` 的源语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum TranspileLang {
    /// C 的 L1 子集。
    C,
    /// Python 的 L1 子集。
    Python,
}

impl TranspileLang {
    fn to_language(self) -> TranspileLanguage {
        match self {
            TranspileLang::C => TranspileLanguage::C,
            TranspileLang::Python => TranspileLanguage::Python,
        }
    }
}

/// `--allow` 参数：内置权限名或 `<库名>.<权限名>`。
#[derive(Debug, Clone, PartialEq, Eq)]
enum PermissionArg {
    /// 内置权限类。
    Builtin(PermissionClass),
    /// 库自定义权限类。
    Extra(QualifiedPermission),
}

impl FromStr for PermissionArg {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.trim() {
            "process-read" | "process_read" => {
                Ok(Self::Builtin(PermissionClass::ProcessRead))
            }
            "inject" => Ok(Self::Builtin(PermissionClass::Inject)),
            "network" => Ok(Self::Builtin(PermissionClass::Network)),
            raw if raw.contains('.') => raw
                .parse::<QualifiedPermission>()
                .map(Self::Extra),
            raw => Err(format!(
                "未知权限 '{}'（可用: process-read|inject|network|<库名>.<权限名>）",
                raw
            )),
        }
    }
}

impl PermissionArg {
    fn apply(self, set: &mut PermissionSet) {
        match self {
            PermissionArg::Builtin(class) => {
                set.grant(class);
            }
            PermissionArg::Extra(permission) => {
                set.grant_extra(permission);
            }
        }
    }
}

fn permissions_from(args: &[PermissionArg]) -> PermissionSet {
    let mut set = PermissionSet::deny_all();
    for arg in args {
        arg.clone().apply(&mut set);
    }
    set
}

/// `injex build -m pkg --target-os` 的目标系统限制。
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum TargetOsArg {
    /// 不限制（默认）
    Any,
    /// 仅限 Windows
    Windows,
    /// 仅限 Linux
    Linux,
    /// 仅限 macOS
    Macos,
}

impl TargetOsArg {
    fn to_target_os(self) -> TargetOs {
        match self {
            TargetOsArg::Any => TargetOs::Any,
            TargetOsArg::Windows => TargetOs::Windows,
            TargetOsArg::Linux => TargetOs::Linux,
            TargetOsArg::Macos => TargetOs::MacOS,
        }
    }
}

/// `injex build` 的输出模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum BuildMode {
    /// Linux ELF 可执行文件
    Elf,
    /// Windows PE 可执行文件（支持交叉编译）
    Exe,
    /// macOS Mach-O 可执行文件（macOS 本机构建）
    #[value(name = "macho")]
    MachO,
    /// 跨平台 .injx 包（WASM + manifest）
    Pkg,
}

/// 用户可见的统一错误格式：文件:行:列: 错误描述。
#[derive(Debug)]
enum AppError {
    /// 无位置的普通错误（如文件不存在）。
    Plain(String),
    /// 未捕获的 Injex 异常：与 WASM runtime 一样只输出核心文本。
    Uncaught(String),
    /// 带位置的源码错误。
    Located {
        /// 源文件路径。
        file: PathBuf,
        /// 行列位置。
        pos: injex_lexer::Position,
        /// 错误类别。
        category: &'static str,
        /// 错误描述。
        message: String,
    },
    /// 转译错误（已自带 `文件:行:列:` 格式）。
    Transpile(String),
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::Plain(msg) => write!(f, "injex: 错误: {}", msg),
            AppError::Uncaught(msg) => write!(f, "{}", msg),
            AppError::Located { file, pos, category, message } => write!(
                f,
                "{}:{}:{}: {}: {}",
                file.display(), pos.line, pos.column, category, message
            ),
            AppError::Transpile(msg) => write!(f, "{}", msg),
        }
    }
}

impl From<LexError> for AppError {
    fn from(err: LexError) -> Self {
        AppError::Located { file: PathBuf::new(), pos: err.pos, category: "词法错误", message: err.message }
    }
}

impl From<ParseError> for AppError {
    fn from(err: ParseError) -> Self {
        AppError::Located { file: PathBuf::new(), pos: err.pos, category: "语法错误", message: err.message }
    }
}

impl From<RuntimeError> for AppError {
    fn from(err: RuntimeError) -> Self {
        AppError::Located { file: PathBuf::new(), pos: err.pos, category: "运行时错误", message: err.message }
    }
}

impl From<TranspileError> for AppError {
    fn from(err: TranspileError) -> Self {
        AppError::Transpile(err.to_string())
    }
}

impl AppError {
    fn with_file(self, file: &Path) -> Self {
        match self {
            AppError::Located { pos, category, message, .. } => {
                AppError::Located { file: file.to_path_buf(), pos, category, message }
            }
            other => other,
        }
    }
}

/// 装载选项：CLI 层把 `--lib-path` 与当前源文件目录组合成搜索路径。
fn load_options(lib_paths: &[PathBuf], file: &Path) -> LoadOptions {
    let mut paths: Vec<PathBuf> = lib_paths.to_vec();
    if let Some(dir) = file.parent() {
        let dir = if dir.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            dir.to_path_buf()
        };
        if !paths.contains(&dir) {
            paths.push(dir);
        }
    }
    LoadOptions {
        lib_paths: paths,
        verbose: false,
        current_dir: None,
        cache_dir: None,
    }
}

/// 把库导出的宏（`ExportedMacro`）转换为 parser 的宏定义（`MacroDef`）。
///
/// 只搬运原始 token 流与位置（line/column），不注入任何类型信息（ISSUE-4）；
/// `SrcPos.file_id` 在节 4 实现“回库源码”双定位时才使用，本阶段丢弃。
fn exported_macro_to_def(m: &ExportedMacro) -> MacroDef {
    MacroDef {
        name: m.name.clone(),
        pos: injex_lexer::Position::new(m.pos.line, m.pos.column),
        rules: m
            .rules
            .iter()
            .map(|r| MacroRule {
                pattern: r.pattern.clone(),
                template: r.template.clone(),
                pos: injex_lexer::Position::new(r.pos.line, r.pos.column),
            })
            .collect(),
    }
}

/// 读取、词法扫描，装载 `use` 声明的库，并在宏展开前注入库宏，最终解析为 AST。
fn parse_source_with_libs(
    file: &Path,
    lib_paths: &[PathBuf],
    verbose: bool,
) -> Result<injex_parser::Program, AppError> {
    let source = std::fs::read_to_string(file)
        .map_err(|e| AppError::Plain(format!("读取文件 '{}' 失败: {}", file.display(), e)))?;
    let tokens = Lexer::new(&source)
        .tokenize()
        .map_err(|e| AppError::from(e).with_file(file))?;

    // 关键顺序：先扫描 use 并装载库宏，再 parse（parse 内含宏展开）。
    let mut options = load_options(lib_paths, file);
    options.verbose = verbose;
    let mut registry = LibraryRegistry::new(Vec::<String>::new());
    for name in scan_use_modules(&tokens) {
        let lib = codegen::load_library(&name, &options)
            .map_err(|e| AppError::Plain(format!("{}", e)))?;
        if verbose {
            // 日志走 stderr，避免污染 `injex run` 的程序输出（stdout 供管道使用）。
            eprintln!("injex: {}", lib.describe());
        }
        registry
            .add(lib)
            .map_err(|e| AppError::Plain(format!("{}", e)))?;
    }
    let macro_defs: Vec<MacroDef> = registry
        .exported_macros()
        .iter()
        .map(exported_macro_to_def)
        .collect();

    IxParser::new(tokens)
        .parse_program_with_macros(&macro_defs)
        .map_err(|e| AppError::from(e).with_file(file))
}

/// 读取源文件并降级为 IxIR。
fn lower_file(file: &Path, lib_paths: &[PathBuf], verbose: bool) -> Result<ir::Module, AppError> {
    ensure_file_exists(file)?;
    let program = parse_source_with_libs(file, lib_paths, verbose)?;
    ir::lower_program(&program).map_err(|e: LowerError| AppError::Located {
        file: file.to_path_buf(),
        pos: e.pos,
        category: "IR 错误",
        message: append_macro_trace(e.pos, &e.message),
    })
}

/// 仅做词法、语法与静态语义检查，不执行程序、不生成任何产物。
fn check_file(file: &Path, lib_paths: &[PathBuf], verbose: bool) -> Result<(), AppError> {
    ensure_file_exists(file)?;
    let _program = parse_source_with_libs(file, lib_paths, verbose)?;
    println!("injex: check 通过 {}", file.display());
    Ok(())
}

/// 检查源文件是否存在，若不存在则返回友好错误信息。
fn ensure_file_exists(path: &Path) -> Result<(), AppError> {
    if !path.exists() {
        return Err(AppError::Plain(format!("源文件不存在: {}", path.display())));
    }
    if !path.is_file() {
        return Err(AppError::Plain(format!("路径不是文件: {}", path.display())));
    }
    Ok(())
}

/// 将受限 C / Python 子集转译为 Injex 源码，单文件或目录批量。
fn transpile_source(
    input: &Path,
    output: &Path,
    lang: Option<TranspileLang>,
) -> Result<(), AppError> {
    if !input.exists() {
        return Err(AppError::Plain(format!("输入路径不存在: {}", input.display())));
    }
    if input.is_dir() {
        let lang = lang.ok_or_else(|| {
            AppError::Plain("批量转译目录时必须显式指定 --lang c|python".to_owned())
        })?;
        let report = injex_transpile::transpile_dir(input, output, lang.to_language())?;
        println!(
            "injex: 已批量转译 {} 个文件，报告 {}",
            report.entries.len(),
            report.report_path.display()
        );
        for entry in &report.entries {
            println!(
                "injex:   {} -> {}（成功 {}，TODO {}）",
                entry.source, entry.output, entry.stats.success, entry.stats.todos
            );
        }
        Ok(())
    } else {
        let result = injex_transpile::transpile_file(
            input,
            lang.map(TranspileLang::to_language),
        )?;
        if let Some(parent) = output.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    AppError::Plain(format!("创建输出目录 '{}' 失败: {}", parent.display(), e))
                })?;
            }
        }
        std::fs::write(output, &result.code).map_err(|e| {
            AppError::Plain(format!("写入 '{}' 失败: {}", output.display(), e))
        })?;
        println!(
            "injex: 已生成 {}（成功 {}，TODO {}）",
            output.display(), result.stats.success, result.stats.todos
        );
        Ok(())
    }
}

/// 读取、词法分析、语法分析并执行一个 `.ix` 文件，返回 `print` 的输出行。
fn run_file(
    file: &Path,
    permissions: PermissionSet,
    lib_paths: &[PathBuf],
    verbose: bool,
) -> Result<Vec<String>, AppError> {
    ensure_file_exists(file)?;
    let program = parse_source_with_libs(file, lib_paths, verbose)?;
    let mut interpreter = Interpreter::with_permissions(&program, permissions)
        .map_err(|e| AppError::from(e).with_file(file))?;
    interpreter.run().map_err(|e| {
        if e.message.starts_with("Uncaught ") {
            AppError::Uncaught(e.message)
        } else {
            match AppError::from(e).with_file(file) {
                AppError::Located { file, pos, category, message } => AppError::Located {
                    file,
                    pos,
                    category,
                    message: append_macro_trace(pos, &message),
                },
                other => other,
            }
        }
    })
}

/// 编译 `.ix` 源文件为可执行文件。
fn build_file(
    file: &Path,
    mode: BuildMode,
    output: Option<PathBuf>,
    permissions: PermissionSet,
    target_os: TargetOs,
    lib_paths: &[PathBuf],
    verbose: bool,
) -> Result<(), AppError> {
    let module = lower_file(file, lib_paths, verbose)?;

    if mode == BuildMode::Pkg {
        let out = output.unwrap_or_else(|| {
            let stem = file.file_stem().unwrap_or_default();
            file.with_file_name(format!("{}.injx", stem.to_string_lossy()))
        });
        let entry = module
            .functions
            .iter()
            .find(|f| f.name == "main")
            .or_else(|| module.functions.first())
            .map(|f| f.name.clone())
            .ok_or_else(|| AppError::Plain("源文件没有可导出的函数".to_owned()))?;
        let name = file.file_stem().unwrap_or_default().to_string_lossy().to_string();
        codegen::write_package(&module, &name, &entry, &permissions, target_os, &out)
            .map_err(|e: CodegenError| AppError::Plain(format!("{}", e)))?;
        println!("injex: 已生成 {}", out.display());
        return Ok(());
    }

    let target = match mode {
        BuildMode::Elf => CodegenTarget::Elf,
        BuildMode::Exe => CodegenTarget::Exe,
        BuildMode::MachO => CodegenTarget::MachO,
        BuildMode::Pkg => unreachable!(),
    };

    let out = output.unwrap_or_else(|| {
        let stem = file.file_stem().unwrap_or_default();
        let ext = if mode == BuildMode::Exe { ".exe" } else { "" };
        file.with_file_name(format!("{}{}", stem.to_string_lossy(), ext))
    });

    let obj = out.with_extension(if mode == BuildMode::Exe { "obj" } else { "o" });

    codegen::emit_object_file(&module, target, &obj)
        .map_err(|e: CodegenError| AppError::Plain(format!("{}", e)))?;
    codegen::link_executable(&obj, &out, target)
        .map_err(|e: CodegenError| AppError::Plain(format!("{}", e)))?;

    let _ = std::fs::remove_file(&obj);
    println!("injex: 已生成 {}", out.display());
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let lib_paths = cli.lib_paths;
    let verbose = cli.verbose;

    let result: Result<(), AppError> = match cli.command {
        Command::Build { file, mode, output, allow, target_os } => build_file(
            &file,
            mode,
            output,
            permissions_from(&allow),
            target_os.to_target_os(),
            &lib_paths,
            verbose,
        ),
        Command::Check { file } => check_file(&file, &lib_paths, verbose),
        Command::Transpile { input, output, lang } => transpile_source(&input, &output, lang),
        Command::Run { file, allow } => match run_file(&file, permissions_from(&allow), &lib_paths, verbose) {
            Ok(lines) => {
                for line in lines {
                    println!("{}", line);
                }
                Ok(())
            }
            Err(err) => Err(err),
        },
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{}", err);
            ExitCode::FAILURE
        }
    }
}
