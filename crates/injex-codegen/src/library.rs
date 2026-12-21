//! `.ixlib` 装载层（库系统节 3）：搜索路径、版本校验、符号冲突检测、verbose 日志描述。
//!
//! 本节只负责把 `.ixlib` 从磁盘找到并读出为 [`LibraryPackage`]，不装载 `use` 到 IR、
//! 不把宏注册到展开器（节 4）、不写全局缓存（节 5）。架构约束（ISSUE-4）不变：
//! 宏以原始 token 流保存，类型由消费者上下文推断，本模块不预展开、不存类型。
//!
//! 搜索优先级：`--lib-path` > 当前目录 > 二进制相对 `libs/` > `~/.injex/cache/<name>-<version>/`。
//! 库名可为分层路径（如 `macro/math`）：文件路径保留层级，包名与缓存名取叶子段。
//! 全局缓存只读：目录不存在或为空时静默跳过，不报错（写入由节 5 提供）。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::{read_library, LibraryPackage, IXLIB_FORMAT_VERSION};

/// 库装载选项。
#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// `--lib-path` 显式路径（目录或直接的 `.ixlib` 文件），优先级最高。
    pub lib_paths: Vec<PathBuf>,
    /// 是否输出详细日志（由 CLI 决定是否打印）。
    pub verbose: bool,
    /// 当前目录锚点；`None` 表示进程当前目录。测试可注入以保证确定性。
    pub current_dir: Option<PathBuf>,
    /// 二进制相对 `libs/` 目录；发布包零配置 import 的第三搜索根。
    pub binary_libs_dir: Option<PathBuf>,
    /// 全局缓存根目录；`None` 表示 `~/.injex/cache`。测试可注入临时目录。
    pub cache_dir: Option<PathBuf>,
}

/// 已装载的一个库：包内容 + 实际命中的路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedLibrary {
    pub package: LibraryPackage,
    /// 实际命中的 `.ixlib` 文件完整路径。
    pub source: PathBuf,
}

impl LoadedLibrary {
    /// verbose 日志描述：`库名 + 版本 + 来源路径`。
    pub fn describe(&self) -> String {
        format!(
            "已装载库 '{}'（格式版本 {}，来源 {}）",
            self.package.name,
            self.package.format_version,
            self.source.display()
        )
    }
}

/// 库装载错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryLoadError {
    /// 未找到库；`searched` 为实际搜索过的完整路径清单。
    NotFound {
        name: String,
        searched: Vec<PathBuf>,
    },
    /// `.ixlib` 格式版本与当前编译器要求不兼容；带上双方版本号。
    VersionIncompatible {
        name: String,
        library: String,
        requested: String,
    },
    /// 命中文件但读取/解析失败。
    ReadFailed {
        name: String,
        path: PathBuf,
        reason: String,
    },
    /// 清单里的库名与 `use` 请求名不一致。
    NameMismatch {
        requested: String,
        found: String,
        path: PathBuf,
    },
    /// 两个库导出了同名符号（方案 A：直接报错，附双方库名 + 路径 + 库内文件位置）。
    /// 详情装箱以控制 `Result` 的 `Err` 变体大小（`clippy::result_large_err`）。
    SymbolConflict(Box<SymbolConflictInfo>),
    /// 其它格式/参数错误。
    Format(String),
}

/// 同名符号冲突的结构化详情（见 [`LibraryLoadError::SymbolConflict`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolConflictInfo {
    /// 冲突的限定符号名。
    pub symbol: String,
    /// 第一个库名。
    pub first: String,
    /// 第一个库的 `.ixlib` 完整路径。
    pub first_path: PathBuf,
    /// 符号在第一个库内的文件位置（宏取 `SrcPos`；普通符号格式未记录定义行）。
    pub first_location: String,
    /// 第二个库名。
    pub second: String,
    /// 第二个库的 `.ixlib` 完整路径。
    pub second_path: PathBuf,
    /// 符号在第二个库内的文件位置。
    pub second_location: String,
}

impl std::fmt::Display for LibraryLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LibraryLoadError::NotFound { name, searched } => {
                writeln!(f, "库 '{}' 未找到；已搜索以下路径：", name)?;
                for path in searched {
                    writeln!(f, "  - {}", path.display())?;
                }
                Ok(())
            }
            LibraryLoadError::VersionIncompatible {
                name,
                library,
                requested,
            } => write!(
                f,
                "库 '{}' 格式版本不兼容：库版本={}，请求版本={}",
                name, library, requested
            ),
            LibraryLoadError::ReadFailed {
                name,
                path,
                reason,
            } => write!(
                f,
                "库 '{}' 读取 '{}' 失败：{}",
                name,
                path.display(),
                reason
            ),
            LibraryLoadError::NameMismatch {
                requested,
                found,
                path,
            } => write!(
                f,
                "库名不匹配：请求 '{}'，但 '{}' 声明为 '{}'",
                requested,
                path.display(),
                found
            ),
            LibraryLoadError::SymbolConflict(info) => {
                // 消歧提示：用 `库名::未限定名`（lib::name）分别引用两个库的符号。
                let leaf = info.symbol.rsplit("::").next().unwrap_or(&info.symbol);
                write!(
                    f,
                    "符号冲突：'{}' 同时由库 '{}'（{}，位置 {}）与库 '{}'（{}，位置 {}）导出；\
                     请用限定名 `{}::{}` 或 `{}::{}` 消歧",
                    info.symbol,
                    info.first,
                    info.first_path.display(),
                    info.first_location,
                    info.second,
                    info.second_path.display(),
                    info.second_location,
                    info.first,
                    leaf,
                    info.second,
                    leaf
                )
            }
            LibraryLoadError::Format(msg) => write!(f, "库格式错误：{}", msg),
        }
    }
}

impl std::error::Error for LibraryLoadError {}

fn cache_root(options: &LoadOptions) -> Option<PathBuf> {
    options.cache_dir.clone().or_else(crate::cache::default_root)
}

/// 分层库名的叶子段：包内名与缓存名都使用它，文件路径保留完整层级。
pub fn library_leaf_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// 校验分层库名：只允许 `/` 分段，每段为 ASCII 字母数字或下划线。
/// 拒绝绝对路径、空段、`.`/`..` 与反斜杠，避免路径穿越。
pub fn validate_library_name(name: &str) -> Result<(), LibraryLoadError> {
    let invalid = || LibraryLoadError::Format(format!("非法库名 '{}'", name));
    if name.is_empty()
        || name.contains('\\')
        || Path::new(name).is_absolute()
        || name.contains(':')
    {
        return Err(invalid());
    }
    let segments: Vec<&str> = name.split('/').collect();
    if segments.iter().any(|s| {
        s.is_empty()
            || *s == "."
            || *s == ".."
            || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }) {
        return Err(invalid());
    }
    Ok(())
}

/// 分层库名对应的 `.ixlib` 相对路径（保留层级）。
fn library_file(name: &str) -> String {
    format!("{}.ixlib", name)
}

/// 是否存在优先级高于全局缓存的候选（显式 `--lib-path` 或当前源文件目录）。
/// CLI 只在返回 `false` 时才考虑对失效缓存做自动重建，避免污染用户显式指定的库来源。
pub fn has_pre_cache_candidate(name: &str, options: &LoadOptions) -> bool {
    if validate_library_name(name).is_err() {
        return false;
    }
    let file = library_file(name);
    for p in &options.lib_paths {
        let hit = if p.extension().and_then(|e| e.to_str()) == Some("ixlib") {
            p.file_name().map(|n| n == std::ffi::OsStr::new(&file)).unwrap_or(false)
        } else {
            p.join(&file).is_file()
        };
        if hit {
            return true;
        }
    }
    let current = options
        .current_dir
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    if current.join(&file).is_file() {
        return true;
    }
    if let Some(binary_libs) = &options.binary_libs_dir {
        if binary_libs.join(&file).is_file() {
            return true;
        }
    }
    false
}

/// 按优先级生成候选路径：`--lib-path` > 当前目录 > 全局缓存。
/// 缓存目录不存在或无匹配时静默跳过（不产生候选），不报错。
fn search_candidates(name: &str, options: &LoadOptions) -> Vec<PathBuf> {
    let file = library_file(name);
    let mut out: Vec<PathBuf> = Vec::new();

    for p in &options.lib_paths {
        if p.extension().and_then(|e| e.to_str()) == Some("ixlib") {
            out.push(p.clone());
        } else {
            out.push(p.join(&file));
        }
    }

    let current = options
        .current_dir
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    out.push(current.join(&file));

    // 发布包零配置入口：编译器同级的 libs/ 作为第三搜索根。
    if let Some(binary_libs) = &options.binary_libs_dir {
        out.push(binary_libs.join(&file));
    }

    // 节 5：缓存候选只纳入通过新鲜度校验的目录。缓存名取叶子段，
    // 避免分层库名把缓存目录拆成子目录。
    let leaf = library_leaf_name(name);
    let cache_file = format!("{}.ixlib", leaf);
    if let Some(root) = cache_root(options) {
        for dir in crate::cache::fresh_dirs(leaf, &root) {
            out.push(dir.join(&cache_file));
        }
    }

    out
}

/// 装载单个库。命中第一个存在的文件即停止；版本/名字错误直接返回，不静默回退。
pub fn load_library(name: &str, options: &LoadOptions) -> Result<LoadedLibrary, LibraryLoadError> {
    validate_library_name(name)?;

    let candidates = search_candidates(name, options);
    for path in &candidates {
        if !path.is_file() {
            continue;
        }
        let bytes = std::fs::read(path).map_err(|e| LibraryLoadError::ReadFailed {
            name: name.to_owned(),
            path: path.clone(),
            reason: e.to_string(),
        })?;
        let package = read_library(&bytes).map_err(|e| LibraryLoadError::ReadFailed {
            name: name.to_owned(),
            path: path.clone(),
            reason: e.message,
        })?;
        if package.name != library_leaf_name(name) {
            return Err(LibraryLoadError::NameMismatch {
                requested: name.to_owned(),
                found: package.name.clone(),
                path: path.clone(),
            });
        }
        if package.format_version != IXLIB_FORMAT_VERSION {
            return Err(LibraryLoadError::VersionIncompatible {
                name: name.to_owned(),
                library: package.format_version,
                requested: IXLIB_FORMAT_VERSION.to_owned(),
            });
        }
        return Ok(LoadedLibrary {
            package,
            source: path.clone(),
        });
    }

    Err(LibraryLoadError::NotFound {
        name: name.to_owned(),
        searched: candidates,
    })
}

/// 库内符号的可读位置（供冲突错误双定位）：
/// - 宏：`SrcPos.file_id` 映射到 `source_files`，输出 `路径:行:列`；
/// - 普通导出符号：格式未记录定义行，标注“导出表项（该符号类型）”并给出库路径。
fn symbol_location(lib: &LoadedLibrary, symbol: &str) -> String {
    for m in &lib.package.macros {
        if m.name == symbol {
            let p = m.pos;
            return lib
                .package
                .source_files
                .get(p.file_id as usize)
                .map(|src| format!("{}:{}:{}", src, p.line, p.column))
                .unwrap_or_else(|| {
                    format!("<file_id {}>:{}:{}", p.file_id, p.line, p.column)
                });
        }
    }
    "导出表项（格式未记录符号定义行）".to_owned()
}

/// 已装载库的符号表：登记导出符号并检测冲突，本地符号优先遮蔽库符号。
#[derive(Debug, Clone, Default)]
pub struct LibraryRegistry {
    libraries: Vec<LoadedLibrary>,
    symbols: HashMap<String, String>,
    local_symbols: HashSet<String>,
}

impl LibraryRegistry {
    /// 以本地已定义的符号集合构造注册表；这些符号优先于任何库导出。
    pub fn new(local_symbols: impl IntoIterator<Item = String>) -> Self {
        Self {
            libraries: Vec::new(),
            symbols: HashMap::new(),
            local_symbols: local_symbols.into_iter().collect(),
        }
    }

    /// 装载一个库并登记其导出符号。
    pub fn add(&mut self, lib: LoadedLibrary) -> Result<(), LibraryLoadError> {
        let owner = lib.package.name.clone();
        let mut symbols: Vec<String> = lib.package.exports.clone();
        symbols.extend(lib.package.macros.iter().map(|m| m.name.clone()));
        for symbol in symbols {
            if self.local_symbols.contains(&symbol) {
                continue;
            }
            if let Some(prev) = self.symbols.get(&symbol) {
                if prev != &owner {
                    let first_lib = self.libraries.iter().find(|l| &l.package.name == prev);
                    // 先在 symbol 仍可用时算好两边位置，避免在结构体字面量里借用已 move 的值。
                    let first_path = first_lib.map(|l| l.source.clone()).unwrap_or_default();
                    let first_location = first_lib
                        .map(|l| symbol_location(l, &symbol))
                        .unwrap_or_default();
                    let second_path = lib.source.clone();
                    let second_location = symbol_location(&lib, &symbol);
                    return Err(LibraryLoadError::SymbolConflict(Box::new(
                        SymbolConflictInfo {
                            symbol,
                            first: prev.clone(),
                            first_path,
                            first_location,
                            second: owner,
                            second_path,
                            second_location,
                        },
                    )));
                }
                continue;
            }
            self.symbols.insert(symbol, owner.clone());
        }
        self.libraries.push(lib);
        Ok(())
    }

    /// 解析符号来源库名；本地符号返回 `None`（由本地定义直接满足）。
    pub fn resolve(&self, symbol: &str) -> Option<&str> {
        if self.local_symbols.contains(symbol) {
            return None;
        }
        self.symbols.get(symbol).map(|s| s.as_str())
    }

    /// 是否为本地符号（本地优先，遮蔽库符号）。
    pub fn is_local(&self, symbol: &str) -> bool {
        self.local_symbols.contains(symbol)
    }

    /// 已装载的库（按装载顺序）。
    pub fn libraries(&self) -> &[LoadedLibrary] {
        &self.libraries
    }

    /// 汇总所有库的导出宏（供节 4 注册到消费者展开器；本阶段不展开）。
    pub fn exported_macros(&self) -> Vec<crate::ExportedMacro> {
        let mut out = Vec::new();
        for lib in &self.libraries {
            out.extend(lib.package.macros.iter().cloned());
        }
        out
    }
}

/// 测试辅助：判断路径是否看起来像缓存目录（供文档与调试使用）。
pub fn is_cache_layout(path: &Path) -> bool {
    path.components().any(|c| c.as_os_str() == "cache")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        build_library, ExportedMacro, ExportedRule, LibraryInput, MacroModel, SrcPos,
    };
    use injex_lexer::{Position, Token, TokenKind};
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "injex-lib-s3-{}-{}-{}",
            tag,
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        base
    }

    fn write_lib(dir: &Path, name: &str, symbols: &[String], macros: &[ExportedMacro]) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let defined: Vec<String> = Vec::new();
        let input = LibraryInput {
            name,
            macro_model: if macros.is_empty() {
                MacroModel::None
            } else {
                MacroModel::Full
            },
            macros,
            exports: symbols,
            defined_permissions: &defined,
            exported_permissions: &defined,
            source_files: &["src/lib.ix".to_owned()],
        };
        let bytes = build_library(&input).unwrap();
        let path = dir.join(format!("{}.ixlib", name));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn macro_def(name: &str) -> ExportedMacro {
        ExportedMacro {
            name: name.to_owned(),
            pos: SrcPos::new(0, Position::new(1, 1)),
            rules: vec![ExportedRule {
                pos: SrcPos::new(0, Position::new(2, 1)),
                pattern: vec![Token {
                    kind: TokenKind::LParen,
                    pos: Position::new(2, 10),
                }],
                template: vec![Token {
                    kind: TokenKind::LBracket,
                    pos: Position::new(2, 20),
                }],
            }],
        }
    }

    #[test]
    fn search_priority_explicit_then_current_then_cache() {
        let root = temp_root("priority");
        let explicit = root.join("explicit");
        let current = root.join("current");
        let cache = root.join("cache");
        write_lib(&explicit, "mylib", &[], &[]);
        write_lib(&current, "mylib", &[], &[]);
        // 节 5：缓存目录必须带合法 record.toml 才会进入候选；用真实写入 API 构造。
        let cache_lib = cache.join(format!("mylib-{}", crate::CACHE_DIR_VERSION));
        let cache_src = root.join("mylib.ix");
        let cache_source = b"fn helper() -> i32 { return 1; }\n";
        std::fs::write(&cache_src, cache_source).unwrap();
        let bytes = std::fs::read(write_lib(&root.join("libbytes"), "mylib", &[], &[])).unwrap();
        crate::cache::write_cache(
            &cache,
            "mylib",
            &cache_src,
            cache_source,
            &bytes,
            crate::cache::compiler_version(),
            0,
        )
        .unwrap();

        let opts = LoadOptions {
            lib_paths: vec![explicit.clone()],
            current_dir: Some(current.clone()),
            cache_dir: Some(cache.clone()),
            ..Default::default()
        };
        let loaded = load_library("mylib", &opts).unwrap();
        assert_eq!(loaded.source, explicit.join("mylib.ixlib"));

        let opts2 = LoadOptions {
            current_dir: Some(current.clone()),
            cache_dir: Some(cache.clone()),
            ..Default::default()
        };
        let loaded2 = load_library("mylib", &opts2).unwrap();
        assert_eq!(loaded2.source, current.join("mylib.ixlib"));

        let opts3 = LoadOptions {
            current_dir: Some(root.join("empty")),
            cache_dir: Some(cache.clone()),
            ..Default::default()
        };
        let loaded3 = load_library("mylib", &opts3).unwrap();
        assert_eq!(loaded3.source, cache_lib.join("mylib.ixlib"));
    }

    #[test]
    fn hierarchical_name_uses_binary_libs_and_leaf_package() {
        let root = temp_root("hierarchy");
        let binary_libs = root.join("compiler").join("libs");
        let macro_dir = binary_libs.join("macro");
        write_lib(&macro_dir, "math", &[], &[]);
        let opts = LoadOptions {
            current_dir: Some(root.join("empty")),
            binary_libs_dir: Some(binary_libs.clone()),
            cache_dir: Some(root.join("cache")),
            ..Default::default()
        };
        let loaded = load_library("macro/math", &opts).unwrap();
        assert_eq!(loaded.source, macro_dir.join("math.ixlib"));
        assert_eq!(loaded.package.name, "math");
    }

    #[test]
    fn invalid_library_names_are_rejected() {
        for bad in ["", "../evil", "/abs", "macro//math", "macro/../evil", "a\\b", "C:/x"] {
            assert!(
                validate_library_name(bad).is_err(),
                "应拒绝非法库名 '{}'",
                bad
            );
        }
        assert!(validate_library_name("macro/math").is_ok());
        assert!(validate_library_name("sort").is_ok());
    }

    #[test]
    fn missing_cache_is_silently_skipped() {
        let root = temp_root("missing_cache");
        let opts = LoadOptions {
            current_dir: Some(root.join("nope")),
            cache_dir: Some(root.join("no-cache-dir")),
            ..Default::default()
        };
        let err = load_library("ghost", &opts).unwrap_err();
        match err {
            LibraryLoadError::NotFound { name, searched } => {
                assert_eq!(name, "ghost");
                assert!(searched.iter().all(|p| !p.to_string_lossy().contains("no-cache-dir/missing")));
            }
            other => panic!("期望 NotFound，得到 {:?}", other),
        }
    }

    #[test]
    fn not_found_error_lists_all_searched_paths() {
        let root = temp_root("notfound");
        let opts = LoadOptions {
            lib_paths: vec![root.join("p1"), root.join("p2")],
            current_dir: Some(root.join("cwd")),
            cache_dir: Some(root.join("cache")),
            ..Default::default()
        };
        let err = load_library("absent", &opts).unwrap_err();
        let text = format!("{}", err);
        assert!(text.contains("已搜索以下路径"), "{}", text);
        match err {
            LibraryLoadError::NotFound { searched, .. } => {
                assert_eq!(searched.len(), 3);
                assert_eq!(searched[0], root.join("p1").join("absent.ixlib"));
                assert_eq!(searched[1], root.join("p2").join("absent.ixlib"));
                assert_eq!(searched[2], root.join("cwd").join("absent.ixlib"));
            }
            other => panic!("期望 NotFound，得到 {:?}", other),
        }
    }

    #[test]
    fn version_incompatible_error_carries_both_versions() {
        // 用节 2 的格式工具构造一个“库版本”与请求版本相同的包，随后通过篡改
        // manifest 的版本字段重新打包（只改 TOML 文本，不手改二进制），验证装载层
        // 的版本校验与双方版本号报错。
        let root = temp_root("version");
        let dir = root.join("lib");
        let path = write_lib(&dir, "mylib", &[], &[]);
        let bytes = std::fs::read(&path).unwrap();

        // 解出所有条目，仅替换 manifest 的版本文本后用 zip 工具重打包，
        // 保留 macros.bin / sources.toml（不手改二进制字节）。
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        let names: Vec<String> = (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().to_owned())
            .collect();
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        for name in &names {
            let mut buf = Vec::new();
            use std::io::Read;
            archive.by_name(name).unwrap().read_to_end(&mut buf).unwrap();
            entries.push((name.clone(), buf));
        }
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut cursor);
            for (name, data) in entries {
                let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated);
                let payload = if name == "manifest.toml" {
                    let text = String::from_utf8(data).unwrap();
                    assert!(text.contains("version = \"0.1\""));
                    text.replace("version = \"0.1\"", "version = \"9.9\"").into_bytes()
                } else {
                    data
                };
                zip.start_file(name, options).unwrap();
                use std::io::Write;
                zip.write_all(&payload).unwrap();
            }
            zip.finish().unwrap();
        }
        std::fs::write(&path, cursor.into_inner()).unwrap();

        let opts = LoadOptions {
            current_dir: Some(dir.clone()),
            ..Default::default()
        };
        let err = load_library("mylib", &opts).unwrap_err();
        match err {
            LibraryLoadError::VersionIncompatible {
                library,
                requested,
                ..
            } => {
                assert_eq!(library, "9.9");
                assert_eq!(requested, IXLIB_FORMAT_VERSION);
                let text = format!("{}", LibraryLoadError::VersionIncompatible {
                    name: "mylib".to_owned(),
                    library: library.clone(),
                    requested: requested.clone(),
                });
                assert!(text.contains("9.9") && text.contains("0.1"), "{}", text);
            }
            other => panic!("期望 VersionIncompatible，得到 {:?}", other),
        }
    }

    #[test]
    fn describe_contains_name_version_and_source() {
        let root = temp_root("describe");
        let dir = root.join("lib");
        let path = write_lib(&dir, "mylib", &[], &[]);
        let opts = LoadOptions {
            current_dir: Some(dir),
            ..Default::default()
        };
        let loaded = load_library("mylib", &opts).unwrap();
        let text = loaded.describe();
        assert!(text.contains("mylib"), "{}", text);
        assert!(text.contains("0.1"), "{}", text);
        assert!(text.contains(path.to_string_lossy().as_ref()), "{}", text);
    }

    #[test]
    fn local_symbol_wins_over_library_without_error() {
        let mut reg = LibraryRegistry::new(["mylib::helper".to_owned()]);
        let lib = LoadedLibrary {
            package: crate::LibraryPackage {
                name: "mylib".to_owned(),
                macro_model: MacroModel::None,
                macros: vec![],
                exports: vec!["mylib::helper".to_owned()],
                source_files: vec![],
                macro_hash: "0".repeat(16),
                format_version: IXLIB_FORMAT_VERSION.to_owned(),
            },
            source: PathBuf::from("mylib.ixlib"),
        };
        reg.add(lib).unwrap();
        assert!(reg.is_local("mylib::helper"));
        assert_eq!(reg.resolve("mylib::helper"), None);
    }

    #[test]
    fn two_libraries_exporting_same_symbol_conflict() {
        let mut reg = LibraryRegistry::new([]);
        let make = |name: &str, symbol: &str| LoadedLibrary {
            package: crate::LibraryPackage {
                name: name.to_owned(),
                macro_model: MacroModel::None,
                macros: vec![],
                exports: vec![symbol.to_owned()],
                source_files: vec![],
                macro_hash: "0".repeat(16),
                format_version: IXLIB_FORMAT_VERSION.to_owned(),
            },
            source: PathBuf::from(format!("{}.ixlib", name)),
        };
        reg.add(make("alpha", "shared::thing")).unwrap();
        let err = reg.add(make("beta", "shared::thing")).unwrap_err();
        // 错误文本须含双方库名 + 路径 + 文件位置 + `lib::name` 消歧提示。
        let text = format!("{}", err);
        assert!(text.contains("alpha") && text.contains("beta"), "{}", text);
        assert!(text.contains("alpha.ixlib") && text.contains("beta.ixlib"), "{}", text);
        assert!(text.contains("alpha::thing") && text.contains("beta::thing"), "{}", text);
        match err {
            LibraryLoadError::SymbolConflict(info) => {
                assert_eq!(info.symbol, "shared::thing");
                assert_eq!(info.first, "alpha");
                assert_eq!(info.second, "beta");
                assert_eq!(info.first_path, PathBuf::from("alpha.ixlib"));
                assert_eq!(info.second_path, PathBuf::from("beta.ixlib"));
            }
            other => panic!("期望 SymbolConflict，得到 {:?}", other),
        }
    }

    #[test]
    fn macro_conflict_error_carries_both_file_locations() {
        let mut reg = LibraryRegistry::new([]);
        let make = |name: &str, src_file: &str| LoadedLibrary {
            package: crate::LibraryPackage {
                name: name.to_owned(),
                macro_model: MacroModel::Full,
                macros: vec![ExportedMacro {
                    name: "shared::thing".to_owned(),
                    pos: SrcPos::new(0, Position::new(7, 3)),
                    rules: vec![],
                }],
                exports: vec![],
                source_files: vec![src_file.to_owned()],
                macro_hash: "0".repeat(16),
                format_version: IXLIB_FORMAT_VERSION.to_owned(),
            },
            source: PathBuf::from(format!("{}.ixlib", name)),
        };
        reg.add(make("alpha", "alpha-src.ix")).unwrap();
        let err = reg.add(make("beta", "beta-src.ix")).unwrap_err();
        let text = format!("{}", err);
        assert!(text.contains("alpha-src.ix:7:3"), "{}", text);
        assert!(text.contains("beta-src.ix:7:3"), "{}", text);
    }

    #[test]
    fn registry_collects_exported_macros() {
        let mut reg = LibraryRegistry::new([]);
        let lib = LoadedLibrary {
            package: crate::LibraryPackage {
                name: "mylib".to_owned(),
                macro_model: MacroModel::Full,
                macros: vec![macro_def("mylib::empty_vec")],
                exports: vec![],
                source_files: vec![],
                macro_hash: "0".repeat(16),
                format_version: IXLIB_FORMAT_VERSION.to_owned(),
            },
            source: PathBuf::from("mylib.ixlib"),
        };
        reg.add(lib).unwrap();
        let macros = reg.exported_macros();
        assert_eq!(macros.len(), 1);
        assert_eq!(macros[0].name, "mylib::empty_vec");
    }
}
