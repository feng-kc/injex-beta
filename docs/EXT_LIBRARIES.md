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

打包与搜索：

```sh
injex build --lib libs/ext/windows/winapi.ix -o <dir>/ext/windows/winapi.ixlib
injex run examples/18_winapi_probe.ix --lib-path <dir>
```

`winapi::message_box_a!(text, caption, flags)` 同样受 `available!` 约束；本轮 smoke 不实际弹窗，
只覆盖 `GetStdHandle` 级安全调用与三端撤载行为。

## 5. 挂账

- 通用 `extern` 语法增强：动态库加载、call conv 参数、按库名自动链接（第一期只做静态 `extern fn` + 标量/指针）。
- `Bool` / `Str` 直接作为 Win32 ABI 类型（需 ABI 与布局 v2 拍板）。
- 宽字符 / W 系列 API 与 UTF-8/UTF-16 编码转换；第一期只做 ANSI 字符串指针且仅 ASCII（ISSUE-31）。
- ext 库自带函数体 / 外部声明（`.ixlib` 格式 v2）。
- macOS/Linux native 的真实平台 API 库（如 X11/WinApi 对标能力）。

### 窗口第二期入场券

以下两项必须同时完成，才进入“真窗口 + 消息循环”：

1. **函数值/闭包传参**：`lpfnWndProc` 回调必需；当前语言无函数值，硬做会牵出语法拍板。
2. **C ABI 结构体布局**：`WNDCLASS` 按值传参必需；当前 struct 是 Injex 规范槽位（逻辑布局），
   与 Win32 物理布局不同，需要布局 v2 与 ABI 拍板。

第一期仅做 MessageBoxA 级别的标量 + ANSI 字符串指针调用（仅 ASCII），完全绕开结构体、回调与宽字符/W 系列 API。
