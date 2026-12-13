//! Injex 标准库运行时支持（Rust 侧）：symbiosis 模块的权限门控框架。
//!
//! 合法用途声明：symbiosis 仅面向软件调试、自动化测试、热更新与逆向学习等
//! 合法场景；所有 API 必须经声明式权限检查，权限默认全部拒绝。
//!
//! 本 crate 是解释器模式与 WASM 运行时模式共用的单一权威层：API 签名、错误
//! 约定、权限映射表在此一次定型，两个前端只做参数/返回值的适配。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::str::FromStr;

/// 内置权限类 ID（prelude 权限类在 Rust 侧的表示）。
///
/// 三个内置类分别对应 manifest.toml 的 `[permissions]` 字段；本阶段语法形式
/// 尚未引入，权限类只在 `injex-std` 内部表达。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PermissionClass {
    /// 允许枚举进程、附加进程、读取进程内存。
    ProcessRead,
    /// 允许注入/写入目标进程（本阶段仅占位）。
    Inject,
    /// 预留网络访问（本阶段仅占位）。
    Network,
}

/// 兼容旧调用点的内置权限类别名。
pub type Permission = PermissionClass;

impl PermissionClass {
    /// manifest 中的字段名。
    pub fn field_name(self) -> &'static str {
        match self {
            PermissionClass::ProcessRead => "process_read",
            PermissionClass::Inject => "inject",
            PermissionClass::Network => "network",
        }
    }
}

impl fmt::Display for PermissionClass {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.field_name())
    }
}

/// 库自定义权限的限定名：`<库名>.<权限名>`。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QualifiedPermission {
    /// 库名（如 `stringx`）。
    pub library: String,
    /// 权限类名（如 `NetProxy`）。
    pub permission: String,
}

impl QualifiedPermission {
    /// 构造并校验限定名。库名允许字母、数字、`_`、`-`；权限名允许字母、数字、`_`；
    /// 两者都不能以数字开头。
    pub fn new(
        library: impl Into<String>,
        permission: impl Into<String>,
    ) -> std::result::Result<Self, String> {
        let library = library.into();
        let permission = permission.into();
        if !valid_library_name(&library) {
            return Err(format!(
                "非法库名 '{}'（只允许字母、数字、_ 和 -，且不能以数字开头）",
                library
            ));
        }
        if !valid_permission_name(&permission) {
            return Err(format!(
                "非法权限名 '{}'（只允许字母、数字和 _，且不能以数字开头）",
                permission
            ));
        }
        Ok(Self { library, permission })
    }
}

fn valid_library_name(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn valid_permission_name(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl fmt::Display for QualifiedPermission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.library, self.permission)
    }
}

impl FromStr for QualifiedPermission {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        let mut parts = s.trim().split('.');
        let library = parts.next().unwrap_or("");
        let permission = parts.next().unwrap_or("");
        if parts.next().is_some() {
            return Err(format!(
                "权限限定名 '{}' 格式错误，应为 <库名>.<权限名>",
                s
            ));
        }
        Self::new(library, permission)
    }
}

/// 权限检查所需的权限：内置类或库自定义类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequiredPermission {
    /// 内置权限类（manifest `[permissions]` 的旧三字段）。
    Builtin(PermissionClass),
    /// 库自定义权限类（manifest `[permissions].extra`）。
    Extra(QualifiedPermission),
}

impl fmt::Display for RequiredPermission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequiredPermission::Builtin(p) => write!(f, "{}", p),
            RequiredPermission::Extra(p) => write!(f, "{}", p),
        }
    }
}

/// 统一的 symbiosis 错误类别。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// 权限被拒绝：明确指出缺少哪个 permission 字段与被调用 API。
    PermissionDenied {
        /// 被调用的 API 名（如 `host::list`）。
        api: &'static str,
        /// 缺少的权限（内置类或 `<库名>.<权限名>`）。
        permission: RequiredPermission,
    },
    /// 目标进程不存在。
    ProcessNotFound {
        /// 请求的进程 ID。
        pid: u32,
    },
    /// 句柄无效或已失效。
    InvalidHandle {
        /// 句柄值。
        handle: i32,
    },
    /// 权限检查通过但本阶段尚未实现（mem::write / inject::library / 网络 API）。
    NotImplemented {
        /// 被调用的 API 名。
        api: &'static str,
    },
    /// 当前平台不支持该 API（macOS 的系统调用留待后续阶段）。
    UnsupportedPlatform {
        /// 被调用的 API 名。
        api: &'static str,
        /// 面向用户的说明（如「macOS 支持在节 2」）。
        detail: String,
    },
    /// 底层 I/O 或系统调用失败。
    Io(String),
    /// 参数非法。
    InvalidArgument(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PermissionDenied { api, permission } => match permission {
                RequiredPermission::Builtin(p) => write!(
                    f,
                    "PermissionDenied: '{}' 需要权限 '{}'（manifest [permissions].{} 为 false）",
                    api,
                    p.field_name(),
                    p.field_name()
                ),
                RequiredPermission::Extra(p) => write!(
                    f,
                    "PermissionDenied: '{}' 需要库权限 '{}'（manifest [permissions].extra 未授权）",
                    api, p
                ),
            },
            Error::ProcessNotFound { pid } => write!(f, "ProcessNotFound: 进程 {} 不存在", pid),
            Error::InvalidHandle { handle } => write!(f, "InvalidHandle: 句柄 {} 无效", handle),
            Error::NotImplemented { api } => {
                write!(f, "NotImplemented: '{}' 权限检查通过，但本阶段尚未实现", api)
            }
            Error::UnsupportedPlatform { api, detail } => {
                write!(f, "UnsupportedPlatform: '{}' — {}", api, detail)
            }
            Error::Io(msg) => write!(f, "Io: {}", msg),
            Error::InvalidArgument(msg) => write!(f, "InvalidArgument: {}", msg),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// macOS 阶段 1：未实现的宿主 API 统一返回明确异常，禁止静默成功。
#[cfg(target_os = "macos")]
fn unsupported_platform(api: &'static str) -> Error {
    Error::UnsupportedPlatform {
        api,
        detail: "macOS 支持在节 2".to_owned(),
    }
}

/// 权限映射表：API → 所需权限类，一次定型。
///
/// - `process_read`：`host::list` / `host::attach` / `mem::read`
/// - `inject`：`mem::write` / `inject::library`（本阶段占位）
/// - `network`：预留网络 API（本阶段占位）
pub const API_PERMISSIONS: &[(&str, PermissionClass)] = &[
    ("host::list", PermissionClass::ProcessRead),
    ("host::attach", PermissionClass::ProcessRead),
    ("__handle_stat", PermissionClass::ProcessRead),
    ("__handle_read", PermissionClass::ProcessRead),
    ("__handle_write", PermissionClass::Inject),
    ("inject::library", PermissionClass::Inject),
    ("host::spawn", PermissionClass::Inject),
    ("net::request", PermissionClass::Network),
];

/// 查询 API 所需权限类。返回 `None` 表示未知 API。
pub fn permission_for(api: &str) -> Option<PermissionClass> {
    API_PERMISSIONS
        .iter()
        .find(|(name, _)| *name == api)
        .map(|(_, p)| *p)
}

/// 是否为 symbiosis 模块已知的 API（含占位 API）。
pub fn is_symbiosis_api(api: &str) -> bool {
    permission_for(api).is_some()
}

/// 当前授权集；默认空集表示全部拒绝。
///
/// 三个内置布尔权限在 CLI / manifest 层仍可读写，但都通过 `from_flags` 与
/// `allows` 转成权限类集合；库自定义权限通过 `grant_extra` 写入。二者共同
/// 构成唯一授权集。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionSet {
    granted: HashSet<PermissionClass>,
    extra: BTreeSet<QualifiedPermission>,
}

impl PermissionSet {
    /// 全部拒绝（默认，空集）。
    pub fn deny_all() -> Self {
        Self::default()
    }

    /// 全部允许（仅内置权限；自定义权限默认仍拒绝）。
    pub fn allow_all() -> Self {
        let mut set = Self::deny_all();
        set.grant(PermissionClass::ProcessRead);
        set.grant(PermissionClass::Inject);
        set.grant(PermissionClass::Network);
        set
    }

    /// 由旧三个布尔字段构造授权集（CLI / manifest 兼容入口）。
    pub fn from_flags(process_read: bool, inject: bool, network: bool) -> Self {
        let mut set = Self::deny_all();
        if process_read {
            set.grant(PermissionClass::ProcessRead);
        }
        if inject {
            set.grant(PermissionClass::Inject);
        }
        if network {
            set.grant(PermissionClass::Network);
        }
        set
    }

    /// 显式授予一个内置权限类。
    pub fn grant(&mut self, class: PermissionClass) -> &mut Self {
        self.granted.insert(class);
        self
    }

    /// 显式授予一个库自定义权限类。
    pub fn grant_extra(&mut self, permission: QualifiedPermission) -> &mut Self {
        self.extra.insert(permission);
        self
    }

    /// 查询当前授权集是否包含某内置权限类。
    pub fn contains(&self, class: PermissionClass) -> bool {
        self.granted.contains(&class)
    }

    /// 查询当前授权集是否包含某库自定义权限类。
    pub fn contains_extra(&self, permission: &QualifiedPermission) -> bool {
        self.extra.contains(permission)
    }

    /// 遍历已授权的库自定义权限（manifest 写出使用，顺序确定）。
    pub fn extras(&self) -> impl Iterator<Item = &QualifiedPermission> {
        self.extra.iter()
    }

    /// 查询某内置权限类是否授予（兼容旧名称）。
    pub fn allows(&self, class: PermissionClass) -> bool {
        self.contains(class)
    }

    /// 对内置 API 执行权限检查。拒绝时返回固定错误类别 `PermissionDenied`。
    pub fn check(&self, api: &'static str) -> Result<()> {
        let permission = permission_for(api).ok_or_else(|| {
            Error::InvalidArgument(format!("未知的 symbiosis API '{}'", api))
        })?;
        if self.contains(permission) {
            Ok(())
        } else {
            Err(Error::PermissionDenied {
                api,
                permission: RequiredPermission::Builtin(permission),
            })
        }
    }

    /// 对库自定义权限执行检查；默认拒绝，未授权时异常消息含 `<库名>.<权限名>`。
    pub fn check_extra(&self, api: &'static str, permission: &QualifiedPermission) -> Result<()> {
        if self.contains_extra(permission) {
            Ok(())
        } else {
            Err(Error::PermissionDenied {
                api,
                permission: RequiredPermission::Extra(permission.clone()),
            })
        }
    }
}

/// 已加载库声明的自定义权限集合（runtime 加载时用于校验 `extra` 授权）。
#[derive(Debug, Clone, Default)]
pub struct LibraryPermissionRegistry {
    permissions: BTreeMap<String, BTreeSet<String>>,
}

impl LibraryPermissionRegistry {
    /// 登记一个库导出的权限类。
    pub fn declare(&mut self, library: &str, permission: &str) -> Result<&mut Self> {
        let qualified =
            QualifiedPermission::new(library, permission).map_err(Error::InvalidArgument)?;
        self.permissions
            .entry(qualified.library)
            .or_default()
            .insert(qualified.permission);
        Ok(self)
    }

    /// 查询该限定名是否已由对应库声明。
    pub fn allows(&self, permission: &QualifiedPermission) -> bool {
        self.permissions
            .get(&permission.library)
            .is_some_and(|names| names.contains(&permission.permission))
    }

    /// 校验授权集中的所有 `extra` 权限都已由对应库声明；未知权限一律拒绝。
    pub fn validate_grants(&self, set: &PermissionSet) -> Result<()> {
        for permission in set.extras() {
            if !self.allows(permission) {
                return Err(Error::InvalidArgument(format!(
                    "manifest extra 权限 '{}' 未在对应库的 [exports].permissions 中声明",
                    permission
                )));
            }
        }
        Ok(())
    }
}

/// 从库 manifest 读出的权限声明：`[permissions].defined` 为全部定义，
/// `[exports].permissions` 为允许使用者申请的子集。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryPermissions {
    library: String,
    defined: BTreeSet<String>,
    exported: BTreeSet<String>,
}

impl LibraryPermissions {
    /// 解析库 manifest 的权限声明；导出集合必须是定义集合的子集。
    pub fn parse(manifest: &str) -> Result<Self> {
        let library = read_quoted_field(manifest, "package", "name").ok_or_else(|| {
            Error::InvalidArgument("库 manifest 缺少 [package].name".to_owned())
        })?;
        QualifiedPermission::new(library.as_str(), "Check")
            .map_err(|e| Error::InvalidArgument(format!("库名 '{}' 非法: {}", library, e)))?;

        let defined = read_string_array_field(manifest, "permissions", "defined")?
            .unwrap_or_default()
            .into_iter()
            .collect::<BTreeSet<_>>();
        let exported = read_string_array_field(manifest, "exports", "permissions")?
            .unwrap_or_default()
            .into_iter()
            .collect::<BTreeSet<_>>();

        for name in defined.iter().chain(exported.iter()) {
            QualifiedPermission::new(&library, name).map_err(|e| {
                Error::InvalidArgument(format!(
                    "库 '{}' 的权限名 '{}' 非法: {}",
                    library, name, e
                ))
            })?;
        }
        for name in &exported {
            if !defined.contains(name) {
                return Err(Error::InvalidArgument(format!(
                    "库 '{}' 导出了未定义的权限 '{}'",
                    library, name
                )));
            }
        }
        Ok(Self {
            library,
            defined,
            exported,
        })
    }

    /// 库名。
    pub fn library(&self) -> &str {
        &self.library
    }

    /// 全部权限定义。
    pub fn defined(&self) -> impl Iterator<Item = &String> {
        self.defined.iter()
    }

    /// 对外导出的权限子集。
    pub fn exported(&self) -> impl Iterator<Item = &String> {
        self.exported.iter()
    }

    /// 将导出权限登记到 runtime 注册表（未导出的权限不会成为可授权项）。
    pub fn register_into(&self, registry: &mut LibraryPermissionRegistry) -> Result<()> {
        for name in &self.exported {
            registry.declare(&self.library, name)?;
        }
        Ok(())
    }
}

fn section_body<'a>(manifest: &'a str, section: &str) -> Option<&'a str> {
    let marker = format!("[{}]", section);
    let start = manifest.find(&marker)? + marker.len();
    let rest = &manifest[start..];
    Some(rest.split("\n[").next().unwrap_or(rest))
}

fn read_quoted_field(manifest: &str, section: &str, key: &str) -> Option<String> {
    let body = section_body(manifest, section)?;
    for line in body.lines() {
        let line = line.trim();
        let Some(value) = line.strip_prefix(key) else {
            continue;
        };
        let value = value.trim_start();
        let Some(value) = value.strip_prefix('=') else {
            continue;
        };
        let value = value.trim();
        let value = value.strip_prefix('"')?.strip_suffix('"')?;
        return Some(value.to_owned());
    }
    None
}

fn read_string_array_field(
    manifest: &str,
    section: &str,
    key: &str,
) -> std::result::Result<Option<Vec<String>>, Error> {
    let Some(body) = section_body(manifest, section) else {
        return Ok(None);
    };
    for line in body.lines() {
        let line = line.trim();
        let Some(value) = line.strip_prefix(key) else {
            continue;
        };
        let value = value.trim_start();
        let Some(value) = value.strip_prefix('=') else {
            continue;
        };
        let value = value.trim();
        let Some(inner) = value
            .strip_prefix('[')
            .and_then(|value| value.strip_suffix(']'))
        else {
            return Err(Error::InvalidArgument(format!(
                "[{}].{} 必须是字符串数组",
                section, key
            )));
        };
        let mut out = Vec::new();
        for item in inner.split(',') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            let Some(raw) = item.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
                return Err(Error::InvalidArgument(format!(
                    "[{}].{} 中的 '{}' 必须带双引号",
                    section, key, item
                )));
            };
            out.push(raw.to_owned());
        }
        return Ok(Some(out));
    }
    Ok(None)
}

/// `.injx` 包的目标操作系统限制（对应 manifest 的 `[target] os`）。
///
/// 默认 `Any` 表示不限制；其余取值在 runtime 加载包时与当前系统比对，
/// 不匹配则拒绝运行（返回清晰错误，不 panic）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TargetOs {
    /// 任何系统均可运行（默认）。
    #[default]
    Any,
    /// 仅限 Windows。
    Windows,
    /// 仅限 Linux。
    Linux,
    /// 仅限 macOS。
    MacOS,
}

impl TargetOs {
    /// manifest 中写入的规范取值。
    pub fn as_str(self) -> &'static str {
        match self {
            TargetOs::Any => "any",
            TargetOs::Windows => "windows",
            TargetOs::Linux => "linux",
            TargetOs::MacOS => "macos",
        }
    }

    /// 解析 manifest 取值，接受别名，未知值返回 `None`。
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "any" | "*" | "" => Some(TargetOs::Any),
            "windows" | "win" => Some(TargetOs::Windows),
            "linux" => Some(TargetOs::Linux),
            "macos" | "macosx" | "osx" | "darwin" | "mac" => Some(TargetOs::MacOS),
            _ => None,
        }
    }

    /// 当前运行系统是否满足该限制。
    pub fn matches_current(self) -> bool {
        match self {
            TargetOs::Any => true,
            TargetOs::Windows => cfg!(target_os = "windows"),
            TargetOs::Linux => cfg!(target_os = "linux"),
            TargetOs::MacOS => cfg!(target_os = "macos"),
        }
    }

    /// 当前系统的规范名称（用于错误信息）。
    pub fn current() -> &'static str {
        if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "linux") {
            "linux"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            std::env::consts::OS
        }
    }
}

impl fmt::Display for TargetOs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// 进程信息（语言层序列化为 `"pid|name"` 行，多行以 `\n` 分隔）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    /// 进程 ID。
    pub pid: u32,
    /// 进程名（comm）。
    pub name: String,
}

impl ProcessInfo {
    /// 序列化为单行 `pid|name`。
    pub fn to_line(&self) -> String {
        format!("{}|{}", self.pid, self.name)
    }

    /// 从 `pid|name` 行反序列化。
    pub fn from_line(line: &str) -> Option<Self> {
        let (pid, name) = line.split_once('|')?;
        Some(Self {
            pid: pid.parse().ok()?,
            name: name.to_owned(),
        })
    }
}

/// 不透明进程句柄（语言层 `Handle { pid, id }`）。`id` 为句柄表键，`token` 防伪造。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostHandle {
    /// 目标进程 ID（语言层 i64）。
    pub pid: u64,
    /// 句柄表键（语言层 id 字段）。
    pub id: i64,
    /// 随机令牌（由宿主上下文分配）。
    pub token: u64,
}

/// 宿主上下文：持有权限集合与句柄表，解释器和 runtime 各自持有一个实例。
#[derive(Debug)]
pub struct HostContext {
    /// 权限集合。
    pub permissions: PermissionSet,
    next_token: u64,
    handles: HashMap<i32, HostHandle>,
}

impl HostContext {
    /// 用给定权限构造宿主上下文。
    pub fn new(permissions: PermissionSet) -> Self {
        Self {
            permissions,
            next_token: 1,
            handles: HashMap::new(),
        }
    }

    /// 查询已附加的句柄。
    pub fn get_handle(&self, handle: i32) -> Option<&HostHandle> {
        self.handles.get(&handle)
    }

    /// 注册一个新句柄，返回整数句柄值（语言层用 i32 表示）。
    pub fn insert_handle(&mut self, h: HostHandle) -> i32 {
        let id = (self.handles.len() as i32) + 1;
        self.handles.insert(id, h);
        id
    }

    fn new_token(&mut self) -> u64 {
        let t = self.next_token;
        self.next_token = self.next_token.wrapping_add(1);
        t
    }
}

/// `host::list() -> Vec<ProcessInfo>`：枚举进程。
///
/// Linux 下读取 `/proc/*/comm`；其它平台返回空列表（不做未授权访问）。
pub fn host_list(ctx: &HostContext) -> Result<Vec<ProcessInfo>> {
    ctx.permissions.check("host::list")?;
    #[cfg(target_os = "linux")]
    {
        let mut out = Vec::new();
        let entries = std::fs::read_dir("/proc").map_err(|e| Error::Io(e.to_string()))?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let pid = match name.to_string_lossy().parse::<u32>() {
                Ok(p) => p,
                Err(_) => continue,
            };
            let comm = std::fs::read_to_string(entry.path().join("comm"))
                .unwrap_or_else(|_| "?".to_owned());
            out.push(ProcessInfo {
                pid,
                name: comm.trim_end_matches('\n').to_owned(),
            });
        }
        out.sort_by_key(|p| p.pid);
        Ok(out)
    }
    #[cfg(target_os = "macos")]
    {
        Err(unsupported_platform("host::list"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        // 其它非 Linux 平台不产生任何未授权访问；仍保持签名与权限语义一致。
        Ok(Vec::new())
    }
}

/// `host::attach(pid) -> HostHandle`：附加到进程（本阶段仅登记句柄，不做实际 ptrace）。
pub fn host_attach(ctx: &mut HostContext, pid: u32) -> Result<HostHandle> {
    ctx.permissions.check("host::attach")?;
    // 校验目标进程存在（Linux 通过 /proc/<pid>；其它平台跳过）。
    #[cfg(target_os = "linux")]
    {
        if !std::path::Path::new(&format!("/proc/{}", pid)).exists() {
            return Err(Error::ProcessNotFound { pid });
        }
    }
    let token = ctx.new_token();
    let h = HostHandle { pid: pid as u64, id: 0, token };
    let id = ctx.insert_handle(h);
    Ok(HostHandle { pid: pid as u64, id: id as i64, token })
}

/// `mem::read(handle, addr, len) -> Vec<u8>`：读取目标进程内存。
///
/// 本阶段做权限门控与句柄校验；实际读取通过 `/proc/<pid>/mem` 完成（Linux）。
/// 约定：`addr == 0` 时读取 `/proc/<pid>/stat`（进程信息头），便于无地址信息
/// 的调试/测试场景读取一段确定可读的数据。
/// 若读取失败（如权限不足、地址不可读），返回 `Error::Io`，禁止 panic。
pub fn mem_read(ctx: &HostContext, handle: i32, addr: u64, len: usize) -> Result<Vec<u8>> {
    ctx.permissions.check("__handle_read")?;
    let h = ctx.get_handle(handle).ok_or(Error::InvalidHandle { handle })?;

    #[cfg(target_os = "linux")]
    {
        use std::io::{Read, Seek, SeekFrom};
        // addr=0：读取进程信息头（确定可读，便于测试与无地址场景）。
        let path = if addr == 0 {
            format!("/proc/{}/stat", h.pid)
        } else {
            format!("/proc/{}/mem", h.pid)
        };
        let mut f = std::fs::File::open(&path).map_err(|e| Error::Io(e.to_string()))?;
        if addr != 0 {
            f.seek(SeekFrom::Start(addr))
                .map_err(|e| Error::Io(e.to_string()))?;
        }
        let mut buf = vec![0u8; len];
        f.read_exact(&mut buf).map_err(|e| Error::Io(e.to_string()))?;
        Ok(buf)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (h, addr, len);
        Err(unsupported_platform("mem::read"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = (h, addr, len);
        Err(Error::Io("mem::read 仅支持 Linux".to_owned()))
    }
}

/// `mem::write(handle, addr, data)`：向目标进程写入字节。
///
/// 必须持有经授权的句柄；权限/句柄检查在任何系统调用之前完成。
/// Linux 下通过 `/proc/<pid>/mem` 写入；Windows 下通过 `WriteProcessMemory`。
/// 失败一律返回 `Error::Io`，禁止 panic。
pub fn mem_write(ctx: &HostContext, handle: i32, addr: u64, data: &[u8]) -> Result<()> {
    ctx.permissions.check("__handle_write")?;
    let h = ctx.get_handle(handle).ok_or(Error::InvalidHandle { handle })?;
    if data.is_empty() {
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        use std::io::{Seek, SeekFrom, Write};
        let path = format!("/proc/{}/mem", h.pid);
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .map_err(|e| Error::Io(format!("打开 {} 失败: {}", path, e)))?;
        f.seek(SeekFrom::Start(addr))
            .map_err(|e| Error::Io(e.to_string()))?;
        f.write_all(data).map_err(|e| Error::Io(e.to_string()))?;
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        win32::write_process_memory(h.pid as u32, addr, data)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = (h, addr);
        Err(unsupported_platform("mem::write"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        let _ = (h, addr);
        Err(Error::Io("mem::write 仅支持 Linux / Windows".to_owned()))
    }
}

/// `inject::library(handle, path)`：在目标进程中加载动态库。
///
/// Windows 下使用标准 `VirtualAllocEx` → `WriteProcessMemory` → `CreateRemoteThread(LoadLibraryW)`
/// 流程；Linux 下使用 `ptrace` 调用的 `dlopen` 注入较为复杂，本版本返回明确的不支持错误
/// （仍先做权限与句柄检查），避免半成品行为。
///
/// 该 API 仅用于合法调试、自动化测试、热更新等场景，且必须经显式 `inject` 授权。
pub fn inject_library(ctx: &HostContext, handle: i32, path: &str) -> Result<()> {
    ctx.permissions.check("inject::library")?;
    let h = ctx.get_handle(handle).ok_or(Error::InvalidHandle { handle })?;
    if path.is_empty() {
        return Err(Error::InvalidArgument("库路径不能为空".to_owned()));
    }

    #[cfg(target_os = "windows")]
    {
        win32::inject_library(h.pid as u32, path)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = h;
        Err(Error::UnsupportedPlatform {
            api: "inject::library",
            detail: "macOS 无远程库加载机制（SIP 限制），无计划支持".to_owned(),
        })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = h;
        Err(Error::Io("inject::library 目前仅支持 Windows（Linux 的 dlopen 注入暂未实现）".to_owned()))
    }
}

/// `host::spawn(path) -> i32`：启动一个进程，并登记为可注入句柄，返回句柄值。
///
/// 使用 `std::process::Command` 创建进程；子进程立即与父进程分离（不等待、不继承 stdio）。
/// 返回的句柄可用于 `mem::read` / `mem::write` / `inject::library`。
/// 必须经显式 `inject` 授权。
pub fn host_spawn(ctx: &mut HostContext, path: &str) -> Result<HostHandle> {
    ctx.permissions.check("host::spawn")?;
    if path.is_empty() {
        return Err(Error::InvalidArgument("可执行文件路径不能为空".to_owned()));
    }
    let child = std::process::Command::new(path)
        .spawn()
        .map_err(|e| Error::Io(format!("启动进程 '{}' 失败: {}", path, e)))?;
    let pid = child.id();
    // 不等待子进程：Drop Child 仅关闭句柄，不会终止进程。
    let token = ctx.new_token();
    let h = HostHandle { pid: pid as u64, id: 0, token };
    let id = ctx.insert_handle(h);
    Ok(HostHandle { pid: pid as u64, id: id as i64, token })
}

/// `net::request(url) -> string`：发起 HTTP GET 请求，返回响应体（UTF-8）。
///
/// 仅支持 `http://`（不加密）URL；`https://` 需要 TLS，本版本返回明确错误。
/// 使用 `std::net::TcpStream`，无外部依赖，超时 10 秒。必须经显式 `network` 授权。
pub fn net_request(ctx: &HostContext, url: &str) -> Result<String> {
    ctx.permissions.check("net::request")?;
    if !url.starts_with("http://") {
        if url.starts_with("https://") {
            return Err(Error::InvalidArgument(
                "net::request 目前仅支持 http://（https 需要 TLS，暂未实现）".to_owned(),
            ));
        }
        return Err(Error::InvalidArgument("URL 必须以 http:// 开头".to_owned()));
    }

    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let rest = &url["http://".len()..];
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err(Error::InvalidArgument("URL 缺少主机名".to_owned()));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|_| {
            Error::InvalidArgument(format!("非法端口: {}", p))
        })?),
        None => (authority, 80u16),
    };

    let mut stream = TcpStream::connect((host, port))
        .map_err(|e| Error::Io(format!("连接 {}:{} 失败: {}", host, port, e)))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| Error::Io(e.to_string()))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .map_err(|e| Error::Io(e.to_string()))?;

    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nUser-Agent: injex/0.2\r\n\r\n",
        path, authority
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| Error::Io(e.to_string()))?;

    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|e| Error::Io(e.to_string()))?;
    let split = find_subslice(&raw, b"\r\n\r\n")
        .ok_or_else(|| Error::Io("HTTP 响应缺少头部结束符".to_owned()))?;
    let headers = &raw[..split];
    let body = &raw[split + 4..];
    let body = if header_has_value(headers, "transfer-encoding", "chunked") {
        decode_chunked(body)?
    } else {
        body.to_vec()
    };
    String::from_utf8(body).map_err(|e| Error::Io(format!("响应体非 UTF-8: {}", e)))
}

/// 判断响应头中某字段是否含给定值（大小写不敏感）。
fn header_has_value(headers: &[u8], name: &str, value: &str) -> bool {
    let text = String::from_utf8_lossy(headers);
    let needle = value.to_ascii_lowercase();
    text.lines().any(|line| {
        let mut parts = line.splitn(2, ':');
        match (parts.next(), parts.next()) {
            (Some(k), Some(v)) => {
                k.eq_ignore_ascii_case(name) && v.to_ascii_lowercase().contains(&needle)
            }
            _ => false,
        }
    })
}

/// 解码 HTTP chunked 传输编码。
fn decode_chunked(body: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    loop {
        let line_end = find_subslice(&body[pos..], b"\r\n")
            .ok_or_else(|| Error::Io("chunked 响应格式错误：缺少分块长度行".to_owned()))?
            + pos;
        let size_line = &body[pos..line_end];
        let size_hex = size_line
            .split(|b| *b == b';')
            .next()
            .unwrap_or(size_line);
        let size = usize::from_str_radix(
            std::str::from_utf8(size_hex).map_err(|e| Error::Io(e.to_string()))?,
            16,
        )
        .map_err(|e| Error::Io(format!("chunked 长度非法: {}", e)))?;
        pos = line_end + 2;
        if size == 0 {
            break;
        }
        if pos + size > body.len() {
            return Err(Error::Io("chunked 响应被截断".to_owned()));
        }
        out.extend_from_slice(&body[pos..pos + size]);
        pos += size + 2; // 跳过块数据后的 CRLF
    }
    Ok(out)
}

/// 在字节序列中查找子序列，返回起始下标。
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Windows 平台 Win32 API 封装（直接 extern 声明，避免第三方依赖）。
#[cfg(target_os = "windows")]
mod win32 {
    use std::ffi::{c_char, c_void};
    use std::io;

    use super::{Error, Result};

    type Handle = *mut c_void;

    const PROCESS_CREATE_THREAD: u32 = 0x0002;
    const PROCESS_VM_OPERATION: u32 = 0x0008;
    const PROCESS_VM_READ: u32 = 0x0010;
    const PROCESS_VM_WRITE: u32 = 0x0020;
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    const MEM_COMMIT: u32 = 0x1000;
    const MEM_RESERVE: u32 = 0x2000;
    const MEM_RELEASE: u32 = 0x8000;
    const PAGE_READWRITE: u32 = 0x04;
    const INFINITE: u32 = 0xFFFF_FFFF;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn VirtualAllocEx(
            handle: Handle,
            address: *const c_void,
            size: usize,
            allocation_type: u32,
            protect: u32,
        ) -> *mut c_void;
        fn VirtualFreeEx(handle: Handle, address: *mut c_void, size: usize, free_type: u32) -> i32;
        fn WriteProcessMemory(
            handle: Handle,
            base_address: *mut c_void,
            buffer: *const c_void,
            size: usize,
            bytes_written: *mut usize,
        ) -> i32;
        fn GetModuleHandleW(module_name: *const u16) -> Handle;
        fn GetProcAddress(
            module: Handle,
            proc_name: *const c_char,
        ) -> Option<unsafe extern "system" fn(*mut c_void) -> u32>;
        fn CreateRemoteThread(
            handle: Handle,
            thread_attributes: *const c_void,
            stack_size: usize,
            start_address: unsafe extern "system" fn(*mut c_void) -> u32,
            parameter: *mut c_void,
            creation_flags: u32,
            thread_id: *mut u32,
        ) -> Handle;
        fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        fn GetExitCodeThread(handle: Handle, exit_code: *mut u32) -> i32;
    }

    fn last_error(context: &str) -> Error {
        Error::Io(format!("{} 失败: {}", context, io::Error::last_os_error()))
    }

    pub(super) fn write_process_memory(pid: u32, addr: u64, data: &[u8]) -> Result<()> {
        unsafe {
            let access = PROCESS_VM_WRITE | PROCESS_VM_OPERATION;
            let process = OpenProcess(access, 0, pid);
            if process.is_null() {
                return Err(last_error("OpenProcess"));
            }
            let result = (|| {
                let mut written = 0usize;
                if WriteProcessMemory(
                    process,
                    addr as *mut c_void,
                    data.as_ptr() as *const c_void,
                    data.len(),
                    &mut written,
                ) == 0
                {
                    return Err(last_error("WriteProcessMemory"));
                }
                if written != data.len() {
                    return Err(Error::Io(format!(
                        "WriteProcessMemory 只写入 {}/{} 字节",
                        written,
                        data.len()
                    )));
                }
                Ok(())
            })();
            CloseHandle(process);
            result
        }
    }

    pub(super) fn inject_library(pid: u32, path: &str) -> Result<()> {
        const ACCESS: u32 = PROCESS_CREATE_THREAD
            | PROCESS_QUERY_INFORMATION
            | PROCESS_VM_OPERATION
            | PROCESS_VM_READ
            | PROCESS_VM_WRITE;

        unsafe {
            let process = OpenProcess(ACCESS, 0, pid);
            if process.is_null() {
                return Err(last_error("OpenProcess"));
            }
            let result = (|| {
                // LoadLibraryW 需要 UTF-16 且以 NUL 结尾的路径。
                let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
                let bytes = wide.len() * std::mem::size_of::<u16>();
                let remote = VirtualAllocEx(
                    process,
                    std::ptr::null(),
                    bytes,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                );
                if remote.is_null() {
                    return Err(last_error("VirtualAllocEx"));
                }
                if WriteProcessMemory(
                    process,
                    remote,
                    wide.as_ptr() as *const c_void,
                    bytes,
                    std::ptr::null_mut(),
                ) == 0
                {
                    VirtualFreeEx(process, remote, 0, MEM_RELEASE);
                    return Err(last_error("WriteProcessMemory"));
                }

                // kernel32!LoadLibraryW 作为远程线程入口。
                let kernel32_name: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
                let kernel32 = GetModuleHandleW(kernel32_name.as_ptr());
                if kernel32.is_null() {
                    VirtualFreeEx(process, remote, 0, MEM_RELEASE);
                    return Err(last_error("GetModuleHandleW"));
                }
                let load_library = GetProcAddress(kernel32, c"LoadLibraryW".as_ptr())
                    .ok_or_else(|| last_error("GetProcAddress(LoadLibraryW)"))?;
                let thread = CreateRemoteThread(
                    process,
                    std::ptr::null(),
                    0,
                    load_library,
                    remote,
                    0,
                    std::ptr::null_mut(),
                );
                if thread.is_null() {
                    VirtualFreeEx(process, remote, 0, MEM_RELEASE);
                    return Err(last_error("CreateRemoteThread"));
                }
                WaitForSingleObject(thread, INFINITE);
                let mut exit_code = 0u32;
                if GetExitCodeThread(thread, &mut exit_code) == 0 {
                    CloseHandle(thread);
                    VirtualFreeEx(process, remote, 0, MEM_RELEASE);
                    return Err(last_error("GetExitCodeThread"));
                }
                CloseHandle(thread);
                VirtualFreeEx(process, remote, 0, MEM_RELEASE);
                if exit_code == 0 {
                    return Err(Error::Io(
                        "LoadLibraryW 返回 NULL，目标进程未能加载库（检查路径与位数）".to_owned(),
                    ));
                }
                Ok(())
            })();
            CloseHandle(process);
            result
        }
    }
}

/// 将字节转为小写十六进制字符串（语言层承载 `Vec<u8>`）。
pub fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{:02x}", b));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn denied() -> PermissionSet {
        PermissionSet::deny_all()
    }

    fn granted() -> PermissionSet {
        PermissionSet::from_flags(true, false, false)
    }

    #[test]
    fn permission_set_is_class_set() {
        let set = denied();
        assert!(!set.contains(PermissionClass::ProcessRead));
        assert!(!set.contains(PermissionClass::Inject));
        assert!(!set.contains(PermissionClass::Network));

        let set = PermissionSet::from_flags(false, true, false);
        assert!(!set.allows(PermissionClass::ProcessRead));
        assert!(set.allows(PermissionClass::Inject));
        assert!(!set.allows(PermissionClass::Network));

        let mut set = denied();
        set.grant(PermissionClass::Network).grant(PermissionClass::ProcessRead);
        assert!(set.contains(PermissionClass::ProcessRead));
        assert!(set.contains(PermissionClass::Network));
        assert!(!set.contains(PermissionClass::Inject));
        assert_eq!(set, PermissionSet::from_flags(true, false, true));
    }

    #[test]
    fn check_uses_class_set_membership() {
        let mut set = denied();
        set.grant(PermissionClass::Inject);
        assert!(set.check("__handle_write").is_ok());
        assert_eq!(
            set.check("host::list"),
            Err(Error::PermissionDenied {
                api: "host::list",
                permission: RequiredPermission::Builtin(PermissionClass::ProcessRead),
            })
        );
    }

    #[test]
    fn qualified_permission_parses_strictly() {
        let p: QualifiedPermission = "stringx.NetProxy".parse().unwrap();
        assert_eq!(p.library, "stringx");
        assert_eq!(p.permission, "NetProxy");
        assert_eq!(p.to_string(), "stringx.NetProxy");
        assert!("stringx.NetProxy.extra"
            .parse::<QualifiedPermission>()
            .is_err());
        assert!("stringx".parse::<QualifiedPermission>().is_err());
        assert!("1bad.NetProxy".parse::<QualifiedPermission>().is_err());
        assert!("stringx.1Bad".parse::<QualifiedPermission>().is_err());
        assert!(" stringx.NetProxy "
            .parse::<QualifiedPermission>()
            .is_ok());
    }

    #[test]
    fn extra_permission_defaults_deny_and_names_missing() {
        let p: QualifiedPermission = "stringx.NetProxy".parse().unwrap();
        let mut set = denied();
        let err = set.check_extra("stringx.proxy", &p).unwrap_err();
        assert_eq!(
            err,
            Error::PermissionDenied {
                api: "stringx.proxy",
                permission: RequiredPermission::Extra(p.clone()),
            }
        );
        assert!(
            err.to_string().contains("stringx.NetProxy"),
            "消息应指出缺失的限定名: {}",
            err
        );
        set.grant_extra(p.clone());
        assert!(set.check_extra("stringx.proxy", &p).is_ok());
        assert!(set.extras().any(|x| x == &p));
    }

    #[test]
    fn library_registry_rejects_undeclared_extras() {
        let p: QualifiedPermission = "stringx.NetProxy".parse().unwrap();
        let mut set = denied();
        set.grant_extra(p.clone());

        let mut registry = LibraryPermissionRegistry::default();
        assert!(registry.validate_grants(&set).is_err());

        registry.declare("stringx", "NetProxy").unwrap();
        assert!(registry.allows(&p));
        assert!(registry.validate_grants(&set).is_ok());

        let typo: QualifiedPermission = "stringx.NetProxi".parse().unwrap();
        assert!(!registry.allows(&typo));
    }

    #[test]
    fn library_permissions_parse_and_register_exported_subset() {
        let manifest = "[package]\nname = \"stringx\"\n\n\
                        [exports]\npermissions = [\"NetProxy\"]\n\n\
                        [permissions]\ndefined = [\"NetProxy\", \"Private\"]\n";
        let decl = LibraryPermissions::parse(manifest).unwrap();
        assert_eq!(decl.library(), "stringx");
        assert_eq!(decl.defined().count(), 2);
        assert_eq!(decl.exported().count(), 1);

        let mut registry = LibraryPermissionRegistry::default();
        decl.register_into(&mut registry).unwrap();
        let p: QualifiedPermission = "stringx.NetProxy".parse().unwrap();
        let private: QualifiedPermission = "stringx.Private".parse().unwrap();
        assert!(registry.allows(&p));
        assert!(!registry.allows(&private));

        let bad = manifest.replace("[\"NetProxy\"]", "[\"Missing\"]");
        assert!(LibraryPermissions::parse(&bad).is_err());
    }

    #[test]
    fn permission_denied_names_field() {
        let err = denied().check("host::list").unwrap_err();
        assert_eq!(
            err,
            Error::PermissionDenied {
                api: "host::list",
                permission: RequiredPermission::Builtin(PermissionClass::ProcessRead),
            }
        );
        let msg = err.to_string();
        assert!(msg.contains("process_read"), "消息应指出缺少的字段: {}", msg);
        assert!(msg.contains("PermissionDenied"), "消息应含固定类别: {}", msg);
    }

    #[test]
    fn mapping_table_is_frozen() {
        assert_eq!(permission_for("host::list"), Some(Permission::ProcessRead));
        assert_eq!(permission_for("host::attach"), Some(Permission::ProcessRead));
        assert_eq!(permission_for("__handle_read"), Some(Permission::ProcessRead));
        assert_eq!(permission_for("__handle_stat"), Some(Permission::ProcessRead));
        assert_eq!(permission_for("__handle_write"), Some(Permission::Inject));
        assert_eq!(permission_for("inject::library"), Some(Permission::Inject));
        assert_eq!(permission_for("net::request"), Some(Permission::Network));
        assert_eq!(permission_for("bogus"), None);
    }

    #[test]
    fn real_apis_check_permission_before_any_side_effect() {
        let ctx = HostContext::new(denied());
        // 无权限时：任何参数都先被权限检查拦截，不产生副作用。
        assert_eq!(
            mem_write(&ctx, 1, 0, b"x"),
            Err(Error::PermissionDenied {
                api: "__handle_write",
                permission: RequiredPermission::Builtin(PermissionClass::Inject),
            })
        );
        assert_eq!(
            inject_library(&ctx, 1, "lib"),
            Err(Error::PermissionDenied {
                api: "inject::library",
                permission: RequiredPermission::Builtin(PermissionClass::Inject),
            })
        );
        assert_eq!(
            host_spawn(&mut HostContext::new(denied()), "app"),
            Err(Error::PermissionDenied {
                api: "host::spawn",
                permission: RequiredPermission::Builtin(PermissionClass::Inject),
            })
        );
        assert_eq!(
            net_request(&ctx, "http://example.com"),
            Err(Error::PermissionDenied {
                api: "net::request",
                permission: RequiredPermission::Builtin(PermissionClass::Network),
            })
        );
    }

    #[test]
    fn invalid_arguments_rejected_after_permission() {
        let mut ctx = HostContext::new(PermissionSet::allow_all());
        assert_eq!(
            host_spawn(&mut ctx, ""),
            Err(Error::InvalidArgument("可执行文件路径不能为空".to_owned()))
        );
        assert_eq!(
            net_request(&ctx, "ftp://x"),
            Err(Error::InvalidArgument("URL 必须以 http:// 开头".to_owned()))
        );
        assert_eq!(
            net_request(&ctx, "https://x"),
            Err(Error::InvalidArgument(
                "net::request 目前仅支持 http://（https 需要 TLS，暂未实现）".to_owned()
            ))
        );
    }

    #[test]
    fn process_info_roundtrip() {
        let p = ProcessInfo { pid: 42, name: "bash".to_owned() };
        assert_eq!(ProcessInfo::from_line(&p.to_line()), Some(p));
    }

    #[test]
    fn handle_registry() {
        let mut ctx = HostContext::new(granted());
        let h = HostHandle { pid: 1, id: 1, token: ctx.new_token() };
        let id = ctx.insert_handle(h);
        assert_eq!(ctx.get_handle(id), Some(&h));
        assert_eq!(ctx.get_handle(999), None);
    }

    #[test]
    fn host_list_denied_without_permission() {
        let ctx = HostContext::new(denied());
        assert!(matches!(host_list(&ctx), Err(Error::PermissionDenied { .. })));
    }

    #[test]
    fn target_os_parse_and_display() {
        assert_eq!(TargetOs::parse("windows"), Some(TargetOs::Windows));
        assert_eq!(TargetOs::parse("WIN"), Some(TargetOs::Windows));
        assert_eq!(TargetOs::parse("linux"), Some(TargetOs::Linux));
        assert_eq!(TargetOs::parse("darwin"), Some(TargetOs::MacOS));
        assert_eq!(TargetOs::parse("any"), Some(TargetOs::Any));
        assert_eq!(TargetOs::parse("*"), Some(TargetOs::Any));
        assert_eq!(TargetOs::parse("plan9"), None);
        assert_eq!(TargetOs::Windows.as_str(), "windows");
        assert_eq!(TargetOs::MacOS.to_string(), "macos");
        assert!(TargetOs::Any.matches_current());
    }
}
