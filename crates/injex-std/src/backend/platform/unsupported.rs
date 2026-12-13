//! 其它平台的兜底后端：不产生任何未授权访问，保持 API 签名与权限语义一致。

use crate::{Error, ProcessInfo, Result};

pub(crate) fn list_processes() -> Result<Vec<ProcessInfo>> {
    Ok(Vec::new())
}

pub(crate) fn check_attach(_pid: u32) -> Result<()> {
    Ok(())
}

pub(crate) fn handle_stat(_pid: u64) -> Result<String> {
    Err(Error::Io("handle_stat 不支持当前平台".to_owned()))
}

pub(crate) fn read_memory(_pid: u64, _addr: u64, _len: usize) -> Result<Vec<u8>> {
    Err(Error::Io("mem::read 仅支持 Linux / macOS".to_owned()))
}

pub(crate) fn write_memory(_pid: u64, _addr: u64, _data: &[u8]) -> Result<()> {
    Err(Error::Io("mem::write 仅支持 Linux / Windows / macOS".to_owned()))
}

pub(crate) fn inject_library(_pid: u64, _path: &str) -> Result<()> {
    Err(Error::Io("inject::library 仅支持 Windows".to_owned()))
}

pub(crate) fn spawn_process(path: &str) -> Result<u32> {
    // spawn 不接触目标进程内存，平台无关，仍可用 std 完成。
    let child = std::process::Command::new(path)
        .spawn()
        .map_err(|e| Error::Io(format!("启动进程 '{}' 失败: {}", path, e)))?;
    Ok(child.id())
}
