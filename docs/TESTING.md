# 回归测试矩阵（大盘加固）

> 本文件拍板 Injex 回归矩阵的平面、各功能面在三端的验证口径，以及 01~30 号示例索引。
> 本轮为收官加固，不开新功能；不动任何挂账（ISSUE-36/37/38、显式 `align(N)`）。

## 1. 矩阵平面

- **后端平面**：native（Windows 实跑可执行）/ 解释器（`injex run`）/ WASM（`-m pkg` + `injex-runtime`）。
- **功能面**：宏库 / FFI / 函数值 / 窗口 / 宽字符 / DLL / 包管理 / CLI 工具。
- **判定口径**：每格为「实跑」「三端到齐」「诊断锁定」或「仅 native」。

| 功能面 | native | 解释器 | WASM | 主要 fixture |
| --- | --- | --- | --- | --- |
| 宏库 / 零配置 import | 实跑 | 三端到齐 | 三端到齐 | `first_batch_libs_smoke`、`stdlib_zero_config_smoke` |
| 基础语言 / 控制流 / 异常 | 实跑 | 三端到齐 | 三端到齐 | `math_builtins_smoke`、`exception_match_bits_smoke` 等 |
| WinApi 撤载原语 | 实跑 | 撤载警告锁定 | 撤载警告锁定 | `18_winapi_probe.ix`、`winapi_smoke.rs` |
| extern fn / FFI 回调 | 实跑 | 诊断锁定 | 诊断锁定 | `extern_fn_smoke`、`winapi_callback_smoke`、`26`、`30` |
| 函数值（ISSUE-34） | 实跑 | 诊断锁定 | 诊断锁定 | `25_fnval.ix`、`ffi_finale_smoke.rs` |
| 窗口 / GDI（22/29） | 仅 native 实跑 | 诊断锁定 | 诊断锁定 | `window_smoke.rs`、`bindings_smoke.rs` |
| 宽字符 W 系列（23） | 仅 native 实跑 | 诊断锁定 | 诊断锁定 | `window_smoke.rs`（`wide_probe`） |
| DLL 导出/导入（24） | 仅 native 实跑 | 诊断锁定 | 诊断锁定 | `dll_smoke.rs` |
| 绑定生成器（27） | 实跑 | 诊断锁定 | 诊断锁定 | `bindgen_smoke.rs` |
| 包管理依赖（30） | 实跑 | 诊断锁定 | 诊断锁定 | `package_smoke.rs` |

- **窗口 / GDI / DLL 仅 native 实跑**：涉及真实 Win32 窗口/消息循环/PE 导出表，解释器与 WASM 不做等价透传，
  只锁诊断文本；无桌面会话（CI / 非 Console）时 native 实跑子用例跳过并打印中文说明，诊断锁定仍执行。
- **其余面三端到齐或诊断锁定**：纯语言面三端输出逐字一致；涉及 `extern fn` / 函数值的面在解释器与 WASM
  锁中文诊断文本，防文案漂移。

## 2. 诊断文本快照（22~30 号）

`diagnostic_snapshot_smoke.rs` 逐字锁定 22~30 号在解释器与 WASM 的输出/诊断：
- 撤载警告类（18）：`injex: 警告: WinApi 原语 'ffi_winapi_available' 仅 Windows native exe 支持，已取消调用`。
- `extern fn` 诊断类（22/23/26/28/29/30）：含 `extern fn 仅 native 后端支持` 与对应入口符号名。
- 函数值诊断类（25）：`函数值仅 native 后端支持`。
- `--dll` 诊断类（24）：`--dll 仅 native 后端支持；当前后端：<backend>`。

## 3. CLI 失败路径断言

每个 CLI 子命令至少一条「坏输入 → 中文诊断」断言：

| CLI | 失败路径 | 锁定诊断 |
| --- | --- | --- |
| `injex bindgen` | `#ifdef` / 函数式宏 / C++ 类 / 未知类型 | 不支持条件编译 / 不支持函数式宏 / 不支持的 C++ 构造 / 未映射的 C 类型 |
| `injex pack-libs` | 不存在的 `--src` | 源库根目录不存在 |
| `injex build --dll` | 解释器 / WASM 后端 | `--dll 仅 native 后端支持` |
| `injex build` | 缺包依赖 / 版本不符 | 的依赖 '...' 未找到 / 版本不符：需要 ...，实际 ... |

## 4. 性能护城河（轻量）

`perf_guard_smoke.rs` 以代表性编译负载（`check` 示例 01~07）的总耗时作上界断言，
基线约 500ms，上界 2000ms（4 倍宽松阈值，抗 CI 抖动、只拦数量级回归式劣化，不追求精确基准）；
阈值以常量记录，便于日后按硬件调整。

## 5. 示例编号-功能对照表（01~30）

| 编号 | 文件 | 功能面 |
| --- | --- | --- |
| 01 | `01_hello.ix` | Hello / print |
| 02 | `02_variables_types.ix` | 变量与基础类型 |
| 03 | `03_arithmetic.ix` | 算术与比较运算 |
| 04 | `04_functions.ix` | 函数、参数与递归 |
| 05 | `05_control_flow.ix` | if / else 与提前返回 |
| 06 | `06_while_loop.ix` | while 循环与累加 |
| 07 | `07_fizzbuzz.ix` | FizzBuzz（循环 + 分支） |
| 08 | `08_process_list.ix` | symbiosis 进程枚举 |
| 09 | `09_read_process.ix` | symbiosis 进程读取 |
| 10 | `10_windows_powershell.ix` | Windows symbiosis 演示（手动） |
| 11 | `11_first_batch_libs.ix` | 第一批纯宏库 |
| 17 | `17_stdlib_zero_config.ix` | 发布包零配置 import |
| 18 | `18_winapi_probe.ix` | WinApi 撤载对拍 |
| 19 | `19_extern_message_box.ix` | MessageBoxA 弹窗（手动） |
| 20 | `20_extern_get_std_handle.ix` | extern fn GetStdHandle |
| 21 | `21_winapi_callback.ix` | WndProc 回调通路 |
| 22 | `22_window.ix` | 窗口二期：真窗口 + 消息循环 |
| 23 | `23_wide_probe.ix` | UTF-16LE 宽字符往返 |
| 24 | `24_dll.ix` / `24_dll_host.ix` | DLL 导出 + 导入双向 |
| 25 | `25_fnval.ix` | 一等函数值（Vec<fn> + 间接调用） |
| 26 | `26_callback_ctx.ix` | 回调 + user_data 上下文 |
| 27 | `27_bindgen.ix` | bindgen 生成库实战 |
| 28 | `28_shellexecute.ix` | fastshell32 ShellExecuteA |
| 29 | `29_gditext.ix` | fastgdi WM_PAINT TextOutA |
| 30 | `30_package_dep.ix` | 包管理一层依赖解析 |
| 31 | `31_bindgen_ext.ix` | bindgen 扩展：enum + 函数指针 typedef 回调 |
| 32 | `32_inject.ix` | DllMain 注入实战（写标记文件，仅 native DLL） |
| 33 | `33_jvm_attach.ix` | JVM 附着 + JNI 反射 println（仅 native DLL） |

（编号 12~16 为历史规划预留，未占用。）
