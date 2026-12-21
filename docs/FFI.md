# FFI：extern、函数值与 `#[repr(C)]`

> 本文件是 FFI 三合一总纲：`extern fn` 声明、函数值传参、`#[repr(C)]` 布局。
> 承诺后端：仅 Windows native exe 实际调用外部函数；其它后端保持既有诊断/撤载文本。

## 1. `extern fn` 声明

```injex
extern fn GetStdHandle(which: i32) -> i64;
extern fn RegisterClassA(lpfnWndProc: fn(i64, i32, i64, i64) -> i64) -> i32;
```

- 顶层声明，无函数体；链接目标由符号名对应到 Win32 导入库。
- 第一期支持标量、`string`/指针与函数指针参数。
- 非 native 后端遇到 `extern fn` 报 IR 中文诊断：
  `extern fn 仅 native 后端支持：<names>；当前后端：<backend>`；不生成 LLVM 校验原文。
- ANSI 字符串指针仅支持 ASCII；宽字符/W 系列与编码转换见 ISSUE-31，顺延。

## 2. 函数值传参

### 2.1 本轮语义

函数值来自**顶层 `fn` 名字**，表示裸 C 函数指针，不带闭包捕获：

```injex
fn WndProc(hwnd: i64, msg: i32, wparam: i64, lparam: i64) -> i64 {
    return 0i64;
}

extern fn RegisterClassA(lpfnWndProc: fn(i64, i32, i64, i64) -> i64) -> i32;

fn main() {
    let ok: i32 = RegisterClassA(WndProc);
}
```

- 允许把顶层 `fn` 作为值传给 `extern fn` 的函数指针参数。
- 允许作为 `#[repr(C)]` struct 的函数指针字段（如 `WNDCLASSA.lpfnWndProc`）。
- **最小实现优先**：本轮不支持 Injex 内部函数间把函数值作为普通一等值互传；
  只有期望类型明确为 `fn(...) -> T` 的位置接受函数名。
- 带捕获的闭包传 FFI 明确不支持；命中时给中文诊断并登记挂账。

### 2.2 签名检查

传给 extern 的函数值必须签名完全匹配。若不匹配，IR 阶段报中文诊断，只写事实：

```text
函数值签名不匹配：期望 fn(i64, i32, i64, i64) -> i64，实际 WndProc: fn(i64, i32) -> i64
```

- 期望签名来自 extern 形参或 `repr(C)` 字段声明。
- 实际签名来自顶层 `fn` 的参数类型与返回类型。
- 不做自动转换、不按名字猜偏好。

## 3. `#[repr(C)]` 布局（最小版）

### 3.1 语法

```injex
#[repr(C)]
struct WNDCLASSA {
    style: i32,
    lpfnWndProc: fn(i64, i32, i64, i64) -> i64,
    cbClsExtra: i32,
    cbWndExtra: i32,
    hInstance: i64,
    hIcon: i64,
    hCursor: i64,
    hbrBackground: i64,
    lpszMenuName: string,
    lpszClassName: string,
}
```

- 只作用于 `struct` / `class` 顶层定义；其它位置出现该属性按语法错误拒绝。
- 未标注 `#[repr(C)]` 的 struct 保持 Injex 内部规范槽位布局，不承诺 C 兼容。
- 未标注 `repr(C)` 的 struct 禁止传给 extern；命中时 IR 阶段报中文诊断：
  `未标注 repr(C) 的 struct 禁止传 extern：Name`。

### 3.2 布局规则（MSVC x64 C 规则）

字段按声明顺序排列；每个字段放在满足其自然对齐的下一个偏移；结构体整体大小补齐到
成员最大对齐。

| Injex 类型 | C 对应 | 大小 | 对齐 |
| --- | --- | --- | --- |
| `u8` | `unsigned char` | 1 | 1 |
| `i32` | `int` / `UINT` | 4 | 4 |
| `i64` | `long long` / 句柄 | 8 | 8 |
| `f64` | `double` | 8 | 8 |
| `string` | `char*` | 8 | 8 |
| `fn(...) -> T` | 函数指针 | 8 | 8 |
| `#[repr(C)] struct` | C struct | 由自身布局决定 | 自身最大成员对齐 |

尾部 padding 计入 `size_of`。嵌套 `repr(C)` struct 作为成员时，对齐取其自身最大成员对齐。
`bool`、`Vec<T>`、自创标量与未标注 `repr(C)` 的 struct 不进入 C ABI 布局，本轮禁止作为
`repr(C)` 字段或 extern 传值类型。

### 3.3 显式对齐

`align(N)` 本轮不做，登记挂账。现有 `#[repr(C)]` 只表达“按 C 规则自动排布”，不覆盖编译器默认对齐。

## 4. 三端行为

| 后端 | `extern fn` | 函数值/`repr(C)` |
| --- | --- | --- |
| Windows native exe | 实际调用 Win32 | 裸 C 函数指针 + C 布局 |
| 解释器 / WASM / 其它 native | 既有“仅 native 后端支持”诊断或撤载警告，文本不变 | 不提供等价透传 |

本轮不改 `extern_fn_smoke.rs` 与 `winapi_smoke.rs` 已锁定的诊断/警告文本。

## 5. 挂账

- 显式 `align(N)` 属性。
- 带捕获的闭包传 FFI。
- 宽字符 / W 系列 API 与 UTF-8/UTF-16 编码转换（ISSUE-31 顺延）。
- Injex 内部函数值一等公民（let/return/普通互传）。
- 窗口应用层完整 UI 与消息循环（窗口第二期后续）。

## 6. 本轮验收边界

本轮只做到“两账已清”的验证通路：`examples/21_winapi_callback.ix` 把一个 Injex `fn` 作为 `WndProc` 注册，
创建 message-only 窗口，投递并分发一条 `WM_USER` 消息，回调写出 `callback` 标记；
`winapi_callback_smoke.rs` 在 Windows native exe 实跑并断言该标记，解释器/WASM 仍断言既有 extern 诊断。
不做完整窗口 UI 或完整消息循环。
