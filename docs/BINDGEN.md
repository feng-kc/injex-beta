# 绑定生成器（bindgen，ISSUE-35）

> 本文件拍板从手写 C 头文件生成 Injex `.ix` 源码库的最小语义面。
> bindgen 是**编译期工具**，与运行时后端无关，无三端问题；不引入新库格式。

## 1. 命令形态

```sh
injex bindgen header.h -o lib.ix
```

- 作为 `injex` 的子命令提供；`-o` 省略时输出到 `<header stem>.ix`。
- 输出为普通 `.ix` 源码库，消费者 `import "<lib>";` 后用库名命名空间访问，遵守既有源码库纪律。

## 2. 输入：最小 C 头解析面

只解析以下四类构造，逐条中文诊断不认识的声明（报行号与语法）：

| 构造 | 形态 | 映射 |
| --- | --- | --- |
| extern 函数声明 | `int add(int a, int b);` | `extern fn add(a: i32, b: i32) -> i32;` |
| 基本类型 | `void` `char` `short` `int` `long long` `unsigned char/short/int` `float` `double` | `Void` `u8` `u16` `i32` `i64` `u8` `u16` `u32` `f64` `f64`（指针见下） |
| `#define` 整数常量 | `#define NAME 123` / `#define NAME 0x10` | `const NAME: i32 = 123;` |
| `struct` 定义 | `struct Foo { int a; double b; };` | `#[repr(C)] struct Foo { a: i32, b: f64 }` |

- 指针类型 `T*` / `const T*` → `*mut T` / `*const T`；`char*` 保持 `*const u8`（不自动猜字符串）。
- 函数名、结构体名、常量名**直通 C 原名**，不做语义化重命名；调用方靠库名命名空间隔离。
- 忽略空白、行注释 `//` 与块注释 `/* ... */`、 `#pragma once`、 `#include` 行（跳过，不递归展开头文件）。

### 明确不支持（报中文诊断）

- `#ifdef` / `#ifndef` / `#if` / `#else` / `#endif` 等条件编译：报「不支持条件编译预处理指令」。
- 函数式宏 `#define F(x) ...`：报「不支持函数式宏」。
- C++ 类 / 模板 / 命名空间 / 方法：报「不支持的 C++ 构造」。
- 函数指针字段、数组字段、位域、union、typedef、enum、变长参数 `...`：报「暂不支持的声明语法」并指明行号。
- 未知类型名：报「未映射的 C 类型 '...'」。

以上均登记新挂账，不做完整 C 预处理器。

## 3. 输出：`.ix` 源码库

- 生成文件头注释标注来源头文件与生成方式；按出现顺序输出 `#[repr(C)] struct`、`const`、`extern fn`。
- 只产出声明（extern fn / repr(C) struct / const），无函数体，走源码库纪律；无新库格式。
- 命名直通，不自动语义化命名（自动语义化命名登记挂账）。

## 4. 明确不做（新挂账）

- 完整 C 预处理器（条件编译、宏展开、头文件递归）。
- C++ 类 / 模板 / 命名空间。
- 自动语义化命名（如匈牙利前缀剥离、大小写转换）。
- 复杂声明（函数指针字段、数组/位域、union、typedef、enum、变长参数）。

## 5. 挂账状态

- ISSUE-35（绑定生成器）：本轮关闭（最小面）。
- ISSUE-37（完整 C 预处理器 / C++ / 自动语义化命名 / 复杂声明）：**开放**（本轮新挂账）。
- ISSUE-36（DLL 热卸载/资源 DLL/自定义 DllMain）、包管理格式、显式 `align(N)`：保持不动。
