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

## 5. 明确不做（新挂账）

- DLL 热卸载 / 重载（FreeLibrary 后的状态与重入语义）。
- 资源 DLL（版本资源、对话框/图标表）。
- 自定义 `DllMain` 入口（默认入口库内固定）。
- 绑定生成器（从 DLL 自动生成 `extern fn` 声明）。

## 6. 挂账状态

- 挂账④（DLL 产物配置/导出表）：**本轮关闭**。
- ISSUE-35（绑定生成器）、ISSUE-36（热卸载/资源 DLL/自定义 DllMain）：**开放**。
- ISSUE-32/33/34：FFI 收官轮已关闭；显式 `align(N)` 仍不做。
- 包管理格式：保持不动。
