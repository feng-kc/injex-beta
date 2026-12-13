//! macOS 平台后端：libproc 枚举 + Mach IPC 读写。
//!
//! 权限模型（已由节 2 前置探针在 `macos-latest`/`macos-15-intel` 双架构实测）：
//! - 非 root 的 `task_for_pid` 对任意目标返回 `kr=5 ((os/kern) failure)`，
//!   即使子进程用 `PT_TRACE_ME` 建立 trace 关系也不行；因此 attach/read/write
//!   在 euid != 0 时统一返回 `PermissionDenied`（message 含 `requires root`）。
//! - root（CI 用 runner 免密 sudo）可拿到 task port，并实现
//!   `mach_vm_region` → `mach_vm_read_overwrite` 的真实内存读取。
//!
//! `inject::library` 因 SIP 无计划支持；不在这里做 Apple Silicon 专属优化。
//!
//! 本模块是 macOS 系统调用的唯一落点：`lib.rs` 只做权限/句柄门控，
//! 解释器、IR、runtime 均不含平台条件。

use std::ffi::{c_char, c_int, c_uint, c_void, CString};
use std::ptr;

use crate::{Error, PermissionClass, ProcessInfo, RequiredPermission, Result};

// ---------------------------------------------------------------- libproc

const PROC_PIDTBSDINFO: c_int = 3;
const MAXCOMLEN: usize = 16;

/// `<sys/proc_info.h>` 的 `proc_bsdinfo`（64 位 Darwin ABI，字段顺序固定）。
/// 字段必须与 C 结构逐项对齐，未直接读取的字段用于占位保持布局。
#[repr(C)]
#[allow(dead_code)]
struct ProcBsdInfo {
    pbi_flags: u32,
    pbi_status: u32,
    pbi_xstatus: u32,
    pbi_pid: u32,
    pbi_ppid: u32,
    pbi_uid: u32,
    pbi_gid: u32,
    pbi_ruid: u32,
    pbi_rgid: u32,
    pbi_svuid: u32,
    pbi_svgid: u32,
    rsvd1: u32,
    pbi_comm: [c_char; MAXCOMLEN + 1],
    pbi_name: [c_char; 2 * MAXCOMLEN + 1],
    pbi_nfiles: u32,
    pbi_pgid: u32,
    pbi_pjobc: u32,
    e_tdev: u32,
    e_tpgid: u32,
    ni_nice: i32,
    rsvd2: [u32; 2],
}

extern "C" {
    fn proc_listallpids(buffer: *mut c_void, buffersize: c_int) -> c_int;
    fn proc_pidinfo(
        pid: c_int,
        flavor: c_int,
        arg: u64,
        buffer: *mut c_void,
        buffersize: c_int,
    ) -> c_int;
    fn geteuid() -> u32;
    fn posix_spawn(
        pid: *mut c_int,
        path: *const c_char,
        file_actions: *const c_void,
        attrp: *const c_void,
        argv: *const *const c_char,
        envp: *const *const c_char,
    ) -> c_int;
    static environ: *const *const c_char;
}

// ---------------------------------------------------------------- Mach IPC

type MachPort = u32;
type KernReturn = c_int;
type MachVmAddress = u64;
type MachVmSize = u64;
type MachMsgTypeNumber = c_uint;
type VmProt = c_int;

const KERN_SUCCESS: KernReturn = 0;
const KERN_FAILURE: KernReturn = 5;
const MACH_PORT_NULL: MachPort = 0;
const VM_PROT_READ: VmProt = 0x01;
const VM_PROT_WRITE: VmProt = 0x02;
const VM_PROT_COPY: VmProt = 0x10;
const VM_REGION_BASIC_INFO_64: c_int = 9;

extern "C" {
    fn mach_task_self() -> MachPort;
    fn task_for_pid(target_tport: MachPort, pid: c_int, t: *mut MachPort) -> KernReturn;
    fn mach_port_deallocate(task: MachPort, name: MachPort) -> KernReturn;
    fn mach_vm_read_overwrite(
        target_task: MachPort,
        address: MachVmAddress,
        size: MachVmSize,
        data: MachVmAddress,
        outsize: *mut MachVmSize,
    ) -> KernReturn;
    fn mach_vm_write(
        target_task: MachPort,
        address: MachVmAddress,
        data: u64,
        data_cnt: MachMsgTypeNumber,
    ) -> KernReturn;
    fn mach_vm_protect(
        target_task: MachPort,
        address: MachVmAddress,
        size: MachVmSize,
        set_maximum: c_int,
        new_protection: VmProt,
    ) -> KernReturn;
    fn mach_vm_region(
        target_task: MachPort,
        address: *mut MachVmAddress,
        size: *mut MachVmSize,
        flavor: c_int,
        info: *mut c_void,
        info_cnt: *mut MachMsgTypeNumber,
        object: *mut MachPort,
    ) -> KernReturn;
}

// ---------------------------------------------------------------- helpers

fn c_string_field(field: &[c_char]) -> String {
    let bytes = field.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect::<Vec<_>>();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn bsd_info(pid: c_int) -> Result<ProcBsdInfo> {
    let mut info = ProcBsdInfo {
        pbi_flags: 0,
        pbi_status: 0,
        pbi_xstatus: 0,
        pbi_pid: 0,
        pbi_ppid: 0,
        pbi_uid: 0,
        pbi_gid: 0,
        pbi_ruid: 0,
        pbi_rgid: 0,
        pbi_svuid: 0,
        pbi_svgid: 0,
        rsvd1: 0,
        pbi_comm: [0; MAXCOMLEN + 1],
        pbi_name: [0; 2 * MAXCOMLEN + 1],
        pbi_nfiles: 0,
        pbi_pgid: 0,
        pbi_pjobc: 0,
        e_tdev: 0,
        e_tpgid: 0,
        ni_nice: 0,
        rsvd2: [0; 2],
    };
    let size = std::mem::size_of::<ProcBsdInfo>() as c_int;
    let got = unsafe {
        proc_pidinfo(
            pid,
            PROC_PIDTBSDINFO,
            0,
            &mut info as *mut ProcBsdInfo as *mut c_void,
            size,
        )
    };
    if got <= 0 || info.pbi_pid != pid as u32 {
        return Err(Error::ProcessNotFound {
            pid: pid.max(0) as u32,
        });
    }
    Ok(info)
}

/// `pbi_status` 对应 `<sys/proc.h>` 的 SIDL/SRUN/SSLEEP/SSTOP/SZOMB。
fn state_char(status: u32) -> char {
    match status {
        1 => 'I',
        2 => 'R',
        3 => 'S',
        4 => 'T',
        5 => 'Z',
        _ => '?',
    }
}

fn root_required(api: &'static str) -> Error {
    let permission = crate::permission_for(api)
        .map(RequiredPermission::Builtin)
        .unwrap_or(RequiredPermission::Builtin(PermissionClass::ProcessRead));
    Error::PermissionDenied {
        api,
        permission,
        detail: Some(
            "macOS task_for_pid requires root（请以 root 运行；CI 使用免密 sudo）".to_owned(),
        ),
    }
}

fn require_root(api: &'static str) -> Result<()> {
    if unsafe { geteuid() } == 0 {
        Ok(())
    } else {
        Err(root_required(api))
    }
}

fn task_port(pid: u64, api: &'static str) -> Result<MachPort> {
    let mut task = MACH_PORT_NULL;
    let kr = unsafe { task_for_pid(mach_task_self(), pid as c_int, &mut task) };
    if kr == KERN_SUCCESS {
        return Ok(task);
    }
    if kr == KERN_FAILURE {
        return Err(root_required(api));
    }
    Err(Error::Io(format!(
        "task_for_pid(pid={}) 失败: kr={}",
        pid, kr
    )))
}

// ---------------------------------------------------------------- 后端接口

pub(crate) fn list_processes() -> Result<Vec<ProcessInfo>> {
    let count = unsafe { proc_listallpids(ptr::null_mut(), 0) };
    if count <= 0 {
        return Ok(Vec::new());
    }
    let mut pids = vec![0i32; count as usize + 32];
    let n = unsafe {
        proc_listallpids(
            pids.as_mut_ptr() as *mut c_void,
            (pids.len() * std::mem::size_of::<c_int>()) as c_int,
        )
    };
    if n <= 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for &pid in &pids[..n as usize] {
        if pid <= 0 {
            continue;
        }
        // 枚举期间进程可能退出；跳过即可，不把一个进程的失败变成整体失败。
        if let Ok(info) = bsd_info(pid) {
            let name = if info.pbi_name[0] != 0 {
                c_string_field(&info.pbi_name)
            } else {
                c_string_field(&info.pbi_comm)
            };
            out.push(ProcessInfo {
                pid: pid as u32,
                name,
            });
        }
    }
    out.sort_by_key(|p| p.pid);
    Ok(out)
}

pub(crate) fn check_attach(pid: u32) -> Result<()> {
    // 与 Linux 对称：先确认进程存在，再检查 root；顺序保持「权限 → 句柄 → 系统调用」。
    let _ = bsd_info(pid as c_int)?;
    require_root("host::attach")
}

pub(crate) fn handle_stat(pid: u64) -> Result<String> {
    let info = bsd_info(pid as c_int)?;
    Ok(format!(
        "pid={} state={} name={}",
        info.pbi_pid,
        state_char(info.pbi_status),
        c_string_field(&info.pbi_comm)
    ))
}

pub(crate) fn read_memory(pid: u64, addr: u64, len: usize) -> Result<Vec<u8>> {
    if len == 0 {
        return Ok(Vec::new());
    }
    require_root("__handle_read")?;
    let task = task_port(pid, "__handle_read")?;
    let result = (|| {
        if addr == 0 {
            // 与 Linux 的 `/proc/<pid>/stat` 约定对齐：返回进程信息头文本。
            let mut bytes = handle_stat(pid)?.into_bytes();
            bytes.truncate(len);
            return Ok(bytes);
        }
        let mut buf = vec![0u8; len];
        let mut read: MachVmSize = 0;
        let kr = unsafe {
            mach_vm_read_overwrite(
                task,
                addr,
                len as MachVmSize,
                buf.as_mut_ptr() as MachVmAddress,
                &mut read,
            )
        };
        if kr != KERN_SUCCESS {
            return Err(Error::Io(format!(
                "mach_vm_read_overwrite(addr={:#x}, len={}) 失败: kr={}",
                addr, len, kr
            )));
        }
        buf.truncate((read as usize).min(len));
        Ok(buf)
    })();
    unsafe {
        mach_port_deallocate(mach_task_self(), task);
    }
    result
}

pub(crate) fn write_memory(pid: u64, addr: u64, data: &[u8]) -> Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    if data.len() > u32::MAX as usize {
        return Err(Error::InvalidArgument("写入长度超过 mach_vm_write 上限".to_owned()));
    }
    require_root("__handle_write")?;
    let task = task_port(pid, "__handle_write")?;
    let result = (|| {
        // 查询包含 addr 的区域及其原始保护属性，写完后恢复，避免遗留可写页。
        let mut region_addr = addr;
        let mut region_size: MachVmSize = 0;
        let mut info = [0u32; 16];
        let mut info_count = info.len() as MachMsgTypeNumber;
        let mut object: MachPort = MACH_PORT_NULL;
        let region_kr = unsafe {
            mach_vm_region(
                task,
                &mut region_addr,
                &mut region_size,
                VM_REGION_BASIC_INFO_64,
                info.as_mut_ptr() as *mut c_void,
                &mut info_count,
                &mut object,
            )
        };
        let original: Option<VmProt> = if region_kr == KERN_SUCCESS {
            Some(info[0] as VmProt)
        } else {
            None
        };
        if object != MACH_PORT_NULL {
            unsafe {
                mach_port_deallocate(mach_task_self(), object);
            }
        }

        let mut protected = false;
        if let Some(prot) = original {
            let kr = unsafe {
                mach_vm_protect(
                    task,
                    region_addr,
                    region_size,
                    0,
                    prot | VM_PROT_WRITE | VM_PROT_COPY,
                )
            };
            protected = kr == KERN_SUCCESS;
        }

        let write_kr = unsafe {
            mach_vm_write(
                task,
                addr,
                data.as_ptr() as u64,
                data.len() as MachMsgTypeNumber,
            )
        };

        if protected {
            unsafe {
                mach_vm_protect(task, region_addr, region_size, 0, original.unwrap_or(VM_PROT_READ));
            }
        }
        if write_kr != KERN_SUCCESS {
            return Err(Error::Io(format!(
                "mach_vm_write(addr={:#x}, len={}) 失败: kr={}",
                addr,
                data.len(),
                write_kr
            )));
        }
        Ok(())
    })();
    unsafe {
        mach_port_deallocate(mach_task_self(), task);
    }
    result
}

pub(crate) fn inject_library(_pid: u64, _path: &str) -> Result<()> {
    Err(Error::UnsupportedPlatform {
        api: "inject::library",
        detail: "macOS 无远程库加载机制（SIP 限制），无计划支持".to_owned(),
    })
}

pub(crate) fn spawn_process(path: &str) -> Result<u32> {
    let cpath = CString::new(path)
        .map_err(|_| Error::InvalidArgument("可执行文件路径含 NUL 字节".to_owned()))?;
    let argv = [cpath.as_ptr(), ptr::null()];
    let mut pid: c_int = 0;
    let rc = unsafe {
        posix_spawn(
            &mut pid,
            cpath.as_ptr(),
            ptr::null(),
            ptr::null(),
            argv.as_ptr(),
            environ,
        )
    };
    if rc != 0 {
        return Err(Error::Io(format!(
            "posix_spawn '{}' 失败: errno={}",
            path, rc
        )));
    }
    Ok(pid as u32)
}

/// macOS 单元测试：BSD 状态映射与 C 字符串解析（不依赖 root）。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_char_covers_bsd_states() {
        assert_eq!(state_char(1), 'I');
        assert_eq!(state_char(2), 'R');
        assert_eq!(state_char(3), 'S');
        assert_eq!(state_char(4), 'T');
        assert_eq!(state_char(5), 'Z');
        assert_eq!(state_char(99), '?');
    }

    #[test]
    fn c_string_field_stops_at_nul() {
        let mut field: [c_char; 4] = [0; 4];
        field[0] = b'a' as c_char;
        field[1] = b'b' as c_char;
        assert_eq!(c_string_field(&field), "ab");
        let empty: [c_char; 4] = [0; 4];
        assert_eq!(c_string_field(&empty), "");
    }
}
