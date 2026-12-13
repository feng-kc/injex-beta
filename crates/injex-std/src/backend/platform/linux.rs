//! Linux 平台后端：`/proc` 文件系统。
//!
//! 行为与重构前一致：`addr == 0` 的 `mem::read` 读取 `/proc/<pid>/stat`，
//! 便于无地址信息的调试/测试场景；其它地址读写 `/proc/<pid>/mem`。

use std::io::{Read, Seek, SeekFrom, Write};

use crate::{Error, ProcessInfo, Result};

pub(crate) fn list_processes() -> Result<Vec<ProcessInfo>> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir("/proc").map_err(|e| Error::Io(e.to_string()))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = match name.to_string_lossy().parse::<u32>() {
            Ok(p) => p,
            Err(_) => continue,
        };
        let comm =
            std::fs::read_to_string(entry.path().join("comm")).unwrap_or_else(|_| "?".to_owned());
        out.push(ProcessInfo {
            pid,
            name: comm.trim_end_matches('\n').to_owned(),
        });
    }
    out.sort_by_key(|p| p.pid);
    Ok(out)
}

pub(crate) fn check_attach(pid: u32) -> Result<()> {
    if std::path::Path::new(&format!("/proc/{}", pid)).exists() {
        Ok(())
    } else {
        Err(Error::ProcessNotFound { pid })
    }
}

pub(crate) fn handle_stat(pid: u64) -> Result<String> {
    Ok(format!("/proc/{}/stat", pid))
}

pub(crate) fn read_memory(pid: u64, addr: u64, len: usize) -> Result<Vec<u8>> {
    let path = if addr == 0 {
        format!("/proc/{}/stat", pid)
    } else {
        format!("/proc/{}/mem", pid)
    };
    let mut f = std::fs::File::open(&path).map_err(|e| Error::Io(e.to_string()))?;
    if addr != 0 {
        f.seek(SeekFrom::Start(addr))
            .map_err(|e| Error::Io(e.to_string()))?;
    }
    let mut buf = vec![0u8; len];
    f.read_exact(&mut buf)
        .map_err(|e| Error::Io(e.to_string()))?;
    Ok(buf)
}

pub(crate) fn write_memory(pid: u64, addr: u64, data: &[u8]) -> Result<()> {
    let path = format!("/proc/{}/mem", pid);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .map_err(|e| Error::Io(format!("打开 {} 失败: {}", path, e)))?;
    f.seek(SeekFrom::Start(addr))
        .map_err(|e| Error::Io(e.to_string()))?;
    f.write_all(data)
        .map_err(|e| Error::Io(e.to_string()))?;
    Ok(())
}

pub(crate) fn inject_library(_pid: u64, _path: &str) -> Result<()> {
    Err(Error::Io(
        "inject::library 目前仅支持 Windows（Linux 的 dlopen 注入暂未实现）".to_owned(),
    ))
}

pub(crate) fn spawn_process(path: &str) -> Result<u32> {
    super::spawn_via_command(path)
}
