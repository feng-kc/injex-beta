//! injex —— Injex 语言编译器命令行入口。
//!
//! `run` 子命令使用树遍历解释器执行 `.ix` 源码；
//! `build` 子命令走 IxIR → LLVM → 目标文件 → 可执行文件流程。

use clap::{Parser, Subcommand, ValueEnum};
use injex_codegen::{
    self as codegen, CodegenError, CodegenTarget, ExportedMacro, ExportedRule, LibraryRegistry,
    LoadOptions,
};
use injex_interp::{Interpreter, RuntimeError};
use injex_ir::{self as ir, LowerError};
use injex_lexer::{LexError, Lexer};
use injex_std::{PermissionClass, PermissionSet, QualifiedPermission, TargetOs};
use injex_transpile::{Language as TranspileLanguage, TranspileError};
use injex_parser::{
    append_macro_trace, collect_macro_defs, register_source_files, scan_use_modules, Block, Expr,
    ExprKind, FnDecl, Item, MacroDef, MacroRule, ParseError, Parser as IxParser, Stmt, Type,
};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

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

        /// 输出模式（`--lib` 构建库包时不需要）
        #[arg(
            short = 'm',
            long = "mode",
            value_enum,
            value_name = "MODE",
            required_unless_present = "lib"
        )]
        mode: Option<BuildMode>,

        /// 输出文件路径（默认与源文件同目录、同名）
        #[arg(short = 'o', long = "output", value_name = "OUT")]
        output: Option<PathBuf>,

        /// 授予的权限（可多次指定；默认全部拒绝）
        #[arg(long = "allow", value_name = "PERM")]
        allow: Vec<PermissionArg>,

        /// .injx 包仅限运行的系统（默认 any 不限制；仅 -m pkg 有效）
        #[arg(long = "target-os", value_enum, value_name = "OS", default_value = "any")]
        target_os: TargetOsArg,

        /// 构建 .ixlib 库包而非可执行文件（宏以原始 token 流导出，不预展开）
        #[arg(long = "lib")]
        lib: bool,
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

/// 二进制相对 `libs/`：发布包解压后零配置 import 的第三搜索根。
fn binary_libs_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|p| p.join("libs")))
}

/// 装载选项：CLI 层把 `--lib-path` 与当前源文件目录组合成搜索路径。
/// 二进制相对 `libs/` 独立成字段，保证搜索顺序仍是 `--lib-path` > 工作目录 > libs/。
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
        binary_libs_dir: binary_libs_dir(),
        cache_dir: None,
    }
}

/// 把库导出的宏（`ExportedMacro`）转换为 parser 的宏定义（`MacroDef`）。
///
/// 只搬运原始 token 流与位置，不注入任何类型信息（ISSUE-4）。
/// `file_base` 是该库在全局文件表中的偏移：`SrcPos.file_id` 加上它得到全局 `SourcePos.file_id`，
/// 保证多库装载时库内规则位置仍能映射回正确的库源码（双定位，节 4）。
fn exported_macro_to_def(m: &ExportedMacro, file_base: u32) -> MacroDef {
    let to_src = |p: &codegen::SrcPos| injex_parser::SourcePos {
        file_id: p.file_id + file_base,
        line: p.line,
        column: p.column,
    };
    MacroDef {
        name: m.name.clone(),
        pos: injex_lexer::Position::new(m.pos.line, m.pos.column),
        src: to_src(&m.pos),
        rules: m
            .rules
            .iter()
            .map(|r| MacroRule {
                pattern: r.pattern.clone(),
                template: r.template.clone(),
                pos: injex_lexer::Position::new(r.pos.line, r.pos.column),
                src: to_src(&r.pos),
            })
            .collect(),
    }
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

/// 扫描 `库名::符号` 形式的调用/路径，做“仅解析校验”（节 4 链接深度）。
///
/// 对每条限定路径：若前缀是已装载库名，检查 `库名::符号` 是否在库导出表中存在。
/// 函数体不链接——真实函数调用以“库符号已解析但 .ixlib 不含可执行代码”明确报错；
/// 宏调用（`库名::宏!()`）不是函数调用，交给 `expand_program` 在调用点展开。
fn check_library_symbols(
    tokens: &[injex_lexer::Token],
    registry: &LibraryRegistry,
    lib_names: &std::collections::HashSet<String>,
) -> Result<(), AppError> {
    use injex_lexer::TokenKind;
    let mut i = 0usize;
    while i + 2 < tokens.len() {
        if let TokenKind::Ident(first) = &tokens[i].kind {
            if tokens[i + 1].kind == TokenKind::ColonColon {
                if let TokenKind::Ident(second) = &tokens[i + 2].kind {
                    // 内置 API 前缀（host::/inject::/net::/mem::）固定解析为 symbiosis 宿主 API，
                    // 不参与跨库符号校验。即使 lib_names 因手工放置的冲突 .ixlib 含同名前缀，
                    // 也不能把 host::list() 误报为“库未导出符号”。名单由 injex-ir 单一维护。
                    if lib_names.contains(first) && !ir::is_builtin_api_namespace(first) {
                        let qualified = format!("{}::{}", first, second);
                        // 已登记为本地符号（local-wins 的另一种入口）则整体跳过。
                        if registry.is_local(&qualified) {
                            i += 1;
                            continue;
                        }
                        if registry.resolve(&qualified).is_none() {
                            return Err(AppError::Plain(format!(
                                "库 '{}' 未导出符号 '{}'（该符号在库中不存在或未被导出）",
                                first, second
                            )));
                        }
                        // 真实函数调用：`库名::符号(`；宏调用是 `库名::宏!(`，不在此报错。
                        if matches!(
                            tokens.get(i + 3).map(|t| &t.kind),
                            Some(TokenKind::LParen)
                        ) {
                            return Err(AppError::Plain(format!(
                                "库符号 '{}' 已解析但 .ixlib 不含可执行代码\
                                 （可执行代码分发为独立格式变更，节 2 格式 v2 预留）",
                                qualified
                            )));
                        }
                    }
                }
            }
        }
        i += 1;
    }
    Ok(())
}

/// 内置模块：其 API 由编译器/运行时直接提供，不对应磁盘上的 `.ixlib`。
///
/// `symbiosis` 是 Injex 标准库的一等内置模块（`host::` / `inject::` / `net::` / `mem::` 宿主 API，
/// 签名在 `injex_ir::symbiosis_signature`、权限在 `injex_std`），从 v0.1 起其语义就是
/// “语法接受、运行时忽略”。节 3 把模块声明改为真实库装载后必须豁免内置模块，
/// 否则会把 `import "symbiosis";` 误当外部库去磁盘找 `symbiosis.ixlib` 并报错。
///
/// 名单由 `injex_ir::BUILTIN_MODULES` 单一维护，本函数与库构建侧保留名校验共用，
/// 新增内置模块只在 `injex-ir` 的集合登记，不在此处新增分支。
fn is_builtin_module(name: &str) -> bool {
    ir::is_builtin_module(name)
}

/// 源码库 `.ix` 的搜索顺序与 `.ixlib` 一致：`--lib-path` > 工作目录 > 二进制相对 libs/。
fn source_search_paths(options: &LoadOptions) -> Vec<PathBuf> {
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

/// 按分层库名查找 `<name>.ix` 源码库；`macro/math` 映射到 `<root>/macro/math.ix`。
fn find_source_library(name: &str, options: &LoadOptions) -> Option<PathBuf> {
    if codegen::validate_library_name(name).is_err() {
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
    options: &LoadOptions,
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
        let namespace = codegen::library_leaf_name(name);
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
            items.push(Item::Fn(source_lib_wrapper(name, &rewritten)));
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

    // 关键顺序：先扫描 use 并装载库宏，再 parse（parse 内含宏展开）。
    let mut options = load_options(lib_paths, file);
    options.verbose = verbose;
    let locals = local_symbols(&tokens);
    let mut registry = LibraryRegistry::new(locals.keys().cloned());
    let mut global_sources: Vec<String> = Vec::new();
    let mut lib_names: std::collections::HashSet<String> = std::collections::HashSet::new();
    // `.ix` 源码库的顶层 fn 包装项与纯宏库宏定义，解析消费者 AST 时统一注入。
    let mut source_lib_items: Vec<Item> = Vec::new();
    let mut source_lib_macros: Vec<MacroDef> = Vec::new();
    // 消费者本地符号 + 已装载源码库占用的顶层 fn 名，用于避免重名冲突。
    let mut taken: std::collections::HashSet<String> = locals.keys().cloned().collect();
    for name in scan_use_modules(&tokens) {
        // 内置模块（symbiosis / std）无磁盘库，保持“语法接受、运行时忽略”，既不查 .ix 也不查 .ixlib。
        if is_builtin_module(&name) {
            continue;
        }
        // 源码库优先：同名 .ix 若含顶层可导出项或纯宏定义，直接注入并跳过 .ixlib 装载。
        if let Some((src_path, mut items, mut macros)) =
            load_source_library_items(&name, &options, verbose, &mut taken)?
        {
            if verbose {
                eprintln!("injex: 已装载源码库 '{}'（{}）", name, src_path.display());
            }
            if !items.is_empty() {
                // 记录本次实际注入的原函数名（包装函数带 `::` 前缀，不会与普通 fn 名冲突）。
                for item in &items {
                    if let Item::Fn(f) = item {
                        if !f.name.contains("::") {
                            taken.insert(f.name.clone());
                        }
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
        // 节 5：无更高优先级候选时，先修复失效/损坏缓存再走原装载顺序。
        maybe_rebuild_stale_cache(&name, &options, verbose);
        let lib = codegen::load_library(&name, &options).map_err(|e| AppError::Located {
            file: file.to_path_buf(),
            pos: injex_lexer::Position::new(1, 1),
            category: "IR 错误",
            message: e.to_string(),
        })?;
        if verbose {
            // 日志走 stderr，避免污染 `injex run` 的程序输出（stdout 供管道使用）。
            eprintln!("injex: {}", lib.describe());
        }
        for src in &lib.package.source_files {
            global_sources.push(format!("{}/{}", lib.package.name, src));
        }
        lib_names.insert(lib.package.name.clone());
        registry
            .add(lib)
            .map_err(|e| AppError::Plain(format!("{}", e)))?;
    }

    // local-wins：本地同名符号遮蔽库导出，只进 verbose/stderr 日志，不进错误流。
    if verbose {
        for (local, kind) in &locals {
            for lib in registry.libraries() {
                let qualified = format!("{}::{}", lib.package.name, local);
                if registry.resolve(&qualified).is_some() {
                    eprintln!(
                        "injex: 本地 {} {} 遮蔽了库 {}",
                        kind, local, qualified
                    );
                }
            }
        }
    }

    // 注册全局库文件表供双定位（file_id>=1 索引 global_sources，0=消费者主文件）。
    register_source_files(&global_sources);

    // 按库分组把每个库的宏 file_id 重映射到全局基址。
    let mut macro_defs: Vec<MacroDef> = Vec::new();
    let mut offset = 1u32;
    for lib in registry.libraries() {
        let base = offset;
        // global_sources 按库顺序连续 push（每库 source_files.len() 项），file_id 从 1 起。
        // 因此下一库的基址只累加 source_files.len()，不能额外 +1，否则第二个库起映射错位。
        offset += lib.package.source_files.len() as u32;
        for m in &lib.package.macros {
            macro_defs.push(exported_macro_to_def(m, base));
        }
    }

    macro_defs.extend(source_lib_macros);

    let program = IxParser::new(tokens.clone())
        .parse_program_with_macros_and_items(&macro_defs, &source_lib_items)
        .map_err(|e| AppError::from(e).with_file(file))?;

    // 跨库符号“仅解析校验”（方案 A + 消歧语法 lib::name）。
    // 源码库名不进 lib_names，这里的限定调用不会触发 .ixlib 符号检查。
    check_library_symbols(&tokens, &registry, &lib_names)?;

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
    if mode != BuildMode::Exe {
        let backend = match mode {
            BuildMode::Pkg => "WASM",
            BuildMode::Elf => "ELF",
            BuildMode::MachO => "Mach-O",
            BuildMode::Exe => unreachable!(),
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

/// `MacroDef -> ExportedMacro`（`build --lib` 用）：与 [`exported_macro_to_def`] 对称，
/// 把本地宏的原始 token 流与位置写入 `.ixlib`。单源文件库的 `file_id` 归零，
/// 不注入任何类型信息（ISSUE-4 强制架构约束）。
fn macro_def_to_exported(def: &MacroDef, lib_name: &str) -> ExportedMacro {
    let to_src = |p: &injex_parser::SourcePos| codegen::SrcPos {
        // 库源码自身的 file_id=0 指向唯一源文件；消费者装载时再重映射到全局基址。
        file_id: p.file_id,
        line: p.line,
        column: p.column,
    };
    ExportedMacro {
        name: format!("{}::{}", lib_name, def.name),
        pos: to_src(&def.src),
        rules: def
            .rules
            .iter()
            .map(|r| ExportedRule {
                pattern: r.pattern.clone(),
                template: r.template.clone(),
                pos: to_src(&r.src),
            })
            .collect(),
    }
}

/// `injex build --lib FILE`：把单个库源码打包为 `.ixlib`。
///
/// 宏停在展开前由 [`collect_macro_defs`] 收集（原始 token 流，绝不预展开）；
/// 顶层 `fn`/`struct`/`class` 名加库名前缀写入导出表；`macro_rules` 只进宏表，
/// 不重复计入 `exports.symbols`；`source_files` 用源文件名，`file_id=0` 指向它。
fn build_library_bytes(file: &Path) -> Result<(String, Vec<u8>, Vec<u8>), AppError> {
    ensure_file_exists(file)?;
    let source_bytes = std::fs::read(file)
        .map_err(|e| AppError::Plain(format!("读取文件 '{}' 失败: {}", file.display(), e)))?;
    let source = String::from_utf8(source_bytes.clone())
        .map_err(|_| AppError::Plain(format!("文件 '{}' 不是合法 UTF-8", file.display())))?;
    let tokens = Lexer::new(&source)
        .tokenize()
        .map_err(|e| AppError::from(e).with_file(file))?;

    let name = file
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(AppError::Plain(format!(
            "库名（源文件名）'{}' 非法：须为 ASCII 字母数字或下划线",
            name
        )));
    }
    // 内置模块为保留名：造出的 .ixlib 永远不会被 `use` 装载（装载侧无条件豁免），
    // 在构建期直接拒绝，杜绝“造出死库”。名单与装载侧共用 injex_ir::BUILTIN_MODULES。
    if is_builtin_module(&name) {
        return Err(AppError::Plain(format!(
            "库名 '{}' 是内置模块保留名，不能构建为 .ixlib（该模块的 API 由编译器/运行时直接提供）",
            name
        )));
    }
    // 内置 API 命名空间前缀（host/inject/net/mem）同为保留名：造出的库会与
    // host::list() 等宿主 API 路径调用冲突，符号校验豁免它们，构建侧也要堵住源头。
    if ir::is_builtin_api_namespace(&name) {
        return Err(AppError::Plain(format!(
            "库名 '{}' 是内置 API 命名空间保留名，不能构建为 .ixlib（host::/inject::/net::/mem:: 由运行时提供）",
            name
        )));
    }

    // 宏表：停在展开前，保留原始 token 流与库内位置。
    let defs = collect_macro_defs(&tokens).map_err(|e| AppError::from(e).with_file(file))?;
    let macros: Vec<ExportedMacro> = defs
        .iter()
        .map(|d| macro_def_to_exported(d, &name))
        .collect();

    // 其它导出符号：顶层 fn/struct/class（宏不重复计入 exports.symbols）。
    let exports: Vec<String> = local_symbols(&tokens)
        .iter()
        .filter(|(_, kind)| **kind != "macro")
        .map(|(sym, _)| format!("{}::{}", name, sym))
        .collect();

    let source_name = file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let source_files = vec![source_name];
    let macro_model = if macros.is_empty() {
        codegen::MacroModel::None
    } else {
        codegen::MacroModel::Full
    };
    let input = codegen::LibraryInput {
        name: &name,
        macro_model,
        macros: &macros,
        exports: &exports,
        defined_permissions: &[],
        exported_permissions: &[],
        source_files: &source_files,
    };
    let bytes = codegen::build_library(&input)
        .map_err(|e: CodegenError| AppError::Plain(format!("{}", e)))?;
    Ok((name, bytes, source_bytes))
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// `injex build --lib FILE`：写用户指定输出，并同步写入全局缓存。
/// 缓存写入失败只告警，不阻断构建（缓存永远不该成为故障源）。
fn build_library_file(file: &Path, output: Option<PathBuf>) -> Result<(), AppError> {
    let (name, bytes, source_bytes) = build_library_bytes(file)?;

    let out = output.unwrap_or_else(|| file.with_extension("ixlib"));
    if let Some(parent) = out.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                AppError::Plain(format!("创建输出目录 '{}' 失败: {}", parent.display(), e))
            })?;
        }
    }
    std::fs::write(&out, &bytes)
        .map_err(|e| AppError::Plain(format!("写入 '{}' 失败: {}", out.display(), e)))?;
    println!("injex: 已生成 {}", out.display());

    if let Some(root) = codegen::default_root() {
        match codegen::write_cache(
            &root,
            &name,
            file,
            &source_bytes,
            &bytes,
            codegen::compiler_version(),
            unix_seconds(),
        ) {
            Ok(dir) => eprintln!("injex: 已写入全局缓存 {}", dir.display()),
            Err(e) => eprintln!("injex: 警告: 写入全局缓存失败，已忽略: {}", e),
        }
    }
    Ok(())
}

/// 缓存失效时从记录里的源路径重建并覆盖；任何失败都只告警/静默跳过。
/// 存在 `--lib-path` 或当前目录候选时不介入，保持节 3 的优先级语义不变。
fn maybe_rebuild_stale_cache(name: &str, options: &LoadOptions, verbose: bool) {
    if codegen::has_pre_cache_candidate(name, options) {
        return;
    }
    let leaf = codegen::library_leaf_name(name);
    let root = match options.cache_dir.clone().or_else(codegen::default_root) {
        Some(root) => root,
        None => return,
    };
    let source = match codegen::inspect_cache(leaf, &root, codegen::compiler_version()).rebuild_source() {
        Some(p) => p.to_path_buf(),
        None => return,
    };
    if verbose {
        eprintln!("injex: 缓存 '{}' 已失效，正在从 {} 重建", name, source.display());
    }
    let (built_name, bytes, source_bytes) = match build_library_bytes(&source) {
        Ok(parts) => parts,
        Err(e) => {
            eprintln!("injex: 警告: 缓存重建失败，已忽略缓存: {}", e);
            return;
        }
    };
    if built_name != leaf {
        eprintln!(
            "injex: 警告: 缓存记录的源 '{}' 构建出库 '{}'（期望 '{}'），已忽略缓存",
            source.display(), built_name, leaf
        );
        return;
    }
    if let Err(e) = codegen::write_cache(
        &root,
        leaf,
        &source,
        &source_bytes,
        &bytes,
        codegen::compiler_version(),
        unix_seconds(),
    ) {
        eprintln!("injex: 警告: 重建缓存写入失败，已忽略缓存: {}", e);
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let lib_paths = cli.lib_paths;
    let verbose = cli.verbose;
    let no_typecheck = cli.no_typecheck;

    let result: Result<(), AppError> = match cli.command {
        Command::Build { file, mode, output, allow, target_os, lib } => {
            if lib {
                build_library_file(&file, output)
            } else {
                build_file(
                    &file,
                    mode.expect("--mode 在非 --lib 构建时由 clap 保证提供"),
                    output,
                    permissions_from(&allow),
                    target_os.to_target_os(),
                    &lib_paths,
                    verbose,
                )
            }
        }
        Command::Check { file } => check_file(&file, &lib_paths, verbose),
        Command::Transpile { input, output, lang } => transpile_source(&input, &output, lang),
        Command::Run { file, allow } => match run_file(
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

#[cfg(test)]
mod macro_def_tests {
    use super::*;

    /// 锁住 ExportedMacro→MacroDef 转换不丢位置（节 4 附加要求）。
    #[test]
    fn exported_macro_to_def_preserves_file_and_positions() {
        let m = ExportedMacro {
            name: "mylib::empty_vec".to_owned(),
            pos: codegen::SrcPos { file_id: 0, line: 3, column: 1 },
            rules: vec![codegen::ExportedRule {
                pattern: vec![],
                template: vec![],
                pos: codegen::SrcPos { file_id: 0, line: 4, column: 5 },
            }],
        };
        // 偏移 7：验证 file_id 既被保留又被正确重映射。
        let def = exported_macro_to_def(&m, 7);
        assert_eq!(def.src.file_id, 7);
        assert_eq!(def.src.line, 3);
        assert_eq!(def.src.column, 1);
        assert_eq!(def.rules[0].src.file_id, 7);
        assert_eq!(def.rules[0].src.line, 4);
        assert_eq!(def.rules[0].src.column, 5);
        assert_eq!(def.pos, injex_lexer::Position::new(3, 1));
    }

    /// 内置模块 symbiosis / std 不得被当作外部 .ixlib 装载（CI 回归锁）。
    #[test]
    fn symbiosis_is_builtin_but_unknown_names_are_not() {
        assert!(is_builtin_module("symbiosis"));
        assert!(is_builtin_module("std"));
        assert!(!is_builtin_module("mylib"));
        assert!(!is_builtin_module(""));
    }

    /// 内置 API 前缀（host::/inject::/net::/mem::）即使出现在 lib_names 里，
    /// 也不能被 check_library_symbols 误报为“库未导出符号”。
    /// 构造 lib_names 含 host 的场景，模拟将来 import 共享装载管道或手工放置冲突库。
    #[test]
    fn builtin_api_namespaces_are_exempt_from_symbol_check() {
        let src = "host::list(); inject::library(h); net::request(\"x\"); mem::read(h, 0, 1);";
        let tokens = Lexer::new(src).tokenize().expect("词法分析应成功");
        let registry = LibraryRegistry::new(std::iter::empty::<String>());
        let mut lib_names = std::collections::HashSet::new();
        for prefix in ir::BUILTIN_API_NAMESPACES {
            lib_names.insert((*prefix).to_owned());
        }
        let result = check_library_symbols(&tokens, &registry, &lib_names);
        assert!(result.is_ok(), "内置 API 前缀不应触发符号校验误报: {:?}", result);
    }

    /// 反例：非内置前缀的库符号仍照常校验，豁免没有误伤普通库。
    #[test]
    fn real_library_symbols_are_still_checked() {
        let src = "hostlib::missing();";
        let tokens = Lexer::new(src).tokenize().expect("词法分析应成功");
        let registry = LibraryRegistry::new(std::iter::empty::<String>());
        let lib_names: std::collections::HashSet<String> =
            ["hostlib".to_owned()].into_iter().collect();
        let err = check_library_symbols(&tokens, &registry, &lib_names).unwrap_err();
        assert!(
            format!("{:?}", err).contains("未导出符号"),
            "普通库缺失符号应报错: {:?}",
            err
        );
    }
}
