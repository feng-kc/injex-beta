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

## 9. 预留：symbiosis 注入模块（设计章节，v0.1 不实现）

> **合法用途声明**：symbiosis 模块仅面向软件调试、自动化测试、热更新与逆向学习等合法场景。所有 API 必须经过声明式权限检查，禁止用于未授权访问。

symbiosis 是 Injex 标准库中一等公民的注入/操控模块，规划 API：

- `host::list()` —— 列出当前系统进程
- `host::attach(pid)` —— 附加到目标进程（调试用途）
- `mem::read(addr)` —— 读取目标进程内存

在原生模式下，这些 API 由 Rust 标准库运行时封装 `ptrace` / `dlopen` 实现；在包模式（`.injx`）下，通过 wasmtime host function 桥接，并受 `manifest.toml` 中 `[permissions]` 段的权限控制。无权限调用将在运行时报错。

具体设计将在阶段 4 确定并实现最小可行版本。
