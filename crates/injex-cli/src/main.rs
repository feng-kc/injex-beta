//! injex —— Injex 语言编译器命令行入口。
//!
//! `run` 子命令使用树遍历解释器执行 `.ix` 源码；
//! `build` 子命令走 IxIR → LLVM → 目标文件 → 可执行文件流程。

use clap::{Parser, Subcommand, ValueEnum};
use injex_codegen::{self as codegen, CodegenError, CodegenTarget};
use injex_interp::{Interpreter, RuntimeError};
use injex_ir::{self as ir, LowerError};
use injex_lexer::{LexError, Lexer};
use injex_std::{PermissionClass, PermissionSet, QualifiedPermission, TargetOs};
use injex_transpile::{Language as TranspileLanguage, TranspileError};
use injex_parser::{
    append_macro_trace, collect_macro_defs, register_source_files, scan_use_modules, Block, Expr,
    ExprKind, FnDecl, Item, MacroDef, ParseError, Parser as IxParser, Stmt, Type,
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

    /// 跳过 `injex run` 前的静态类型检查（逃生口；默认开启）
    #[arg(long, global = true)]
    no_typecheck: bool,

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
        #[arg(
            short = 'm', long = "mode", value_enum, value_name = "MODE",
            required_unless_present_any = ["dll", "shared"]
        )]
        mode: Option<BuildMode>,

        /// 产出 Windows 动态库（等价于 --shared）
        #[arg(long = "dll", conflicts_with = "shared")]
        dll: bool,

        /// 产出 Windows 动态库（等价于 --dll）
        #[arg(long = "shared")]
        shared: bool,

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

        /// --dll 仅 native 后端支持（用于三端诊断对拍）
        #[arg(long = "dll", hide = true)]
        dll: bool,
    },

    /// 解释执行 Injex 源文件
    Run {
        /// 要运行的 .ix 源文件路径
        #[arg(value_name = "FILE")]
        file: PathBuf,

        /// 授予的权限（可多次指定；默认全部拒绝）
        #[arg(long = "allow", value_name = "PERM")]
        allow: Vec<PermissionArg>,

        /// --dll 仅 native 后端支持（用于三端诊断对拍）
        #[arg(long = "dll", hide = true)]
        dll: bool,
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

    /// 从手写最小 C 头生成 Injex .ix 源码库
    Bindgen {
        /// 输入 C 头文件路径
        #[arg(value_name = "HEADER")]
        header: PathBuf,

        /// 输出 .ix 文件路径（默认与头文件同目录、同名 .ix）
        #[arg(short = 'o', long = "output", value_name = "OUT")]
        output: Option<PathBuf>,
    },

    /// 按 pkg.toml 清单把 libs/ 打包到目标目录（防 glob 误收）
    PackLibs {
        /// 源库根目录（默认 libs）
        #[arg(long = "src", value_name = "DIR", default_value = "libs")]
        src: PathBuf,

        /// 目标库根目录（默认 pkg/libs）
        #[arg(long = "out", value_name = "DIR", default_value = "pkg/libs")]
        out: PathBuf,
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
    /// Windows 动态库（--dll / --shared 的 mode 形态）
    Dll,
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

/// 二进制相对 `libs/`：发布包解压后零配置 import 的第三搜索根。
fn binary_libs_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.join("libs")))
}

/// `.ix` 源码库装载选项：`--lib-path` > 工作目录 > 二进制相对 libs/。
struct SourceLoadOptions {
    lib_paths: Vec<PathBuf>,
    current_dir: Option<PathBuf>,
    binary_libs_dir: Option<PathBuf>,
}

fn load_options(lib_paths: &[PathBuf], file: &Path) -> SourceLoadOptions {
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
    SourceLoadOptions {
        lib_paths: paths,
        current_dir: None,
        binary_libs_dir: binary_libs_dir(),
    }
}

fn library_leaf_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

fn validate_library_name(name: &str) -> bool {
    if name.is_empty()
        || name.contains('\\')
        || name.contains(':')
        || Path::new(name).is_absolute()
    {
        return false;
    }
    name.split('/').all(|seg| {
        !seg.is_empty()
            && seg != "."
            && seg != ".."
            && seg.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// 从 token 流收集本地定义的符号名 -> 种类标签（顶层 `fn` / `struct` / `class` / `macro_rules`）。
/// 键用于 local-wins（本地同名符号遮蔽库导出），值用于遮蔽日志的“本地 fn helper”措辞。
fn local_symbols(tokens: &[injex_lexer::Token]) -> std::collections::HashMap<String, &'static str> {
    use injex_lexer::TokenKind;
    let mut out = std::collections::HashMap::new();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < tokens.len() {
        match &tokens[i].kind {
            TokenKind::LBrace => depth += 1,
            TokenKind::RBrace => depth = depth.saturating_sub(1),
            TokenKind::Fn
            | TokenKind::Struct
            | TokenKind::Class
            | TokenKind::KwType
            | TokenKind::KwConst if depth == 0 => {
                let kind = match tokens[i].kind {
                    TokenKind::Fn => "fn",
                    TokenKind::Struct => "struct",
                    TokenKind::Class => "class",
                    TokenKind::KwType => "type",
                    _ => "const",
                };
                if let Some(TokenKind::Ident(name)) = tokens.get(i + 1).map(|t| &t.kind) {
                    out.insert(name.clone(), kind);
                }
            }
            TokenKind::Ident(name)
                if name == "macro_rules"
                    && depth == 0
                    && matches!(tokens.get(i + 1).map(|t| &t.kind), Some(TokenKind::Bang)) =>
            {
                if let Some(TokenKind::Ident(name)) = tokens.get(i + 2).map(|t| &t.kind) {
                    out.insert(name.clone(), "macro");
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// 内置模块：其 API 由编译器/运行时直接提供，不对应磁盘库文件。
///
/// `symbiosis` 的语义是“语法接受、运行时忽略”；内置模块不参与 `.ix` 源码库搜索。
fn is_builtin_module(name: &str) -> bool {
    ir::is_builtin_module(name)
}

/// 源码库 `.ix` 的搜索顺序：`--lib-path` > 工作目录 > 二进制相对 libs/。
fn source_search_paths(options: &SourceLoadOptions) -> Vec<PathBuf> {
    let mut paths = options.lib_paths.clone();
    let current = options
        .current_dir
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    if !paths.contains(&current) {
        paths.push(current);
    }
    if let Some(binary_libs) = &options.binary_libs_dir {
        if !paths.contains(binary_libs) {
            paths.push(binary_libs.clone());
        }
    }
    paths
}

/// 包元数据（来自 `pkg.toml` 的一个 `[package]` / `[package.<name>]` 节）。
#[derive(Debug, Clone)]
struct PackageMeta {
    name: String,
    version: String,
    dependencies: Vec<String>,
}

/// 极简 `pkg.toml` 解析：仅认 `[package]` / `[package.<name>]` 节与
/// `name` / `version` / `dependencies` 三个键，其余报中文诊断。
fn parse_pkg_toml(text: &str, path: &Path) -> Result<Vec<PackageMeta>, AppError> {
    fn bad(path: &Path, msg: String) -> AppError {
        AppError::Located {
            file: path.to_path_buf(),
            pos: injex_lexer::Position::new(1, 1),
            category: "包元数据错误",
            message: format!("包元数据 '{}' 解析失败：{}", path.display(), msg),
        }
    }
    let mut packages: Vec<PackageMeta> = Vec::new();
    let mut current: Option<PackageMeta> = None;
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            let name = match section.strip_prefix("package.") {
                Some(n) => n.trim().to_owned(),
                None if section == "package" => String::new(), // 由 name 字段补齐
                _ => return Err(bad(path, format!("第 {} 行不支持的节 '[{}]'", lineno + 1, section))),
            };
            if let Some(finished) = current.take() {
                packages.push(finished);
            }
            current = Some(PackageMeta { name, version: String::new(), dependencies: Vec::new() });
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(bad(path, format!("第 {} 行需要 key = value", lineno + 1)));
        };
        let key = key.trim();
        let value = value.trim();
        let cur = current.as_mut().ok_or_else(|| bad(path, format!("第 {} 行键在节外", lineno + 1)))?;
        match key {
            "name" | "version" => {
                let s = value.trim_matches('"').to_owned();
                if key == "name" { cur.name = s; } else { cur.version = s; }
            }
            "dependencies" => {
                let inner = value.strip_prefix('[').and_then(|v| v.strip_suffix(']'))
                    .ok_or_else(|| bad(path, format!("第 {} 行 dependencies 须为字符串数组", lineno + 1)))?;
                cur.dependencies = inner.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.trim_matches('"').to_owned())
                    .collect();
            }
            _ => return Err(bad(path, format!("第 {} 行不支持的键 '{}'", lineno + 1, key))),
        }
    }
    if let Some(last) = current {
        packages.push(last);
    }
    for pkg in &packages {
        if pkg.name.is_empty() {
            return Err(bad(path, "缺少 name 字段".to_owned()));
        }
    }
    Ok(packages)
}

/// 读取 `<lib_path>` 同目录的 `pkg.toml`，返回与 `name`（叶子名）匹配的包元数据。
fn read_package_meta(lib_path: &Path, name: &str) -> Result<Option<PackageMeta>, AppError> {
    let Some(dir) = lib_path.parent() else { return Ok(None) };
    let meta_path = dir.join("pkg.toml");
    if !meta_path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&meta_path).map_err(|e| AppError::Located {
        file: meta_path.clone(),
        pos: injex_lexer::Position::new(1, 1),
        category: "包元数据错误",
        message: format!("包元数据 '{}' 解析失败：{}", meta_path.display(), e),
    })?;
    let leaf = library_leaf_name(name);
    let packages = parse_pkg_toml(&text, &meta_path)?;
    Ok(packages.into_iter().find(|p| p.name == name || p.name == leaf))
}

/// 按分层库名查找 `<name>.ix` 源码库；`macro/math` 映射到 `<root>/macro/math.ix`。
fn find_source_library(name: &str, options: &SourceLoadOptions) -> Option<PathBuf> {
    if !validate_library_name(name) {
        return None;
    }
    let filename = format!("{}.ix", name);
    for dir in source_search_paths(options) {
        let candidate = dir.join(&filename);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// 为源码库的顶层 `fn` 构造限定名包装函数 `name::<原函数名>`。
///
/// 包装函数形参、返回类型与原函数完全一致，函数体只做一次普通调用并把返回值透传
/// （无返回值时只写表达式语句）。IR 侧按普通函数调用解析，无需改 parser/IR 语义。
fn source_lib_wrapper(lib_name: &str, original: &FnDecl) -> FnDecl {
    let pos = original.pos;
    let args: Vec<Expr> = original
        .params
        .iter()
        .map(|p| Expr {
            kind: ExprKind::Var(p.name.clone()),
            pos: p.pos,
        })
        .collect();
    let call = Expr {
        kind: ExprKind::Call {
            name: original.name.clone(),
            args,
        },
        pos,
    };
    let stmts = if original.ret.is_some() {
        vec![Stmt::Return {
            value: Some(call),
            pos,
        }]
    } else {
        vec![Stmt::Expr(call)]
    };
    FnDecl {
        name: format!("{}::{}", lib_name, original.name),
        params: original.params.clone(),
        ret: original.ret.clone(),
        body: Block { stmts },
        pos,
        caller_forwarding: true,
        is_pub: false,
        is_export: false,
    }
}

/// parser 为每个 Program 注入的内置 struct，不能作为源码库导出项再注入一次。
fn is_prelude_struct(name: &str) -> bool {
    matches!(
        name,
        "Error"
            | "PermissionDenied"
            | "ProcessNotFound"
            | "InvalidHandle"
            | "NotImplemented"
            | "Io"
            | "InvalidArgument"
            | "Process"
            | "Handle"
            | "UnsupportedPlatform"
    )
}

fn qualified_name(lib: &str, name: &str) -> String {
    format!("{}::{}", lib, name)
}

fn qualify_type(ty: &mut Type, lib: &str, type_names: &std::collections::HashSet<String>) {
    match ty {
        Type::Named(name) if type_names.contains(name) => *name = qualified_name(lib, name),
        Type::Vec(inner) => qualify_type(inner, lib, type_names),
        Type::Ptr(inner, _) => qualify_type(inner, lib, type_names),
        Type::Fn(params, ret) => {
            for p in params {
                qualify_type(p, lib, type_names);
            }
            qualify_type(ret, lib, type_names);
        }
        _ => {}
    }
}

fn qualify_call_name(name: &mut String, lib: &str, type_names: &std::collections::HashSet<String>) {
    if let Some((ty, method)) = name.rsplit_once("::") {
        if type_names.contains(ty) {
            *name = format!("{}::{}", qualified_name(lib, ty), method);
        }
    }
}

fn rewrite_expr(
    expr: &mut Expr,
    lib: &str,
    type_names: &std::collections::HashSet<String>,
    const_names: &std::collections::HashSet<String>,
) {
    match &mut expr.kind {
        ExprKind::Var(name) if const_names.contains(name) => *name = qualified_name(lib, name),
        ExprKind::StructLiteral { name, fields } => {
            if type_names.contains(name) {
                *name = qualified_name(lib, name);
            }
            for (_, value) in fields {
                rewrite_expr(value, lib, type_names, const_names);
            }
        }
        ExprKind::Call { name, args } => {
            qualify_call_name(name, lib, type_names);
            for arg in args {
                rewrite_expr(arg, lib, type_names, const_names);
            }
        }
        ExprKind::MethodCall { object, args, .. } => {
            rewrite_expr(object, lib, type_names, const_names);
            for arg in args {
                rewrite_expr(arg, lib, type_names, const_names);
            }
        }
        ExprKind::FieldAccess { object, .. } | ExprKind::Unary { operand: object, .. } => {
            rewrite_expr(object, lib, type_names, const_names)
        }
        ExprKind::Binary { lhs, rhs, .. } => {
            rewrite_expr(lhs, lib, type_names, const_names);
            rewrite_expr(rhs, lib, type_names, const_names);
        }
        ExprKind::VecLiteral { items } => {
            for item in items {
                rewrite_expr(item, lib, type_names, const_names);
            }
        }
        ExprKind::Cast { expr: inner, ty, .. } => {
            rewrite_expr(inner, lib, type_names, const_names);
            qualify_type(ty, lib, type_names);
        }
        ExprKind::SizeOf(ty) => qualify_type(ty, lib, type_names),
        _ => {}
    }
}

fn rewrite_block(
    block: &mut Block,
    lib: &str,
    type_names: &std::collections::HashSet<String>,
    const_names: &std::collections::HashSet<String>,
) {
    for stmt in &mut block.stmts {
        match stmt {
            Stmt::Let(decl) => {
                qualify_type(&mut decl.ty, lib, type_names);
                rewrite_expr(&mut decl.init, lib, type_names, const_names);
            }
            Stmt::Return { value: Some(expr), .. } | Stmt::Throw { value: expr, .. } | Stmt::Expr(expr) => {
                rewrite_expr(expr, lib, type_names, const_names)
            }
            Stmt::If { cond, then, otherwise, .. } => {
                rewrite_expr(cond, lib, type_names, const_names);
                rewrite_block(then, lib, type_names, const_names);
                if let Some(otherwise) = otherwise {
                    rewrite_block(otherwise, lib, type_names, const_names);
                }
            }
            Stmt::While { cond, body, .. } => {
                rewrite_expr(cond, lib, type_names, const_names);
                rewrite_block(body, lib, type_names, const_names);
            }
            Stmt::Try { body, catches, .. } => {
                rewrite_block(body, lib, type_names, const_names);
                for clause in catches {
                    qualify_type(&mut clause.ty, lib, type_names);
                    rewrite_block(&mut clause.body, lib, type_names, const_names);
                }
            }
            Stmt::Return { value: None, .. } => {}
        }
    }
}

fn rewrite_fn(
    f: &mut FnDecl,
    lib: &str,
    type_names: &std::collections::HashSet<String>,
    const_names: &std::collections::HashSet<String>,
) {
    for p in &mut f.params {
        qualify_type(&mut p.ty, lib, type_names);
    }
    if let Some(ret) = &mut f.ret {
        qualify_type(ret, lib, type_names);
    }
    rewrite_block(&mut f.body, lib, type_names, const_names);
}

/// 为非 fn 导出项生成 `lib::Name` 副本。
fn qualified_item(
    item: &Item,
    lib: &str,
    type_names: &std::collections::HashSet<String>,
    const_names: &std::collections::HashSet<String>,
) -> Option<Item> {
    match item {
        Item::Struct(def) => {
            let mut copy = def.clone();
            copy.name = qualified_name(lib, &copy.name);
            if let Some(parent) = &mut copy.parent {
                if type_names.contains(parent) {
                    *parent = qualified_name(lib, parent);
                }
            }
            for field in &mut copy.fields {
                qualify_type(&mut field.ty, lib, type_names);
            }
            Some(Item::Struct(copy))
        }
        Item::Impl(block) => {
            let mut copy = block.clone();
            if type_names.contains(&copy.type_name) {
                copy.type_name = qualified_name(lib, &copy.type_name);
            }
            for method in &mut copy.methods {
                rewrite_fn(method, lib, type_names, const_names);
            }
            Some(Item::Impl(copy))
        }
        Item::TypeDecl(decl) => {
            let mut copy = decl.clone();
            copy.name = qualified_name(lib, &copy.name);
            for target in &mut copy.implicit_to {
                if type_names.contains(target) {
                    *target = qualified_name(lib, target);
                }
            }
            Some(Item::TypeDecl(copy))
        }
        Item::Var(var) if var.is_const => {
            let mut copy = var.clone();
            copy.name = qualified_name(lib, &copy.name);
            qualify_type(&mut copy.ty, lib, type_names);
            rewrite_expr(&mut copy.init, lib, type_names, const_names);
            Some(Item::Var(copy))
        }
        _ => None,
    }
}

/// 查找并解析同名 `.ix` 源码库，返回其路径与待注入消费者 AST 的顶层项。
///
/// 含顶层可导出项的 `.ix` 才算源码库；导出面为顶层 `fn` / `struct` / `class` / `impl` /
/// `type` / `const`。纯 `macro_rules!` 的 `.ix` 只是 `.ixlib` 的构建源，返回 `Ok(None)` 回退到
/// 正常 `.ixlib` 装载，避免“同名 .ix 抢先却不注册宏”。
///
/// 注入纪律：顶层 fn 保留原名供库内互调并生成 `name::<原名字>` 包装；
/// struct/class/impl/type/const 以 `name::<原名字>` 注入，库内引用同步改写；
/// 本地同名时本地优先，跳过整个库并给事实性警告。
///
/// `taken` 是消费者本地符号 + 之前源码库已占用的顶层 fn 名：命中则跳过该库 fn，
/// 既不与消费者本地同名函数冲突，也避免多库之间的重名导致重复定义错误。
type SourceLibrary = (PathBuf, Vec<Item>, Vec<MacroDef>);

fn load_source_library_items(
    name: &str,
    options: &SourceLoadOptions,
    verbose: bool,
    taken: &mut std::collections::HashSet<String>,
) -> Result<Option<SourceLibrary>, AppError> {
    load_source_library_items_inner(name, options, verbose, taken, 0)
}

/// 一层依赖解析：装载库后读取同目录 `pkg.toml`，按其 `dependencies` 解析并注入直接依赖。
/// `depth` 为 0 时解析一层依赖，为 1 时不再递归（嵌套递归留 ISSUE-38）。
fn load_source_library_items_inner(
    name: &str,
    options: &SourceLoadOptions,
    verbose: bool,
    taken: &mut std::collections::HashSet<String>,
    depth: usize,
) -> Result<Option<SourceLibrary>, AppError> {
    let (path, mut items, mut macros) = match load_one_library(name, options, verbose, taken)? {
        Some(lib) => lib,
        None => return Ok(None),
    };
    if depth == 0 {
        if let Some(meta) = read_package_meta(&path, name)? {
            for dep in &meta.dependencies {
                let (dep_name, want_version) = match dep.split_once('@') {
                    Some((n, v)) => (n, Some(v)),
                    None => (dep.as_str(), None),
                };
                let dep_path = find_source_library(dep_name, options).ok_or_else(|| AppError::Located {
                    file: path.clone(),
                    pos: injex_lexer::Position::new(1, 1),
                    category: "包依赖错误",
                    message: format!("包 '{}' 的依赖 '{}' 未找到", name, dep_name),
                })?;
                if let Some(want) = want_version {
                    let dep_meta = read_package_meta(&dep_path, dep_name)?;
                    let actual = dep_meta.as_ref().map(|m| m.version.as_str()).unwrap_or("");
                    if actual != want {
                        return Err(AppError::Located {
                            file: path.clone(),
                            pos: injex_lexer::Position::new(1, 1),
                            category: "包依赖错误",
                            message: format!("包 '{}' 版本不符：需要 {}，实际 {}", dep_name, want, actual),
                        });
                    }
                }
                if let Some((_, mut dep_items, mut dep_macros)) =
                    load_source_library_items_inner(dep_name, options, verbose, taken, 1)?
                {
                    if verbose {
                        eprintln!("injex: 已解析依赖 '{}'（{}）", dep_name, dep_path.display());
                    }
                    items.append(&mut dep_items);
                    macros.append(&mut dep_macros);
                }
            }
        }
    }
    Ok(Some((path, items, macros)))
}

fn load_one_library(
    name: &str,
    options: &SourceLoadOptions,
    verbose: bool,
    taken: &mut std::collections::HashSet<String>,
) -> Result<Option<SourceLibrary>, AppError> {
    let Some(path) = find_source_library(name, options) else {
        return Ok(None);
    };
    let source = std::fs::read_to_string(&path)
        .map_err(|e| AppError::Plain(format!("读取源码库 '{}' 失败: {}", path.display(), e)))?;
    let tokens = Lexer::new(&source)
        .tokenize()
        .map_err(|e| AppError::from(e).with_file(&path))?;
    let program = IxParser::new(tokens.clone())
        .parse_program()
        .map_err(|e| AppError::from(e).with_file(&path))?;

    fn export_name(item: &Item) -> Option<(String, &'static str)> {
        match item {
            Item::Fn(f) => Some((f.name.clone(), "fn")),
            Item::ExternFn(f) => Some((f.name.clone(), "extern fn")),
            Item::Struct(def) if !is_prelude_struct(&def.name) => Some((def.name.clone(), "struct")),
            Item::Impl(block) => Some((block.type_name.clone(), "impl")),
            Item::TypeDecl(decl) => Some((decl.name.clone(), "type")),
            Item::Var(var) if var.is_const => Some((var.name.clone(), "const")),
            _ => None,
        }
    }

    if !program.items.iter().any(|item| export_name(item).is_some()) {
        // 纯宏库：.ix 天然承载 macro_rules，直接注册限定宏，不再依赖 .ixlib 预构建。
        let mut macros = collect_macro_defs(&tokens)
            .map_err(|e| AppError::from(e).with_file(&path))?;
        if macros.is_empty() {
            return Ok(None);
        }
        let namespace = library_leaf_name(name);
        for def in &mut macros {
            def.name = format!("{}::{}", namespace, def.name);
            for rule in &mut def.rules {
                rule.src.file_id = 0;
            }
        }
        if verbose {
            eprintln!("injex: 已装载纯宏源码库 '{}'（{}）", name, path.display());
        }
        return Ok(Some((path, Vec::new(), macros)));
    }

    let type_names: std::collections::HashSet<String> = program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Struct(def) if !is_prelude_struct(&def.name) => Some(def.name.clone()),
            Item::TypeDecl(decl) => Some(decl.name.clone()),
            _ => None,
        })
        .collect();
    let const_names: std::collections::HashSet<String> = program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Var(var) if var.is_const => Some(var.name.clone()),
            _ => None,
        })
        .collect();

    let local_taken = taken.clone();
    let mut conflicts: Vec<String> = Vec::new();
    for item in &program.items {
        if let Some((original, kind)) = export_name(item) {
            if local_taken.contains(&original) {
                let label = format!("{} {}", kind, original);
                if !conflicts.contains(&label) {
                    conflicts.push(label);
                }
            }
        }
    }
    if !conflicts.is_empty() {
        eprintln!(
            "injex: 警告: 源码库 '{}' 的以下符号与已有符号重名，已跳过该库：{}",
            name,
            conflicts.join(", ")
        );
        return Ok(Some((path, Vec::new(), Vec::new())));
    }

    let mut items = Vec::new();
    for item in &program.items {
        let Some((original, _)) = export_name(item) else { continue };
        if let Item::Fn(f) = item {
            let mut rewritten = f.clone();
            rewrite_fn(&mut rewritten, name, &type_names, &const_names);
            items.push(Item::Fn(rewritten.clone()));
            items.push(Item::Fn(source_lib_wrapper(library_leaf_name(name), &rewritten)));
        } else if let Item::ExternFn(f) = item {
            let mut rewritten = f.clone();
            rewrite_fn(&mut rewritten, name, &type_names, &const_names);
            items.push(Item::ExternFn(rewritten));
        } else if let Some(copy) = qualified_item(item, name, &type_names, &const_names) {
            items.push(copy);
        }
        taken.insert(original);
    }
    Ok(Some((path, items, Vec::new())))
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

    // 关键顺序：先扫描 import 并装载 .ix 源码库宏，再 parse（parse 内含宏展开）。
    let options = load_options(lib_paths, file);
    let locals = local_symbols(&tokens);
    let mut global_sources: Vec<String> = Vec::new();
    let mut source_lib_items: Vec<Item> = Vec::new();
    let mut source_lib_macros: Vec<MacroDef> = Vec::new();
    let mut taken: std::collections::HashSet<String> = locals.keys().cloned().collect();
    for name in scan_use_modules(&tokens) {
        if is_builtin_module(&name) {
            continue;
        }
        if let Some((src_path, mut items, mut macros)) =
            load_source_library_items(&name, &options, verbose, &mut taken)?
        {
            if verbose {
                eprintln!("injex: 已装载源码库 '{}'（{}）", name, src_path.display());
            }
            for item in &items {
                if let Item::Fn(f) = item {
                    if !f.name.contains("::") {
                        taken.insert(f.name.clone());
                    }
                }
            }
            if !macros.is_empty() {
                let file_id = global_sources.len() as u32 + 1;
                global_sources.push(format!("{}/{}", name, src_path.display()));
                for def in &mut macros {
                    def.src.file_id = file_id;
                    for rule in &mut def.rules {
                        rule.src.file_id = file_id;
                    }
                }
                source_lib_macros.append(&mut macros);
            }
            source_lib_items.append(&mut items);
            continue;
        }
        let searched = source_search_paths(&options)
            .iter()
            .map(|p| p.join(format!("{}.ix", name)).display().to_string())
            .collect::<Vec<_>>()
            .join("\n  - ");
        return Err(AppError::Located {
            file: file.to_path_buf(),
            pos: injex_lexer::Position::new(1, 1),
            category: "IR 错误",
            message: format!("库 '{}' 未找到；已搜索以下路径：\n  - {}", name, searched),
        });
    }

    register_source_files(&global_sources);
    let program = IxParser::new(tokens.clone())
        .parse_program_with_macros_and_items(&source_lib_macros, &source_lib_items)
        .map_err(|e| AppError::from(e).with_file(file))?;
    Ok(program)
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
/// 绑定生成器：手写最小 C 头 → .ix 源码库。
fn bindgen_header(header: &Path, output: Option<PathBuf>) -> Result<(), AppError> {
    let src = std::fs::read_to_string(header)
        .map_err(|e| AppError::Plain(format!("读取头文件 {} 失败: {}", header.display(), e)))?;
    let generated = injex_bindgen::generate(&src, &header.to_string_lossy())
        .map_err(|e| AppError::Located {
            file: header.to_path_buf(),
            pos: injex_lexer::Position::new(e.line, 1),
            category: "bindgen 错误",
            message: e.message,
        })?;
    let out = output.unwrap_or_else(|| header.with_extension("ix"));
    std::fs::write(&out, generated)
        .map_err(|e| AppError::Plain(format!("写入 {} 失败: {}", out.display(), e)))?;
    println!("injex: 已生成 {}", out.display());
    Ok(())
}

/// 按 `pkg.toml` 清单打包 libs/ → 目标目录：只收 `.ix` 与 `pkg.toml`，
/// 排除 `.h`/`.c` 等非分发物；有 pkg.toml 的目录按其声明包清单收拢，
/// 无 pkg.toml 的目录（零配置宏库）收其全部 `.ix`。
fn pack_libs(src: &Path, out: &Path) -> Result<(), AppError> {
    if !src.is_dir() {
        return Err(AppError::Plain(format!("源库根目录不存在: {}", src.display())));
    }
    fn collect(dir: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                collect(&path, files)?;
            } else {
                files.push(path);
            }
        }
        Ok(())
    }
    let mut all = Vec::new();
    collect(src, &mut all).map_err(|e| AppError::Plain(format!("扫描 {} 失败: {}", src.display(), e)))?;
    let mut to_copy: Vec<PathBuf> = Vec::new();
    for path in &all {
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name == "pkg.toml" {
            let text = std::fs::read_to_string(path).map_err(|e| AppError::Plain(format!("读取 {} 失败: {}", path.display(), e)))?;
            to_copy.push(path.clone());
            for pkg in parse_pkg_toml(&text, path)? {
                to_copy.push(path.parent().unwrap().join(format!("{}.ix", pkg.name)));
            }
        }
    }
    // 零配置目录（无 pkg.toml）的 .ix 全部收录
    for path in &all {
        if path.extension().and_then(|s| s.to_str()) != Some("ix") {
            continue;
        }
        let dir_has_manifest = path.parent().map(|p| p.join("pkg.toml").is_file()).unwrap_or(false);
        if !dir_has_manifest {
            to_copy.push(path.clone());
        }
    }
    to_copy.sort();
    to_copy.dedup();
    for path in &to_copy {
        if !path.is_file() {
            return Err(AppError::Plain(format!("清单声明的库文件不存在: {}", path.display())));
        }
        let rel = path.strip_prefix(src).unwrap();
        let dest = out.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| AppError::Plain(format!("创建 {} 失败: {}", parent.display(), e)))?;
        }
        std::fs::copy(path, &dest).map_err(|e| AppError::Plain(format!("复制 {} 失败: {}", path.display(), e)))?;
    }
    println!("injex: 已按清单打包 {} 个文件到 {}", to_copy.len(), out.display());
    Ok(())
}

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

/// 默认静态类型检查：复用与 `build` 相同的 IR lowering，只取诊断、丢弃产物。
/// 这样 `run` 与后端编译共享同一套类型规则，不会出现“能跑但编不过”的偏差。
fn static_typecheck(file: &Path, program: &injex_parser::Program) -> Result<(), AppError> {
    ir::lower_program(program).map_err(|e: LowerError| AppError::Located {
        file: file.to_path_buf(),
        pos: e.pos,
        category: "类型检查错误",
        message: append_macro_trace(e.pos, &e.message),
    })?;
    Ok(())
}

/// 非 native exe 后端遇到 `extern fn` 时，在 IR 阶段给中文诊断。
fn ensure_extern_native(names: Vec<String>, backend: &str, file: &Path) -> Result<(), AppError> {
    if names.is_empty() {
        return Ok(());
    }
    Err(AppError::Located {
        file: file.to_path_buf(),
        pos: injex_lexer::Position::new(1, 1),
        category: "IR 错误",
        message: format!(
            "extern fn 仅 native 后端支持：{}；当前后端：{}",
            names.join(", "),
            backend
        ),
    })
}

/// 读取、词法分析、语法分析并执行一个 `.ix` 文件，返回 `print` 的输出行。
fn run_file(
    file: &Path,
    permissions: PermissionSet,
    lib_paths: &[PathBuf],
    verbose: bool,
    typecheck: bool,
) -> Result<Vec<String>, AppError> {
    ensure_file_exists(file)?;
    let program = parse_source_with_libs(file, lib_paths, verbose)?;
    let extern_names: Vec<String> = program
        .items
        .iter()
        .filter_map(|item| match item {
            Item::ExternFn(f) => Some(f.name.clone()),
            _ => None,
        })
        .collect();
    ensure_extern_native(extern_names, "解释器", file)?;
    if typecheck {
        static_typecheck(file, &program)?;
    }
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
    if mode != BuildMode::Exe && mode != BuildMode::Dll {
        let backend = match mode {
            BuildMode::Pkg => "WASM",
            BuildMode::Elf => "ELF",
            BuildMode::MachO => "Mach-O",
            BuildMode::Exe | BuildMode::Dll => unreachable!(),
        };
        ensure_extern_native(
            module.externs.iter().map(|e| e.name.clone()).collect(),
            backend,
            file,
        )?;
    }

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
        BuildMode::Dll => CodegenTarget::Dll,
        BuildMode::Pkg => unreachable!(),
    };

    let out = output.unwrap_or_else(|| {
        let stem = file.file_stem().unwrap_or_default();
        let ext = if mode == BuildMode::Exe {
            ".exe"
        } else if mode == BuildMode::Dll {
            ".dll"
        } else {
            ""
        };
        file.with_file_name(format!("{}{}", stem.to_string_lossy(), ext))
    });

    let obj = out.with_extension(if mode == BuildMode::Exe || mode == BuildMode::Dll { "obj" } else { "o" });

    codegen::emit_object_file(&module, target, &obj)
        .map_err(|e: CodegenError| AppError::Plain(format!("{}", e)))?;
    codegen::link_executable(&obj, &out, target)
        .map_err(|e: CodegenError| AppError::Plain(format!("{}", e)))?;

    let _ = std::fs::remove_file(&obj);
    println!("injex: 已生成 {}", out.display());
    Ok(())
}

/// --dll / --shared 在解释器 / WASM 等非 native 后端的中文诊断（文本锁定）。
fn dll_unsupported(backend: &str, file: &Path) -> AppError {
    AppError::Located {
        file: file.to_path_buf(),
        pos: injex_lexer::Position::new(1, 1),
        category: "IR 错误",
        message: format!("--dll 仅 native 后端支持；当前后端：{}", backend),
    }
}

fn report_result(result: Result<(), AppError>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{}", err);
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let lib_paths = cli.lib_paths;
    let verbose = cli.verbose;
    let no_typecheck = cli.no_typecheck;

    let result: Result<(), AppError> = match cli.command {
        Command::Build { file, mode, dll, shared, output, allow, target_os } => {
            let wants_dll = dll || shared;
            let mode: Result<BuildMode, AppError> = if wants_dll {
                match mode {
                    Some(BuildMode::Dll) | None => Ok(BuildMode::Dll),
                    Some(other) => {
                        let backend = match other {
                            BuildMode::Pkg => "WASM",
                            BuildMode::Elf => "ELF",
                            BuildMode::MachO => "Mach-O",
                            BuildMode::Exe | BuildMode::Dll => "native exe",
                        };
                        Err(dll_unsupported(backend, &file))
                    }
                }
            } else {
                Ok(mode.unwrap_or(BuildMode::Dll))
            };
            let mode = match mode {
                Ok(m) => m,
                Err(e) => return report_result(Err(e)),
            };
            build_file(
                &file,
                mode,
                output,
                permissions_from(&allow),
                target_os.to_target_os(),
                &lib_paths,
                verbose,
            )
        }
        Command::Check { file, dll } => {
            if dll {
                Err(dll_unsupported("解释器", &file))
            } else {
                check_file(&file, &lib_paths, verbose)
            }
        }
        Command::Transpile { input, output, lang } => transpile_source(&input, &output, lang),
        Command::Bindgen { header, output } => bindgen_header(&header, output),
        Command::PackLibs { src, out } => pack_libs(&src, &out),
        Command::Run { file, allow, dll } => {
            if dll {
                Err(dll_unsupported("解释器", &file))
            } else {
                match run_file(
                    &file,
                    permissions_from(&allow),
                    &lib_paths,
                    verbose,
                    !no_typecheck,
                ) {
                    Ok(lines) => {
                        for line in lines {
                            println!("{}", line);
                        }
                        Ok(())
                    }
                    Err(err) => Err(err),
                }
            }
        }
    };

    report_result(result)
}

#[cfg(test)]
mod cli_tests {
    use super::*;

    #[test]
    fn symbiosis_is_builtin_but_unknown_names_are_not() {
        assert!(is_builtin_module("symbiosis"));
        assert!(is_builtin_module("std"));
        assert!(!is_builtin_module("mylib"));
        assert!(!is_builtin_module(""));
    }
}
