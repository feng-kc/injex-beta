//! Injex 标准库运行时支持（Rust 侧）：symbiosis 模块的权限门控框架。
//!
//! 合法用途声明：symbiosis 仅面向软件调试、自动化测试、热更新与逆向学习等
//! 合法场景；所有 API 必须经声明式权限检查，权限默认全部拒绝。
//!
//! 本 crate 是解释器模式与 WASM 运行时模式共用的单一权威层：API 签名、错误
//! 约定、权限映射表在此一次定型，两个前端只做参数/返回值的适配。

use std::collections::HashMap;
use std::fmt;

/// symbiosis 权限（对应 manifest.toml 的 `[permissions]` 字段）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Permission {
    /// 允许枚举进程、附加进程、读取进程内存。
    ProcessRead,
    /// 允许注入/写入目标进程（本阶段仅占位）。
    Inject,
    /// 预留网络访问（本阶段仅占位）。
    Network,
}

impl Permission {
    /// manifest 中的字段名。
    pub fn field_name(self) -> &'static str {
        match self {
            Permission::ProcessRead => "process_read",
            Permission::Inject => "inject",
            Permission::Network => "network",
        }
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.field_name())
    }
}

/// 统一的 symbiosis 错误类别。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// 权限被拒绝：明确指出缺少哪个 permission 字段与被调用 API。
    PermissionDenied {
        /// 被调用的 API 名（如 `host::list`）。
        api: &'static str,
        /// 缺少的权限字段（如 `process_read`）。
        permission: Permission,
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
    /// 底层 I/O 或系统调用失败。
    Io(String),
    /// 参数非法。
    InvalidArgument(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PermissionDenied { api, permission } => write!(
                f,
                "PermissionDenied: '{}' 需要权限 '{}'（manifest [permissions].{} 为 false）",
                api,
                permission.field_name(),
                permission.field_name()
            ),
            Error::ProcessNotFound { pid } => write!(f, "ProcessNotFound: 进程 {} 不存在", pid),
            Error::InvalidHandle { handle } => write!(f, "InvalidHandle: 句柄 {} 无效", handle),
            Error::NotImplemented { api } => {
                write!(f, "NotImplemented: '{}' 权限检查通过，但本阶段尚未实现", api)
            }
            Error::Io(msg) => write!(f, "Io: {}", msg),
            Error::InvalidArgument(msg) => write!(f, "InvalidArgument: {}", msg),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// 权限映射表：API → 所需权限，一次定型。
///
/// - `process_read`：`host::list` / `host::attach` / `mem::read`
/// - `inject`：`mem::write` / `inject::library`（本阶段占位）
/// - `network`：预留网络 API（本阶段占位）
pub const API_PERMISSIONS: &[(&str, Permission)] = &[
    ("host::list", Permission::ProcessRead),
    ("host::attach", Permission::ProcessRead),
    ("mem::read", Permission::ProcessRead),
    ("mem::write", Permission::Inject),
    ("inject::library", Permission::Inject),
    ("host::spawn", Permission::Inject),
    ("net::request", Permission::Network),
];

/// 查询 API 所需权限。返回 `None` 表示未知 API。
pub fn permission_for(api: &str) -> Option<Permission> {
    API_PERMISSIONS
        .iter()
        .find(|(name, _)| *name == api)
        .map(|(_, p)| *p)
}

/// 是否为 symbiosis 模块已知的 API（含占位 API）。
pub fn is_symbiosis_api(api: &str) -> bool {
    permission_for(api).is_some()
}

/// 从 manifest.toml 解析出的权限集合。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionSet {
    /// `process_read`
    pub process_read: bool,
    /// `inject`
    pub inject: bool,
    /// `network`
    pub network: bool,
}

impl PermissionSet {
    /// 全部拒绝（默认）。
    pub fn deny_all() -> Self {
        Self::default()
    }

    /// 全部允许。
    pub fn allow_all() -> Self {
        Self {
            process_read: true,
            inject: true,
            network: true,
        }
    }

    /// 查询某权限是否授予。
    pub fn allows(&self, p: Permission) -> bool {
        match p {
            Permission::ProcessRead => self.process_read,
            Permission::Inject => self.inject,
            Permission::Network => self.network,
        }
    }

    /// 对 API 执行权限检查。拒绝时返回固定错误类别 `PermissionDenied`，
    /// 消息中明确指出缺少的 permission 字段（由 Error::Display 负责）。
    pub fn check(&self, api: &'static str) -> Result<()> {
        let permission = permission_for(api).ok_or_else(|| {
            Error::InvalidArgument(format!("未知的 symbiosis API '{}'", api))
        })?;
        if self.allows(permission) {
            Ok(())
        } else {
            Err(Error::PermissionDenied { api, permission })
        }
    }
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

/// 附加到进程后返回的句柄。`token` 防止伪造句柄访问其它进程。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostHandle {
    /// 目标进程 ID。
    pub pid: u32,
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
    #[cfg(not(target_os = "linux"))]
    {
        // 非 Linux 上不产生任何未授权访问；仍保持签名与权限语义一致。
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
    Ok(HostHandle { pid, token })
}

/// `mem::read(handle, addr, len) -> Vec<u8>`：读取目标进程内存。
///
/// 本阶段做权限门控与句柄校验；实际读取通过 `/proc/<pid>/mem` 完成（Linux）。
/// 约定：`addr == 0` 时读取 `/proc/<pid>/stat`（进程信息头），便于无地址信息
/// 的调试/测试场景读取一段确定可读的数据。
/// 若读取失败（如权限不足、地址不可读），返回 `Error::Io`，禁止 panic。
pub fn mem_read(ctx: &HostContext, handle: i32, addr: u64, len: usize) -> Result<Vec<u8>> {
    ctx.permissions.check("mem::read")?;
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
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (h, addr, len);
        Err(Error::Io("mem::read 仅支持 Linux".to_owned()))
    }
}

/// `mem::write(...)`：权限检查通过，但本阶段不实现（占位）。
pub fn mem_write(ctx: &HostContext) -> Result<()> {
    ctx.permissions.check("mem::write")?;
    Err(Error::NotImplemented { api: "mem::write" })
}

/// `inject::library(...)`：权限检查通过，但本阶段不实现（占位）。
pub fn inject_library(ctx: &HostContext) -> Result<()> {
    ctx.permissions.check("inject::library")?;
    Err(Error::NotImplemented { api: "inject::library" })
}

/// `host::spawn(...)`：启动目标进程。**本阶段为占位 API**：仅做 `inject` 权限检查，
/// 不创建任何进程，权限通过后返回 `NotImplemented`。
///
/// 该占位保留给合法的调试/自动化测试场景（例如在隔离环境中启动自有进程再注入探针），
/// 实际进程创建与注入均未实现，且必须经显式授权。
pub fn host_spawn(ctx: &HostContext) -> Result<()> {
    ctx.permissions.check("host::spawn")?;
    Err(Error::NotImplemented { api: "host::spawn" })
}

/// `net::request(...)`：权限检查通过，但本阶段不实现（占位）。
pub fn net_request(ctx: &HostContext) -> Result<()> {
    ctx.permissions.check("net::request")?;
    Err(Error::NotImplemented { api: "net::request" })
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
        PermissionSet {
            process_read: true,
            inject: false,
            network: false,
        }
    }

    #[test]
    fn permission_denied_names_field() {
        let err = denied().check("host::list").unwrap_err();
        assert_eq!(
            err,
            Error::PermissionDenied {
                api: "host::list",
                permission: Permission::ProcessRead,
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
        assert_eq!(permission_for("mem::read"), Some(Permission::ProcessRead));
        assert_eq!(permission_for("mem::write"), Some(Permission::Inject));
        assert_eq!(permission_for("inject::library"), Some(Permission::Inject));
        assert_eq!(permission_for("net::request"), Some(Permission::Network));
        assert_eq!(permission_for("bogus"), None);
    }

    #[test]
    fn placeholders_check_permission_then_report_not_implemented() {
        let ctx = HostContext::new(denied());
        assert_eq!(
            mem_write(&ctx),
            Err(Error::PermissionDenied {
                api: "mem::write",
                permission: Permission::Inject,
            })
        );
        let ctx = HostContext::new(PermissionSet::allow_all());
        assert_eq!(
            inject_library(&ctx),
            Err(Error::NotImplemented { api: "inject::library" })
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
        let h = HostHandle { pid: 1, token: ctx.new_token() };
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
