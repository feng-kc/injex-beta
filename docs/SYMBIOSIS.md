# symbiosis 权限模型与平台后端

> 合法用途声明：symbiosis 仅面向软件调试、自动化测试、热更新与逆向学习等合法场景。
> 所有 API 默认拒绝，必须显式授权；禁止用于未授权访问。

## 1. 单一权威层与检查顺序

`injex-std` 是 API 签名、错误类别与权限映射表的唯一权威层；解释器（`-m run`）与
WASM runtime（`-m pkg`）只做参数/返回值适配。所有宿主 API 都按固定顺序执行：

```
权限检查 → 句柄校验/参数校验 → 平台系统调用
```

- 权限来自解释器 `--allow` 或包 `manifest.toml` 的 `[permissions]`；默认空集，全部拒绝。
- 句柄来自 `host::attach` / `host::spawn`，带 token 防伪造。
- 失败一律映射为同名内置异常，不 panic、不静默成功。

| API | 所需权限类 | 说明 |
| --- | --- | --- |
| `host::list` | `process_read` | 枚举进程 |
| `host::attach` | `process_read` | 校验目标并登记句柄 |
| `h.stat()` | `process_read` | 读取句柄对应进程的状态描述 |
| `h.read(addr, len)` | `process_read` | 读取目标进程内存 |
| `h.write(addr, data)` | `inject` | 写入目标进程内存 |
| `host::spawn` | `inject` | 启动进程并登记句柄 |
| `inject::library` | `inject` | 远程加载动态库 |
| `net::request` | `network` | HTTP GET（仅 `http://`） |

## 2. 平台后端分层

系统调用集中在 `crates/injex-std/src/backend/platform/`：

| 文件 | 实现 |
| --- | --- |
| `linux.rs` | `/proc/<pid>/comm`、`/proc/<pid>/mem`，`Command::spawn` |
| `windows.rs` | Win32 `OpenProcess` / `WriteProcessMemory` / `CreateRemoteThread(LoadLibraryW)` |
| `macos.rs` | libproc `proc_listallpids` / `proc_pidinfo`，Mach `task_for_pid` / `mach_vm_*`，`posix_spawn` |
| `unsupported.rs` | 其它 OS：不产生未授权访问，返回清晰错误 |

`backend/mod.rs::sys` 是当前平台的唯一分派入口；解释器、IR、runtime 不含平台条件。
`addr == 0` 的 `mem::read` 约定为「读进程信息头」：Linux 是 `/proc/<pid>/stat`，
macOS 是 `h.stat()` 的文本；这是便于无地址场景的约定，不是任意地址读取。

## 3. macOS：`task_for_pid` 权限模型

节 2 前置探针（`tests/macos/task_for_pid_probe.c`，CI 在 `macos-latest` 与
`macos-15-intel` 双架构实测）结论：

- 非 root 的 `task_for_pid` 对普通、suspended、`PT_TRACE_ME` traced 子进程均返回
  `kr=5 ((os/kern) failure)`；非 root 任意 attach **不可行**。
- root 下 `PLAIN` / `SUSPENDED` 的 `task_for_pid kr=0`、`mach_vm_region kr=0`、
  `mach_vm_read_overwrite kr=0`（读到 16 字节）。

因此 macOS 后端行为：

1. `host::list` 用 libproc，**不需要 root**。
2. `host::attach(pid)` 先用 `proc_pidinfo` 校验进程存在；非 root 时返回
   `PermissionDenied`（message 含 `requires root`），不会登记一个后续必然失败的句柄。
3. `mem::read` / `mem::write` 先检查 euid，再取 task port；
   读用 `mach_vm_read_overwrite`，写先 `mach_vm_region` 取原保护属性，
   `mach_vm_protect` 临时放开后 `mach_vm_write`，最后恢复原保护并释放 port。
4. `h.stat()` 用 `proc_pidinfo(PROC_PIDTBSDINFO)`，返回
   `pid=<pid> state=<I|R|S|T|Z|?> name=<comm>`；这是与 Linux `/proc/<pid>/stat`
   不同的字段化描述，不是文件路径。
5. `host::spawn` 用 `posix_spawn`；后续内存操作仍受 root 限制。
6. `inject::library` 因 SIP 返回 `UnsupportedPlatform`
   （「macOS 无远程库加载机制（SIP 限制），无计划支持」），这是平台能力边界，不是缺陷。

`PermissionDenied` 保留固定类别前缀并附带宿主原因，便于 `catch e: PermissionDenied`
后打印 `requires root`。异常类与 ID 不变。

## 4. CI 验收

两个 macOS job（`macos` ARM64、`macos-intel` x86_64）除 build/test/clippy、
Mach-O 端到端与异常三后端护栏外，还覆盖：

- 权限拒绝：解释器与 WASM 输出一致，含 `process_read`。
- 非 root attach：`PermissionDenied` 且含 `requires root`。
- SIP 边界：`inject::library` 触发 `UnsupportedPlatform`，消息含 `SIP`。
- root 路径：免密 `sudo` 运行 `sym_granted.ix`，`list → attach → stat → read` 全链路
  在解释器与 WASM 均输出 `pid=1 state=...`。
- Mach 真实内存读取：`sudo` 运行探针，断言 `mach_vm_read_overwrite kr=0`。

一次性 `macos-probe` job 已在拿到双架构结论后移除；结论保留在
[`PROGRESS.md`](PROGRESS.md) 与本文。
