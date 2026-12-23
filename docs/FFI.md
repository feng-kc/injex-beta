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
| `u16` | `WORD` / `wchar_t` 单元 | 2 | 2 |
| `u32` | `UINT` / `DWORD` | 4 | 4 |
| `i32` | `int` / `UINT` | 4 | 4 |
| `i64` | `long long` / 句柄 | 8 | 8 |
| `f64` | `double` | 8 | 8 |
| `string` | `char*` | 8 | 8 |
| `*const T` / `*mut T` | C 指针 | 8 | 8 |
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

## 5. 宽字符与 W 系列

**方案拍板**：采用 `L"..."` 编译期 UTF-16LE 字面量，不采用通用 `utf16()` 转换内建；与 C 直觉一致。

```injex
let title: *const u16 = L" Injex 窗口 ";
```

- `L"..."` 在 IR 阶段 UTF-8 → UTF-16LE 编码，写入宽字符串池；代理对按 Unicode 规则生成。
- 非法序列（无法编码为合法 UTF-16 单元序列）给 IR 中文诊断，不生成产物。
- `fastwinapi` 提供 `utf8_to_utf16le` / `utf16le_to_utf8` 库内函数，供动态文本转换；
  两者只承诺 Windows native exe，解释器 / WASM 诊断文本不变。
- W 系列：`RegisterClassExW` / `CreateWindowExW` / `GetMessageW` / `DispatchMessageW` /
  `MessageBoxW` 与 `WNDCLASSEXW`；`TranslateMessage` 无 W/A 变体，沿用原名。
  A 系列保留，但 WinApi 推荐 W 系列。
- 中文标题 / 文本必须走 W 系列；ANSI 系列仍仅 ASCII。

## 6. 三账语义拍板（ISSUE-32/33/34）

### 6.1 ISSUE-32：extern 回调生命周期与 trampoline 所有权

- **trampoline 形态**：传给 `extern fn` 的回调是顶层无捕获 `fn` 的静态函数地址（裸 C 函数指针），
  由代码生成器在模块加载期绑定；所有权归 Injex 编译产物，存活期 = 宿主模块存活期（进程级静态），
  不随任何调用栈帧回收。
- **生命周期规则**：回调指针的存活期不得超过宿主模块；顶层 `fn` 无捕获，天然不持有栈上局部变量引用，
  因此宿主异步/延时回调（如 `SetTimer`、`EnumWindows`）不会悬垂。
- **编译期检查**：`extern fn` 形参类型为 `fn(...)` 时，实参必须是顶层 `fn` 名（FuncAddr）。
  若传入局部函数指针变量或复杂表达式，给 IR 中文诊断
  `extern 回调形参要求顶层 fn 的静态函数地址`，禁止存活期/所有权不明的指针越过 ABI。
- **宿主契约**：用户需保证宿主在模块存活期内调用回调；模块卸载后的回调不在本轮承诺范围（见 ISSUE-36）。

### 6.2 ISSUE-33：捕获闭包过 FFI 最小面

- **拍板**：**不支持真捕获闭包直接过 C ABI**。C ABI 无闭包对象/隐藏环境指针语义，强行透传会破坏与 Win32 等宿主的互操作，保持 ABI 干净。
- **推荐形态（C 风格 `user_data`）**：把捕获状态显式打包为上下文，经额外 `user_data` 指针/句柄形参传给宿主；
  回调仍是无捕获顶层 `fn`，其形参含 `user_data`，在回调体内显式解引用上下文读写标记。
- **通路**：复用第二轮的顶层 `fn` 函数值（作为裸函数指针）+ DLL 轮的 `IndirectCall`（回调内经上下文分派）。
  捕获语义由用户用 `user_data` 显式建模，编译器不生成隐式闭包 trampoline。

### 6.3 ISSUE-34：库内一等函数值（纯语言层）

- `fn(...) -> T` 是合法类型，可用于 `let` 类型标注、`Vec<fn(...)>` 元素、函数形参与返回值。
- 顶层 `fn` 名在期望 `fn(...)` 类型的上下文里求值为函数指针值（`FuncAddr`）。
- 函数值可存入 `Vec`、按索引取出、赋给局部变量并调用（`IndirectCall`）；签名在 IR 阶段校验，不匹配给中文诊断。
- **纯语言层**：不进入 DLL 导出表（导出表仍只认 `#[export] pub fn`），不改变 C ABI 签名规则。
- 解释 / WASM 维持中文诊断：`函数值仅 native 后端支持` / `间接调用仅 native 后端支持`（文本锁定）。

## 7. 挂账

- 绑定生成器（ISSUE-35）。
- DLL 热卸载 / 资源 DLL / 自定义 `DllMain`（ISSUE-36）。
- 包管理格式（版本/嵌套依赖）。

## 8. 本轮验收边界

本轮只做到“两账已清”的验证通路：`examples/21_winapi_callback.ix` 把一个 Injex `fn` 作为 `WndProc` 注册，
创建 message-only 窗口，投递并分发一条 `WM_USER` 消息，回调写出 `callback` 标记；
`winapi_callback_smoke.rs` 在 Windows native exe 实跑并断言该标记，解释器/WASM 仍断言既有 extern 诊断。
不做完整窗口 UI 或完整消息循环。
