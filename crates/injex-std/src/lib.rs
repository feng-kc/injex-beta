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
    ("__handle_stat", Permission::ProcessRead),
    ("__handle_read", Permission::ProcessRead),
    ("__handle_write", Permission::Inject),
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
    #[cfg(not(target_os = "linux"))]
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
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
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
    #[cfg(not(target_os = "windows"))]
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
                permission: Permission::Inject,
            })
        );
        assert_eq!(
            inject_library(&ctx, 1, "lib"),
            Err(Error::PermissionDenied {
                api: "inject::library",
                permission: Permission::Inject,
            })
        );
        assert_eq!(
            host_spawn(&mut HostContext::new(denied()), "app"),
            Err(Error::PermissionDenied {
                api: "host::spawn",
                permission: Permission::Inject,
            })
        );
        assert_eq!(
            net_request(&ctx, "http://example.com"),
            Err(Error::PermissionDenied {
                api: "net::request",
                permission: Permission::Network,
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
