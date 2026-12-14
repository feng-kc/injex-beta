//! 全局 `.ixlib` 缓存的记录、新鲜度判定与原子写入（库系统节 5）。
//!
//! 布局：`~/.injex/cache/<name>-<version>/{<name>.ixlib, record.toml}`。
//! `<version>` 取 `.ixlib` 格式版本（`IXLIB_FORMAT_VERSION`，当前 `0.1`），跨编译器补丁稳定；
//! 编译器升级由记录里的 `injex_version` 判定失效并原地覆盖，不会每升一级产生新目录。
//!
//! **缓存永远不该成为故障源**：本模块的所有读取路径都返回 [`CacheState`]，
//! 任何异常（记录损坏、目录名异常、`.ixlib` 半写、源缺失、版本不符）都只记作 [`CacheState::Stale`]
//! 或 [`CacheState::Absent`]，绝不向调用方抛错。写入路径的 [`CacheError`] 由调用方
//! （CLI）降级为告警，不阻断构建。
//!
//! 写入用「临时文件 + `rename`」提交：先替换 `.ixlib`，最后替换 `record.toml`
//! （record 是提交点），读取端只认最终文件名，天然不会读到半写态。

use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{read_library, LibraryPackage, IXLIB_FORMAT_VERSION};

/// 缓存记录文件名（与 `<name>.ixlib` 同目录）。
pub const CACHE_RECORD_NAME: &str = "record.toml";
/// 缓存目录的版本段，取 `.ixlib` 格式版本。
pub const CACHE_DIR_VERSION: &str = IXLIB_FORMAT_VERSION;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 缓存写入错误。**只在写入路径出现**，调用方必须降级为告警而非致命错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheError {
    pub message: String,
}

impl fmt::Display for CacheError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "缓存写入错误: {}", self.message)
    }
}

impl std::error::Error for CacheError {}

fn err(msg: impl Into<String>) -> CacheError {
    CacheError { message: msg.into() }
}

/// 构建该缓存的编译器版本。写端与读端共用，避免两边 `CARGO_PKG_VERSION` 来源不一致。
pub fn compiler_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// 默认缓存根目录：`~/.injex/cache`（Windows 取 `USERPROFILE`）。
pub fn default_root() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .map(|h| h.join(".injex").join("cache"))
}

/// 缓存目录：`root/<name>-<version>`。
pub fn cache_dir(root: &Path, name: &str, version: &str) -> Result<PathBuf, CacheError> {
    if !valid_name(name) {
        return Err(err(format!("非法库名 '{}'", name)));
    }
    if !valid_version(version) {
        return Err(err(format!("非法缓存版本 '{}'", version)));
    }
    Ok(root.join(format!("{}-{}", name, version)))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn valid_version(version: &str) -> bool {
    !version.is_empty()
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

/// 源码摘要（FNV-1a 64，16 位小写 hex）。与 `.ixlib` 宏表 hash 同族但独立，
/// 不复用 `macro_table_hash`，避免节 2 的摘要语义被节 5 改动。
pub fn source_hash(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in bytes {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

/// 缓存记录：源码摘要 + 构建时间 + 编译器版本 + 格式版本，任一关键字段不符即失效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheRecord {
    pub lib_name: String,
    pub lib_version: String,
    /// 产出该缓存的源文件路径；失效重建时据此重新构建。
    pub source_path: PathBuf,
    pub source_hash: String,
    /// Unix 秒。
    pub built_at: u64,
    pub injex_version: String,
    pub ixlib_format_version: String,
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn unescape(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next()? {
            '\\' => out.push('\\'),
            '"' => out.push('"'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            _ => return None,
        }
    }
    Some(out)
}

impl CacheRecord {
    fn to_text(&self) -> String {
        format!(
            "[cache]\n\
             lib_name = \"{}\"\n\
             lib_version = \"{}\"\n\
             source_path = \"{}\"\n\
             source_hash = \"{}\"\n\
             built_at = {}\n\
             injex_version = \"{}\"\n\
             ixlib_format_version = \"{}\"\n",
            escape(&self.lib_name),
            escape(&self.lib_version),
            escape(&self.source_path.to_string_lossy()),
            escape(&self.source_hash),
            self.built_at,
            escape(&self.injex_version),
            escape(&self.ixlib_format_version),
        )
    }

    fn parse(text: &str) -> Option<Self> {
        let field = |key: &str| -> Option<String> {
            for line in text.lines() {
                let line = line.trim();
                let (k, v) = match line.split_once('=') {
                    Some(kv) => kv,
                    None => continue,
                };
                if k.trim() != key {
                    continue;
                }
                let v = v.trim();
                // 字符串字段带引号需反转义；built_at 是裸数字。
                return if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
                    unescape(&v[1..v.len() - 1])
                } else {
                    Some(v.to_owned())
                };
            }
            None
        };
        Some(Self {
            lib_name: field("lib_name")?,
            lib_version: field("lib_version")?,
            source_path: PathBuf::from(field("source_path")?),
            source_hash: field("source_hash")?,
            built_at: field("built_at")?.parse().ok()?,
            injex_version: field("injex_version")?,
            ixlib_format_version: field("ixlib_format_version")?,
        })
    }
}

/// 缓存失效原因（仅用于 verbose 日志与测试断言，不进错误流）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheStaleReason {
    MissingRecord,
    CorruptRecord,
    NameMismatch,
    VersionMismatch,
    CompilerUpgrade,
    FormatUpgrade,
    SourceMissing,
    SourceChanged,
    CorruptArchive,
}

/// 缓存查询结果。读取路径永不出错，异常一律归为 `Stale` / `Absent`。
#[derive(Debug, Clone)]
pub enum CacheState {
    /// 没有该库的任何缓存目录。
    Absent,
    /// 记录、源码摘要、版本与 `.ixlib` 全部通过校验，可直接使用。
    Fresh {
        dir: PathBuf,
        record: Box<CacheRecord>,
        package: Box<LibraryPackage>,
    },
    /// 缓存存在但不可用；`source_path` 保留时可自动重建。
    Stale {
        dir: PathBuf,
        reason: CacheStaleReason,
        source_path: Option<PathBuf>,
    },
}

impl CacheState {
    /// 是否可用于重建（记录尚存且带有效名字）。
    pub fn rebuild_source(&self) -> Option<&Path> {
        match self {
            CacheState::Stale { source_path: Some(p), .. } => Some(p),
            _ => None,
        }
    }
}

/// 枚举 `root` 下名字形如 `<name>-*` 的目录，排序保证确定性。
fn candidate_dirs(name: &str, root: &Path) -> Vec<PathBuf> {
    if !valid_name(name) {
        return Vec::new();
    }
    let prefix = format!("{}-", name);
    let mut dirs: Vec<PathBuf> = match fs::read_dir(root) {
        Ok(entries) => entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
            .map(|e| e.path())
            .collect(),
        Err(_) => Vec::new(),
    };
    dirs.sort();
    dirs
}

fn stale(dir: &Path, reason: CacheStaleReason, record: Option<&CacheRecord>) -> CacheState {
    CacheState::Stale {
        dir: dir.to_path_buf(),
        reason,
        source_path: record.map(|r| r.source_path.clone()),
    }
}

/// 检查单个缓存目录；任何异常都返回 `Stale`，不抛错。
fn inspect_dir(name: &str, dir: &Path, injex_version: &str) -> CacheState {
    let record_bytes = match fs::read(dir.join(CACHE_RECORD_NAME)) {
        Ok(b) => b,
        Err(_) => return stale(dir, CacheStaleReason::MissingRecord, None),
    };
    let text = match String::from_utf8(record_bytes) {
        Ok(t) => t,
        Err(_) => return stale(dir, CacheStaleReason::CorruptRecord, None),
    };
    let record = match CacheRecord::parse(&text) {
        Some(r) => r,
        None => return stale(dir, CacheStaleReason::CorruptRecord, None),
    };
    if record.lib_name != name {
        return stale(dir, CacheStaleReason::NameMismatch, Some(&record));
    }
    if record.lib_version != CACHE_DIR_VERSION {
        return stale(dir, CacheStaleReason::VersionMismatch, Some(&record));
    }
    if record.ixlib_format_version != IXLIB_FORMAT_VERSION {
        return stale(dir, CacheStaleReason::FormatUpgrade, Some(&record));
    }
    if record.injex_version != injex_version {
        return stale(dir, CacheStaleReason::CompilerUpgrade, Some(&record));
    }
    if !valid_name(&record.lib_name) || record.source_hash.len() != 16 {
        return stale(dir, CacheStaleReason::CorruptRecord, Some(&record));
    }

    let source_bytes = match fs::read(&record.source_path) {
        Ok(b) => b,
        Err(_) => return stale(dir, CacheStaleReason::SourceMissing, Some(&record)),
    };
    if source_hash(&source_bytes) != record.source_hash {
        return stale(dir, CacheStaleReason::SourceChanged, Some(&record));
    }

    let lib_name = format!("{}.ixlib", name);
    let bytes = match fs::read(dir.join(&lib_name)) {
        Ok(b) => b,
        Err(_) => return stale(dir, CacheStaleReason::CorruptArchive, Some(&record)),
    };
    let package = match read_library(&bytes) {
        Ok(p) => p,
        Err(_) => return stale(dir, CacheStaleReason::CorruptArchive, Some(&record)),
    };
    if package.name != name {
        return stale(dir, CacheStaleReason::CorruptArchive, Some(&record));
    }
    CacheState::Fresh {
        dir: dir.to_path_buf(),
        record: Box::new(record),
        package: Box::new(package),
    }
}

/// 查询缓存：任一目录新鲜即返回 `Fresh`；否则保留一个可重建的 `Stale`。
pub fn inspect(name: &str, root: &Path, injex_version: &str) -> CacheState {
    let mut first_stale: Option<CacheState> = None;
    for dir in candidate_dirs(name, root) {
        let state = inspect_dir(name, &dir, injex_version);
        match &state {
            CacheState::Fresh { .. } => return state,
            CacheState::Stale { .. } => {
                // 保留首个失效状态（即便无 source_path），便于 verbose 说明与测试断言；
                // CLI 仅在 rebuild_source() 有值时才动作，因此不会误触发重建。
                if first_stale.is_none() {
                    first_stale = Some(state);
                }
            }
            CacheState::Absent => {}
        }
    }
    first_stale.unwrap_or(CacheState::Absent)
}

/// 只返回新鲜的缓存目录，供装载层生成候选路径。损坏/过期目录被静默忽略。
pub fn fresh_dirs(name: &str, root: &Path) -> Vec<PathBuf> {
    let version = compiler_version();
    candidate_dirs(name, root)
        .into_iter()
        .filter(|dir| matches!(inspect_dir(name, dir, version), CacheState::Fresh { .. }))
        .collect()
}

/// 临时文件 + `rename` 原子替换；临时名带 pid 与计数器，避免并发写互相覆盖。
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), CacheError> {
    let mut tmp_name = path
        .file_name()
        .map(|n| n.to_os_string())
        .ok_or_else(|| err(format!("非法输出路径 '{}'", path.display())))?;
    tmp_name.push(format!(
        ".tmp-{}-{}",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = path.with_file_name(tmp_name);
    let result = (|| -> Result<(), CacheError> {
        let mut file = File::create(&tmp)
            .map_err(|e| err(format!("创建临时文件 '{}' 失败: {}", tmp.display(), e)))?;
        file.write_all(bytes)
            .map_err(|e| err(format!("写入临时文件 '{}' 失败: {}", tmp.display(), e)))?;
        file.sync_all()
            .map_err(|e| err(format!("同步临时文件 '{}' 失败: {}", tmp.display(), e)))?;
        drop(file);
        fs::rename(&tmp, path)
            .map_err(|e| err(format!("原子替换 '{}' 失败: {}", path.display(), e)))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// 写入缓存：先原子替换 `.ixlib`，最后原子替换 `record.toml`（提交点）。
///
/// 返回缓存目录路径。调用方应把 `Err` 降级为 stderr 告警，不阻断构建。
pub fn write_cache(
    root: &Path,
    name: &str,
    source_path: &Path,
    source_bytes: &[u8],
    ixlib_bytes: &[u8],
    injex_version: &str,
    built_at: u64,
) -> Result<PathBuf, CacheError> {
    let dir = cache_dir(root, name, CACHE_DIR_VERSION)?;
    fs::create_dir_all(&dir)
        .map_err(|e| err(format!("创建缓存目录 '{}' 失败: {}", dir.display(), e)))?;
    let record = CacheRecord {
        lib_name: name.to_owned(),
        lib_version: CACHE_DIR_VERSION.to_owned(),
        source_path: source_path.to_path_buf(),
        source_hash: source_hash(source_bytes),
        built_at,
        injex_version: injex_version.to_owned(),
        ixlib_format_version: IXLIB_FORMAT_VERSION.to_owned(),
    };
    atomic_write(&dir.join(format!("{}.ixlib", name)), ixlib_bytes)?;
    atomic_write(&dir.join(CACHE_RECORD_NAME), record.to_text().as_bytes())?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!(
            "injex-cache-s5-{}-{}-{}",
            tag,
            std::process::id(),
            n
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn source_bytes(src: &str) -> Vec<u8> {
        src.as_bytes().to_vec()
    }

    fn valid_ixlib() -> Vec<u8> {
        let exports: Vec<String> = Vec::new();
        let macros: Vec<crate::ExportedMacro> = Vec::new();
        let defined: Vec<String> = Vec::new();
        let sources = ["src/lib.ix".to_owned()];
        let input = crate::LibraryInput {
            name: "mylib",
            macro_model: crate::MacroModel::None,
            macros: &macros,
            exports: &exports,
            defined_permissions: &defined,
            exported_permissions: &defined,
            source_files: &sources,
        };
        crate::build_library(&input).unwrap()
    }

    fn seed(root: &Path, src_path: &Path, src: &str, version: &str) -> PathBuf {
        write_cache(
            root,
            "mylib",
            src_path,
            &source_bytes(src),
            &valid_ixlib(),
            version,
            now(),
        )
        .unwrap()
    }

    #[test]
    fn record_roundtrips_with_windows_path_characters() {
        let record = CacheRecord {
            lib_name: "mylib".to_owned(),
            lib_version: "0.1".to_owned(),
            source_path: PathBuf::from(r"C:\work\my libs\lib.ix"),
            source_hash: "0123456789abcdef".to_owned(),
            built_at: 1_700_000_000,
            injex_version: "0.1.0".to_owned(),
            ixlib_format_version: "0.1".to_owned(),
        };
        let parsed = CacheRecord::parse(&record.to_text()).unwrap();
        assert_eq!(parsed, record);
    }

    #[test]
    fn fresh_cache_is_reused_without_rebuild() {
        let root = temp_root("fresh");
        let src = root.join("mylib.ix");
        let bytes = source_bytes("fn helper() -> i32 { return 1; }\n");
        fs::write(&src, &bytes).unwrap();
        let dir = seed(&root, &src, "fn helper() -> i32 { return 1; }\n", compiler_version());

        let state = inspect("mylib", &root, compiler_version());
        match state {
            CacheState::Fresh { dir: d, record, package } => {
                assert_eq!(d, dir);
                assert_eq!(record.source_hash, source_hash(&bytes));
                assert_eq!(package.name, "mylib");
            }
            other => panic!("期望 Fresh，得到 {:?}", other),
        }
        assert_eq!(fresh_dirs("mylib", &root), vec![dir]);
    }

    #[test]
    fn source_hash_change_invalidates_cache() {
        let root = temp_root("changed");
        let src = root.join("mylib.ix");
        fs::write(&src, b"fn a() -> i32 { return 1; }\n").unwrap();
        seed(&root, &src, "fn a() -> i32 { return 1; }\n", compiler_version());
        fs::write(&src, b"fn a() -> i32 { return 2; }\n").unwrap();

        let state = inspect("mylib", &root, compiler_version());
        match state {
            CacheState::Stale { reason, source_path, .. } => {
                assert_eq!(reason, CacheStaleReason::SourceChanged);
                assert_eq!(source_path, Some(src));
            }
            other => panic!("期望 SourceChanged，得到 {:?}", other),
        }
        assert!(fresh_dirs("mylib", &root).is_empty());
    }

    #[test]
    fn compiler_upgrade_invalidates_cache() {
        let root = temp_root("compiler");
        let src = root.join("mylib.ix");
        fs::write(&src, b"fn a() -> i32 { return 1; }\n").unwrap();
        seed(&root, &src, "fn a() -> i32 { return 1; }\n", "0.0.1");

        let state = inspect("mylib", &root, "0.1.0");
        assert!(matches!(
            state,
            CacheState::Stale { reason: CacheStaleReason::CompilerUpgrade, .. }
        ));
    }

    #[test]
    fn corrupt_archive_is_silently_skipped_and_still_rebuildable() {
        let root = temp_root("corrupt");
        let src = root.join("mylib.ix");
        fs::write(&src, b"fn a() -> i32 { return 1; }\n").unwrap();
        let dir = seed(&root, &src, "fn a() -> i32 { return 1; }\n", compiler_version());
        fs::write(dir.join("mylib.ixlib"), b"not a zip").unwrap();

        let state = inspect("mylib", &root, compiler_version());
        assert!(matches!(
            state,
            CacheState::Stale {
                reason: CacheStaleReason::CorruptArchive,
                ..
            }
        ));
        assert_eq!(state.rebuild_source(), Some(src.as_path()));
        assert!(fresh_dirs("mylib", &root).is_empty());
    }

    #[test]
    fn corrupt_record_is_skipped_without_panic() {
        let root = temp_root("badrecord");
        let src = root.join("mylib.ix");
        fs::write(&src, b"fn a() -> i32 { return 1; }\n").unwrap();
        let dir = seed(&root, &src, "fn a() -> i32 { return 1; }\n", compiler_version());
        fs::write(dir.join(CACHE_RECORD_NAME), b"\xff\x00not toml").unwrap();

        let state = inspect("mylib", &root, compiler_version());
        assert!(matches!(
            state,
            CacheState::Stale {
                reason: CacheStaleReason::CorruptRecord,
                ..
            }
        ));
        assert!(state.rebuild_source().is_none());
    }

    #[test]
    fn rewrite_replaces_files_atomically_in_place() {
        let root = temp_root("rewrite");
        let src = root.join("mylib.ix");
        fs::write(&src, b"v1").unwrap();
        let dir = seed(&root, &src, "v1", compiler_version());
        let first = fs::read(dir.join("mylib.ixlib")).unwrap();
        fs::write(&src, b"v2").unwrap();
        let dir2 = seed(&root, &src, "v2", compiler_version());
        assert_eq!(dir, dir2);
        let second = fs::read(dir.join("mylib.ixlib")).unwrap();
        assert_eq!(first, second); // 合法内容相同，写入仍是原地覆盖
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty(), "遗留临时文件: {:?}", leftovers);
    }
}
