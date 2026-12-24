# 后端与动态库（DLL）语义

> 本文件登记 native 后端动态库产物的最小语义面，关闭挂账④（DLL 产物配置/导出表）。
> 仅 Windows native exe/target 承诺实际产出 `.dll`；解释器 / WASM 维持明确中文诊断。

## 1. 导出面：`#[export]` 显式标注

默认**不导出**任何顶层函数，防止符号面爆炸（runtime、辅助函数、内建 stub 全部私有）。
只有顶层 `pub fn` 且带显式导出标注的符号才进入导出表：

```injex
#[export]
pub fn add(a: i32, b: i32) -> i32 {
    return a + b;
}

fn helper() -> i32 { return 0; } // 不导出
```

- 标注名定为 `#[export]`（与 `#[repr(C)]` 同属属性语法家族）。
- 必须同时是 `pub fn` 与 `#[export]`；缺一不可，否则不进导出表。
- 导出符号用源码函数名（C 命名，不做重载修饰）；导出函数签名限定为 C ABI 标量/指针，
  与 `extern fn` 一致。
- 非 `#[export]` 顶层 `fn` 仍作为模块内私有函数编译，不报导出相关错误。

## 2. 产物：`--dll` / `--shared`

native 后端新增产物目标，二者等价：

```sh
injex build examples/24_dll.ix --dll -o add.dll
injex build examples/24_dll.ix --shared -o add.dll
```

- 产物为 Windows PE DLL（clang `-shared` + LLVM `dllexport`，无需手写 `.def`）。
- DLL 配置由编译器管理，收回当年“产物配置封死”挂账。
- DLL 不要求 `fn main()`；无 main 时正常产出动态库。
- 默认入口（`DllMain`）由 CRT/库内固定提供，用户不自定义。

## 3. 三端纪律

| 后端 | `--dll` / `--shared` |
| --- | --- |
| Windows native | 产出 `.dll`，导出表只含 `#[export] pub fn` |
| 解释器 / WASM | 中文诊断：`--dll 仅 native 后端支持；当前后端：<backend>`，不生成产物 |

诊断文本新增并锁定；既有 `extern fn` / WinApi 撤载诊断文本不变。

## 4. 导入方向（回归，不新增功能）

一期已能通过 `extern fn` + `LoadLibraryA` / `GetProcAddress` 加载外部 DLL 并调用。
本轮只做回归对拍：双向验证“出 DLL + 进 DLL”，不新增动态加载语法糖或绑定生成器。

## 5. 注入实战节拍板（ISSUE-36 拆半：DllMain 先行）

### 5.1 DllMain 语义

- 支持 `#[export] pub fn DllMain(hinst: i64, reason: u32, reserved: i64) -> i32`：
  导出表含 `DllMain`，由 CRT 入口在 `DLL_PROCESS_ATTACH(=1)` 等时机调用；返回值即 `BOOL`（1=TRUE）。
- 用户**不写** `DllMain` 时，库内合成默认入口（返回 TRUE=1），保证导出表始终含 `DllMain`。
- 用户**写了** `DllMain` 则替换默认入口（INJECT 实战落点：在 `reason==1` 时写标记文件）。
- 签名不符报中文诊断（含行号）：`DllMain 签名须为 fn(i64, u32, i64) -> i32`。

### 5.2 Windows 纪律（明确不做）

- `DllMain` 内遵循 Windows loader lock 纪律：**不调用** `LoadLibrary` / `LoadLibraryEx` /
  `CreateProcess` / `MessageBoxW` 等可能触发 loader 重入或阻塞的 API；仅做轻量标记写入。
- 注入器（CreateProcess + 远程线程）是宿主侧手测工具，不进 CI；CI 无桌面走 skip + 导出表断言。

### 5.3 产物依赖检查（实测结论）

实测基线（`examples/24_dll.ix --dll`，`dumpbin /DEPENDENTS`）：仅 `KERNEL32.dll`，
导出表含默认入口 `DllMain` + `#[export] pub fn`（`add`）。允许依赖面：`KERNEL32.dll`（CRT 基础运行所需），
不得出现额外 DLL（如 `USER32`/`GDI32`/`SHELL32`）；链接选项仅 `-shared`，
不为 DLL 追加 `-luser32/-lgdi32/-lshell32`（那三项只给 Exe）。release 体检以 dumpbin 断言该面。

### 5.4 本机注入手测记录（不进 CI）

- 目标 DLL：`examples/32_inject.ix --dll` → `inject32.dll`，导出 `DllMain` + `injected_ping`，依赖仅 `KERNEL32.dll`。
- loader：宿主侧 C 程序 `CreateProcessA(CREATE_SUSPENDED)` + `VirtualAllocEx`/`WriteProcessMemory`
  + `CreateRemoteThread(LoadLibraryA)` + `ResumeThread`，注入 `ping.exe -n 3 127.0.0.1`。
- 结果：`DllMain` 在 `reason==DLL_PROCESS_ATTACH(1)` 写标记文件
  `C:\Windows\Temp\injex_inject.marker` 内容 `injex-injected`，手测通过（MARKER_OK）。
- CI 无桌面/无注入权限时不跑注入，改由 `dllmain_smoke.rs` 断言导出表、依赖面与签名诊断。

## 6. 明确不做（继续挂账）

- DLL 热卸载 / 重载（FreeLibrary 后的状态与重入语义）。
- 资源 DLL（版本资源、对话框/图标表）。
- 绑定生成器（已由 ISSUE-35 关闭，见 `BINDGEN.md`）。

## 7. 挂账状态

- 挂账④（DLL 产物配置/导出表）：**本轮关闭**。
- ISSUE-35（绑定生成器）：已关闭；ISSUE-36 拆半：**DllMain 子账本轮关闭**，
  热卸载/资源 DLL 继续挂 ISSUE-36。
- ISSUE-32/33/34：FFI 收官轮已关闭；显式 `align(N)` 仍不做。
- 包管理格式：已关闭（ISSUE-37/38/39 见对应文档）。
