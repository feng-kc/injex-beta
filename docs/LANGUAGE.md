# Injex 语言规范

Injex 是一门通用编程语言，源码扩展名为 `.ix`。语法风格介于 Rust 与 Python 之间：简洁、有类型标注、表达式导向。

## 1. 词法

- 注释：`//` 行注释，直到行尾。
- 标识符：字母或下划线开头，后接字母、数字、下划线。
- 关键字（v0.3）：`let` `fn` `return` `if` `else` `while` `use` `struct` `impl` `true` `false`
- 类型关键字：`i32` `u8` `i64` `Vec` `f64`（预留） `bool` `string`
- 字面量：整数字面量（如 `42`）、u8 整数字面量（如 `0u8` ～ `255u8`）、i64 整数字面量（如 `0i64`）、字符串字面量（如 `"hello"`）、布尔字面量 `true` / `false`、Vec 字面量（如 `[1, 2, 3]`）。

## 2. 类型系统（v0.3）

| 类型 | 状态 | 说明 |
| --- | --- | --- |
| `i32` | 已支持 | 32 位有符号整数 |
| `u8` | 已支持 | 8 位无符号整数，范围 `0..=255` |
| `bool` | 已支持 | 布尔值 |
| `string` | 已支持 | UTF-8 字符串 |
| `i64` | 已支持 | 64 位有符号整数，字面量 `0i64`，上下文推断（见第 11 节） |
| `Vec<T>` | 已支持 | 动态数组，引用语义（见第 11 节） |
| 自定义 struct | 已支持 | 见第 9 节；值语义为 Copy，可绑定 impl 方法（第 10 节） |
| `f64` | 预留 | 尚未实现 |

**u8 与 i32 之间不做隐式转换**，必须显式调用内置函数：

```
let b: u8 = 200u8;
let n: i32 = u8_to_i32(b);
let b2: u8 = i32_to_u8(100);
```

`i32_to_u8` 对超出 `0..=255` 的值报错。整数字面量在 `let b: u8 = 5;` 这类上下文中可推断为 u8（仅限 `0..=255`），在 `let x: i64 = 5;` 上下文中推断为 i64。`u8` 与 `i32`、`i64` 之间均不做隐式转换。

变量声明必须带类型标注：

```
let x: i32 = 42;
```

## 3. 运算符

- 算术：`+` `-` `*` `/` `%`
- 比较：`==` `!=` `<` `>` `<=` `>=`
- 逻辑：`&&` `||` `!`

## 4. 函数与入口

- 函数声明：`fn name(param: Type, ...) -> ReturnType { ... }`
- 无返回值函数省略 `-> Type`。
- 程序入口为 `fn main()`。
- 返回语句：`return expression;`

示例：

```
fn add(a: i32, b: i32) -> i32 {
    return a + b;
}
```

## 5. 控制流

- `if condition { ... } else { ... }`
- `while condition { ... }`

条件表达式结果必须为 `bool`。

## 6. `use` 语句

用于导入模块。v0.3 仍为语法层接受、运行时忽略（`.ixlib` 库系统尚未实现，暂无实际导入语义）：

```
use symbiosis;
```

## 7. 内置函数

| 函数 | 说明 |
| --- | --- |
| `print(...)` | 输出到标准输出，可接受多个参数 |
| `u8_to_i32(x)` | `u8 -> i32` 显式转换（零扩展） |
| `i32_to_u8(x)` | `i32 -> u8` 显式转换；超出 `0..=255` 报错 |

## 8. 完整示例

```
// main.ix
use symbiosis;

let x: i32 = 42;

fn add(a: i32, b: i32) -> i32 {
    return a + b;
}

fn main() {
    if x > 10 {
        print("big");
    }
    print(add(x, 3));
}
```

## 9. struct（v0.3 阶段一）

struct 是用户自定义结构体。方法通过 `impl` 块绑定（见第 10 节）。

### 定义（仅顶层）

```
struct Process {
    pid: i32,
    name: string,
    tag: u8,
}
```

- 字段名 + 类型标注，逗号分隔；允许可选分号。
- 字段类型可以是 `i32` / `i64` / `bool` / `string` / `u8` / `Vec<T>` / 其它已定义的 struct。
- **不允许嵌套 struct 定义**；**禁止递归定义**（直接/间接，编译期报错并带行列号）。
- 重复 struct 名、重复字段、未知类型均在编译期拦截。

### 构造与字段访问

```
fn main() {
    let p: Process = Process { pid: 1, name: "init", tag: 3 };
    print(p.pid);        // 1
    print(p.name);       // init
    p.pid = 42;          // 字段写入（值拷贝后修改，不影响其它变量）
}
```

- 构造时必须提供**全部字段**，顺序可与声明不同（按字段名匹配）。
- 字段访问 `obj.field`，支持链式 `a.b.c`（字段为 struct 时）。

### 值语义（Copy）

v0.3 **无所有权系统**：struct 采用 **Copy 语义**。赋值、作为函数参数传入、作为返回值时，
都会**深拷贝**整个实例。因此：

```
let a: P = P { n: 1 };
let b: P = a;
b.n = 2;
print(a.n);   // 1
print(b.n);   // 2
```

struct 可作为函数返回值与参数：

```
fn make(pid: i32) -> Process {
    return Process { pid: pid, name: "unknown", tag: 7u8 };
}
```

### 后端支持

- **解释器**（`injex run`）与 **WASM 包**（`-m pkg` + `injex-runtime`）行为一致。
- WASM 后端用线性内存 bump 分配器实现 struct 实例（每字段 4 字节，`i64` 字段 8 字节对齐），
  `obj.field` 按字段类型编译为 `i32.load` / `i64.load`（base + offset）。堆区 64 KiB，
  越界会 trap（v0.3 无回收）。
- **原生后端**（`-m elf` / `-m exe`）暂不支持 struct：遇到 struct 指令会给出清晰错误，
  请改用 `-m pkg`。

## 10. impl 方法与 self（v0.3 阶段二）

struct 可以绑定 `impl` 块来定义方法（Rust 风格），**不支持继承 / 跨文件 impl / 泛型方法 / trait / 运算符重载**。

### 定义与调用

```
struct Counter { count: i32 }

impl Counter {
    // 关联函数（无 self）：用 :: 调用
    fn new(n: i32) -> Counter {
        return Counter { count: n };
    }

    // 方法（第一个参数为 self）：用 . 调用
    fn get(self) -> i32 {
        return self.count;
    }

    fn inc(self) -> Counter {
        self.count = self.count + 1;   // self 字段读写合法
        return self;                    // 返回自身副本合法
    }

    fn twice(self) -> i32 {
        return self.get() * 2;          // 方法互调
    }
}

fn main() {
    let c: Counter = Counter::new(5);
    print(c.get());                     // 5
    let c2: Counter = c.inc();          // c 不变，c2.count = 6
}
```

### 规则

- `impl` 只能与**同文件顶层**已定义的 struct 绑定；对未定义 struct 的 impl 编译期报错。
- 方法第一个参数必须是 `self`（可省略类型标注），且名为 `self`；否则编译期报错。
- `self` 为**按值传递**，与 struct 的 Copy 语义一致：方法内修改 `self` 的字段**不会影响调用方的原值**；
  如需取得修改后的状态，用 `return self;` 返回副本（如 `inc`）。
- `self.count` 字段访问 / 赋值与上一阶段一致；`self.get()` 方法互调合法。
- **关联函数（无 self）只能用 `Type::func(...)` 调用**；**方法（带 self）只能用 `obj.func(...)` 调用**。
  用错 `::` / `.` 会给出带行列号的编译期错误。
- 调用解析优先级：先查 impl 方法 / 关联函数，再查宿主 API（`host::list` 等保持不变）。
- 方法不存在时报 `struct 'X' 没有方法 'y'`，带行列号。

### 后端支持

- parser 校验通过后，将方法调用归一化为对内部修饰名（如 `__impl_Counter_get`）的普通函数调用；
  `self` 作为第一个实参传入。IR / 解释器 / WASM codegen 均复用普通函数路径，因此
  **解释器与 `-m pkg` + `injex-runtime` 行为完全一致**。
- 原生后端（ELF/EXE）的 struct 限制同第 9 节（暂不支持，请用 `-m pkg`）。

## 11. Vec\<T\> 与 i64（v0.3 阶段三）

- **`i64`**：64 位整数，字面量后缀 `0i64`；整数字面量在 `i64` 上下文自动推断。
- **`Vec<T>`**：动态数组，T 为 `i32`/`i64`/`u8`/`bool`/`string`/已定义 struct/嵌套 Vec。
  字面量 `[a, b, ...]`。**引用语义**：赋值/传参共享同一底层数据（与 struct 的 Copy 语义不同）。
  内置方法：`v.len() -> i32`、`v.get(i) -> T`、`v.push(x)`、`v.set(i, x)`。
  下标越界报运行时错误。WASM 后端用 `{ptr,len,cap}` 堆描述符实现；解释器用共享数据实现。
- 已知限制：WASM 的 `Vec.push` 不扩容（cap 固定为初始长度）；`print(i64)` 截断到低 32 位。

## 12. symbiosis 注入模块（v0.3 阶段三结构化 API）

预置 struct（用户无需定义）：

```
struct Process { pid: i64, name: string }
struct Handle  { pid: i64, id: i64 }   // 不透明，禁止 Handle { ... } 字面量
```

API（全部默认拒绝，需显式 `--allow`）：

| API | 签名 | 权限 |
| --- | --- | --- |
| `host::list()` | `() -> Vec<Process>` | `process_read` |
| `host::attach(pid)` | `(i64) -> Handle` | `process_read` |
| `h.stat()` | `(Handle) -> string` | `process_read` |
| `h.read(addr, len)` | `(Handle, i64, i64) -> Vec<u8>` | `process_read` |
| `h.write(addr, data)` | `(Handle, i64, Vec<u8>) -> void` | `inject` |
| `host::spawn(path)` | `(string) -> Handle` | `inject` |
| `inject::library(h, path)` | `(Handle, string) -> void` | `inject` |
| `net::request(url)` | `(string) -> string` | `network` |

旧 API（`host::list() -> string` 文本、`mem::read` 返回 hex、`mem::write`/`host::spawn` 返回 i32）已移除，无兼容层。

## 13. symbiosis 注入模块（v0.2 旧 API，已废弃）

> **合法用途声明**：symbiosis 模块仅面向软件调试、自动化测试、热更新与逆向学习等合法场景。所有 API 必须经过声明式权限检查，禁止用于未授权访问。

symbiosis 是 Injex 标准库中一等公民的注入/操控模块。当前已冻结的 API：

| API | 签名 | 所需 permission | 状态 |
| --- | --- | --- | --- |
| `host::list()` | `() -> string` | `process_read` | 已实现（Linux `/proc`） |
| `host::attach(pid)` | `(i32) -> i32`（句柄） | `process_read` | 已实现（登记句柄） |
| `mem::read(handle, addr, len)` | `(i32, i32, i32) -> string`（hex） | `process_read` | 已实现（Linux `/proc`） |
| `host::spawn(path) -> i32` | `(string) -> i32`（句柄） | `inject` | 已实现（`std::process::Command`） |
| `inject::library(handle, path)` | `(i32, string) -> void` | `inject` | 已实现（Windows LoadLibraryW；Linux 暂不支持） |
| `mem::write(handle, addr, data)` | `(i32, i32, string) -> void` | `inject` | 已实现（Linux `/proc`、Windows WriteProcessMemory） |
| `net::request(url) -> string` | `(string) -> string`（响应体） | `network` | 已实现（仅 `http://`，无 TLS） |

所有宿主 API 在任何系统调用之前先做权限与句柄检查；失败返回带类别的错误，禁止 panic。
`host::spawn` 返回的句柄可传给 `mem::read` / `mem::write` / `inject::library` 以指定目标进程。
`mem::read(addr=0)` 约定读取目标进程 `/proc/<pid>/stat`（便于无地址信息的调试与测试）。
`net::request` 目前仅支持明文 `http://`，`https://` 返回明确错误（需 TLS，暂未实现）。
`mem::read(addr=0)` 约定读取目标进程 `/proc/<pid>/stat`（便于无地址信息的调试与测试）。

调用方式：源码中写 `host::list()` 这类路径调用；解释器用 `injex run <file> --allow process-read`
授权，包模式用 `injex build -m pkg --allow process-read` 写入 manifest。无权限调用产生
`PermissionDenied` 运行时错误（消息明确指出缺失的 permission 字段，禁止裸 panic）。

原生模式由 `injex-std` 提供宿主实现；包模式（`.injx`）经 wasmtime host function 桥接，
权限来自 `manifest.toml` 的 `[permissions]` 段。两种模式行为一致。
