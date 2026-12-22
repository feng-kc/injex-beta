# ext 库总纲（单后端承诺与库内自撤）

> 本文件登记 WinApi 轮阶段 A 结论与 ext 系列的长期纪律。
> 首个落地库：`libs/ext/windows/winapi.ix`（`import "ext/windows/winapi";`）。

## 1. 阶段 A：最小 FFI 需求澄清

### 1.1 WinApi 最小可用面需要什么

以 `MessageBoxA` / `GetStdHandle` 级别为目标，最小调用机制只需要：

1. 编译器内建原语承载外部符号调用（签名在 IR 定型，三端各自实现）；
2. 参数与返回限定为纯标量 + `i64` 句柄：`i32` / `i64` / `string` / `bool` 中，
   指针统一以 `i64` 句柄或 native 侧 `i8*` 承载，Win32 `BOOL` 用 `i32` 而非 `i1`；
3. native exe 链接阶段追加 Win32 导入库（`-luser32` / `-lkernel32`）；
4. 运行时/编译期能力探测，非承诺后端返回撤载值并警告。

不需要通用 `extern` 语法、动态加载、call conv 参数或用户自定义 ABI。

### 1.2 两问结论

| 问题 | 结论 | 依据 |
| --- | --- | --- |
| FFI 原语是否被布局 v2 卡住？ | **不卡** | 布局 v2 只针对 struct/Vec 字段物理布局；标量尺寸固定，指针以 `i64` 句柄承载，不进入 `canonical_layout`。避开 `Str` 当指针与 `Bool` 当 Win32 BOOL。 |
| WinApi 库形态：宏库够不够？ | **宏库够用** | `.ixlib` 只存宏 token 流；WinApi 调用做成编译器内建原语后，宏库只需包装内建名。若库要自带外部声明/函数体，才需要格式 v2。 |

两项均不卡，故直接进入阶段 B。

## 2. 最小 FFI 原语

| 原语 | 签名 | 承诺 |
| --- | --- | --- |
| `ffi_winapi_available()` | `() -> bool` | Windows native exe 返回 `true`；其它端返回 `false` 并警告 |
| `ffi_win_get_std_handle(which: i32)` | `(i32) -> i64` | Windows native exe 调 `GetStdHandle`；其它端返回 `0` 并警告 |
| `ffi_win_message_box_a(text, caption, flags)` | `(string, string, i32) -> i32` | Windows native exe 调 `MessageBoxA`；其它端返回 `0` 并警告 |

三端行为表：

| 后端 | 行为 | 对拍目标 |
| --- | --- | --- |
| native exe（Windows） | 实际调用 Win32；链接 `user32`/`kernel32` | 调用结果与句柄有效性 |
| native exe（非 Windows） | 编译期警告，降级为撤载常量 | 撤载行为 |
| 解释器 | 运行期警告，取消调用，返回 `false`/`0` | 撤载行为 |
| WASM / `.injx` | 编译期警告，降级为撤载常量 | 撤载行为 |

## 3. ext 库纪律

1. **单后端承诺**：ext 库可以只承诺一个后端；承诺之外的后端必须走明确的撤载路径，不得静默失败或硬错误。
2. **库内自撤**：每个 ext 库提供 `available!` 或等价 probe；调用方先探测再使用 API。
3. **警告可见**：非承诺后端必须输出 `injex: 警告: ...`；警告走 stderr，不污染 stdout。
4. **标量 + i64 句柄**：ext FFI 不传 struct/Vec 按值；需要指针时用 `i64` 句柄，避免布局 v2。
5. **不新增 API 面**：本轮只落地 WinApi 最小面；通用 extern、动态加载、call conv、格式 v2 均挂账。

## 4. WinApi 用法

```injex
import "ext/windows/winapi";

fn main() {
    if (winapi::available!()) {
        let h: i64 = winapi::get_std_handle!(-11); // STD_OUTPUT_HANDLE
        if (h != 0i64) { print("called"); }
    } else {
        print("skipped");
    }
}
```

搜索与运行（库 = `.ix` 源码）：

```sh
injex run examples/18_winapi_probe.ix --lib-path <repo>/libs
```

`winapi::message_box_a!(text, caption, flags)` 同样受 `available!` 约束；本轮 smoke 不实际弹窗，
只覆盖 `GetStdHandle` 级安全调用与三端撤载行为。

## 5. fastwinapi：真窗口 + 最小消息循环

`libs/ext/windows/fastwinapi.ix` 是窗口二期源码库：15 个核心 Win32 声明 + `MessageBoxA` 便利壳，
`WNDCLASSEX` / `MSG` / `POINT` / `RECT` 四个 `#[repr(C)]` struct，并提供：

- `default_wndproc(...)`：默认 WndProc，`WM_CLOSE → DestroyWindow + PostQuitMessage(0)`；用户可覆盖。
- `run_message_loop(wndproc)`：注册类、创建 240x120 真窗口、显示、投递 `WM_USER` 标记与 `WM_CLOSE`，
  跑 `GetMessageA → TranslateMessage → DispatchMessageA` 最小消息循环。
- `message_box(text, caption, flags)`：ANSI `MessageBoxA` 便利壳。

最小用法：

```injex
import "ext/windows/fastwinapi";

fn WndProc(hwnd: i64, msg: u32, w: i64, l: i64) -> i64 {
    if (msg == 1024) { print("callback"); return 0i64; }
    return fastwinapi::default_wndproc(hwnd, msg, w, l);
}

fn main() {
    let code: i32 = fastwinapi::run_message_loop(WndProc);
    print(code);
}
```

完整示例见 `examples/22_window.ix`；库外 API（如 `ExitProcess`）由 demo 自己声明，保留通式断言点。
解释器 / WASM 维持既有 `extern fn` 诊断；无桌面环境 smoke 跳过 native 实跑并打印中文说明。

## 6. 挂账

- 通用 `extern` 语法增强：动态库加载、call conv 参数、按库名自动链接（第一期只做静态 `extern fn` + 标量/指针）。
- `Bool` / `Str` 直接作为 Win32 ABI 类型（需 ABI 与布局 v2 拍板）。
- 宽字符 / W 系列 API 与 UTF-8/UTF-16 编码转换；第一期只做 ANSI 字符串指针且仅 ASCII（ISSUE-31）。
- ext 库自带函数体 / 外部声明走 `.ix` 源码库；包管理格式另立挂账。
- macOS/Linux native 的真实平台 API 库（如 X11/WinApi 对标能力）。

### 窗口第二期入场券（已完成）

1. **函数值/闭包传参**：顶层 `fn` 作为裸 C 函数指针，签名检查在 IR 阶段完成；带捕获闭包仍挂 ISSUE-33。
2. **C ABI 结构体布局**：`#[repr(C)]` 已按 MSVC x64 C 规则落地；显式 `align(N)` 仍挂 ISSUE-32。

窗口二期只做 ANSI/ASCII；宽字符 / W 系列 API 仍封死（ISSUE-31）。
