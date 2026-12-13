//! Windows 平台后端：Win32 API（直接 extern 声明，避免第三方依赖）。

use std::ffi::{c_char, c_void};
use std::io;

use crate::{Error, ProcessInfo, Result};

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

pub(crate) fn list_processes() -> Result<Vec<ProcessInfo>> {
    Ok(Vec::new())
}

pub(crate) fn check_attach(_pid: u32) -> Result<()> {
    Ok(())
}

pub(crate) fn handle_stat(pid: u64) -> Result<String> {
    Ok(format!("/proc/{}/stat", pid))
}

pub(crate) fn read_memory(_pid: u64, _addr: u64, _len: usize) -> Result<Vec<u8>> {
    Err(Error::Io("mem::read 仅支持 Linux".to_owned()))
}

pub(crate) fn write_memory(pid: u64, addr: u64, data: &[u8]) -> Result<()> {
    unsafe {
        let access = PROCESS_VM_WRITE | PROCESS_VM_OPERATION;
        let process = OpenProcess(access, 0, pid as u32);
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

pub(crate) fn inject_library(pid: u64, path: &str) -> Result<()> {
    const ACCESS: u32 = PROCESS_CREATE_THREAD
        | PROCESS_QUERY_INFORMATION
        | PROCESS_VM_OPERATION
        | PROCESS_VM_READ
        | PROCESS_VM_WRITE;

    unsafe {
        let process = OpenProcess(ACCESS, 0, pid as u32);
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

pub(crate) fn spawn_process(path: &str) -> Result<u32> {
    super::spawn_via_command(path)
}
