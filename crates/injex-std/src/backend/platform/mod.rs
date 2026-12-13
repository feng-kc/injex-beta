//! 平台后端分派：只在 `injex-std` 内部按 OS 选择实现。
//!
//! 调用方（`lib.rs` 的公开 API、解释器、IR、runtime）不写平台条件；每个后端
//! 实现同一组函数。权限检查与句柄校验始终留在 `lib.rs`，系统调用只发生在这里。

// 仅 Linux/Windows 共用的 spawn_via_command 使用；macOS 走独立的 posix_spawn 后端，
// 若无条件导入会在 macOS 的 `-D warnings` 下触发 unused-imports。
#[cfg(any(target_os = "linux", target_os = "windows"))]
use crate::{Error, Result};

#[cfg(target_os = "linux")]
pub(crate) mod linux;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "windows")]
pub(crate) mod windows;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) mod unsupported;

#[cfg(target_os = "linux")]
pub(crate) use linux as current;
#[cfg(target_os = "macos")]
pub(crate) use macos as current;
#[cfg(target_os = "windows")]
pub(crate) use windows as current;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) use unsupported as current;

/// Linux / Windows 共用的 spawn：`std::process::Command` 本身即为平台无关封装。
/// macOS 单独用 `posix_spawn`，便于与 `task_for_pid` 的实测路径保持一致。
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(crate) fn spawn_via_command(path: &str) -> Result<u32> {
    let child = std::process::Command::new(path)
        .spawn()
        .map_err(|e| Error::Io(format!("启动进程 '{}' 失败: {}", path, e)))?;
    Ok(child.id())
}
