# Injex 语言规范

Injex 是一门通用编程语言，源码扩展名为 `.ix`。语法风格介于 Rust 与 Python 之间：简洁、有类型标注、表达式导向。

## 1. 词法

- 注释：`//` 行注释，直到行尾。
- 标识符：字母或下划线开头，后接字母、数字、下划线。
- 关键字（v0.1）：`let` `fn` `return` `if` `else` `while` `use` `true` `false`
- 字面量：整数字面量（如 `42`）、字符串字面量（如 `"hello"`）、布尔字面量 `true` / `false`。

## 2. 类型系统（v0.1）

| 类型 | 状态 | 说明 |
| --- | --- | --- |
| `i32` | 已支持 | 32 位有符号整数 |
| `bool` | 已支持 | 布尔值 |
| `string` | 已支持 | UTF-8 字符串 |
| `i64` | 预留 | 阶段 5 之后迭代 |
| `f64` | 预留 | 阶段 5 之后迭代 |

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

用于导入模块。v0.1 仅解析，不产生实际语义：

```
use symbiosis;
```

## 7. 内置函数

| 函数 | 说明 |
| --- | --- |
| `print(...)` | 输出到标准输出，可接受多个参数 |

## 8. 完整示例（目标形态）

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

## 9. symbiosis 注入模块（阶段 4 已实现最小可行版本）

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
