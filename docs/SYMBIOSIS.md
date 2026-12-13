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
  在解释器与 WASM 均输出 `pid=1 state=...`（本地真实 Mac）。
- Mach 真实内存读取：`sudo` 运行 `tests/macos/task_for_pid_probe.c`，断言
  `mach_vm_read_overwrite kr=0`，并做 `write → readback` 内容一致性实测。

### 4.1 容器/沙箱 runner 的环境限制（非缺陷）

`host::list` 依赖 OS 进程可见性。部分云 CI 的 macOS runner 在容器内运行，
PID 1 是受限 init、`proc_pidinfo` 无法枚举到普通子进程；此时 `list()` 返回空或受限列表，
`attach(1)` 先抛 `ProcessNotFound` 而非 `requires root`。**这是运行环境限制，不是 Injex 缺陷**。

`macos` job（namespace ARM64 runner）在 symbiosis 步骤开头用
`tests/sym_env_probe.ix` 取两项证据并写入 CI 日志：

1. 非 root 授权下 `host::list()` 的进程数；
2. `attach(1)` 的结果标记（`PID1_OK` / `PID1_NEEDS_ROOT` / `PID1_NOTFOUND` / `PID1_OTHER`）。

仅当"进程数为 0 **且** PID 1 信号为 `PID1_NOTFOUND`"同时成立时判定为沙箱。据此分级：

| 断言类别 | 真实 Mac（未检出沙箱） | 沙箱（有证据） |
| --- | --- | --- |
| 权限拒绝 / `PermissionDenied` 语义（含 `requires root`） | `list→attach` 路径断言 | 等价断言：`spawn` 后 `h.read`，root 门在 `task_for_pid` 之前 |
| `host::list` 空列表行为（interp == WASM） | 执行 | 执行（等价断言） |
| `spawn` / SIP 边界 | 执行 | 执行 |
| `list 枚举到子进程`的成功路径（`list→attach→stat` 输出 `pid=N`） | 全量执行 | 按证据跳过并打 `::warning` |
| `sudo` Mach `read/write` 链路（`task_for_pid`/`mach_vm_*`） | 硬断言 `kr=0` | 硬断言 `kr=0`（与进程枚举无关） |

沙箱中 `proc_pidinfo` 被整体拦截：不仅 PID 1，连当前进程 `spawn` 出来的子进程也会在
`attach` 的 `bsd_info` 阶段抛 `ProcessNotFound`，因此 `attach` 本身无法到达 `require_root`
分支。此时用 `spawn` 句柄的 `h.read` 断言同一权限语义——macOS 后端在 `task_for_pid`
之前先检查 root，因此该断言与进程枚举无关，无需跳过。

判据与每次探测结果都会打印进 CI 日志，跳过不是无条件的；`macos-intel`（GitHub-hosted，
PID 1 为 launchd）不启用此探测，始终全量断言。

一次性 `macos-probe` job 已在拿到双架构结论后移除；结论保留在
[`PROGRESS.md`](PROGRESS.md) 与本文。沙箱限制的登记与关闭条件见
[`KNOWN_ISSUES.md`](KNOWN_ISSUES.md) 的 macOS runner 条目。
