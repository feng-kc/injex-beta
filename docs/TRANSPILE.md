# Injex L1 转译器映射表（TRANSPILE）

本文是 `injex transpile` 映射规则的**唯一权威**。实现（`crates/injex-transpile`）必须与本文一致；
本文描述的受限子集称为 **L1**。任何超出 L1 的语法不得静默丢弃，必须输出 TODO 注释并计入报告。

## 1. 范围与命令

```
injex transpile <file> -o <out.ix> [--lang c|python]
injex transpile <dir>  -o <outdir>   --lang c|python
```

- 单文件：语言可省略，按扩展名推断（`.c`→C，`.py`→Python）；目录批量必须显式 `--lang`。
- 目录批量递归扫描匹配扩展名的文件，保留相对路径，并在输出根目录生成 `report.md`。
- 产物是普通 `.ix` 源码，必须可直接通过 `injex check`（词法、语法、静态校验，不执行）。

明确不做：L2/L3 语法、struct/类映射、C++/Java/JavaScript、转译后自动编译运行。

**与 Injex 自身 f64 的区别**：Injex 本语言的 `f64`（含 `float`/`double` 别名）已在三后端支持，
打印统一为固定 6 位小数；但本转译器的 L1 源语言浮点（C `float`/`double`/`%f`、Python 浮点字面量）
仍属 TODO，产物不生成浮点 Injex 代码。二者不要混淆。

## 2. 流水线

```
C 源 / Python 源
   │  各自独立的词法 + 递归下降（Python 为缩进块解析）
   ▼
统一中间表示 TransNode（不依赖 injex lexer/parser）
   │  emit 降级为 .ix 文本；4 空格缩进
   ▼
.ix 源码 ──► injex check / injex run
```

- 转译器复用 Injex 的 `文件:行:列: 消息` 错误风格（`TranspileError`），但不调用 Injex 的 lexer/parser。
- 统计在 AST 层收集：成功语句数（不含注释/TODO）、TODO 数与明细、放弃片段数。

## 3. TODO 约定（不可静默丢弃）

不可转译语法输出形如：

```
// TODO(transpile): [L<行号>] <原代码> — <原因>
```

- `[L<行号>]` 为源文件 1-based 行号；`<原代码>` 尽量保留原文；`<原因>` 说明为何不可转译。
- 每个 TODO 同时计入单文件统计与 `report.md` 明细表（源行号 + 原代码）。
- 含不可转译字面量的整条语句降级为一条 TODO，不产生半转译代码。

## 4. C → Injex 映射表

| C 语法 | Injex | 说明 / 限制 |
| --- | --- | --- |
| `int` | `i32` | 整型声明与函数返回类型 |
| `long`（含 `L` 后缀字面量） | `i64` | `42L` → `42i64` |
| `char` | `u8` | 单字符字面量 → 整数值 |
| `char *` / `const char *` | `string` | 字符串指针按字符串处理 |
| `bool` | `bool` | `true` / `false` 保留 |
| `void` | 无返回类型 | `void f()` → `fn f()` |
| `float` / `double` | （TODO） | 源语言浮点转译未实现；声明输出 TODO，变量退化为 `i32`（Injex 自身 f64 已支持） |
| 指针类型 `T *` | （TODO） | 除 `char *` 外输出 TODO，退化为 `i32` |
| `#define NAME <整数/字符串>` | `let NAME: <ty> = <值>;` | 单 token 整数或字符串字面量 |
| 其他预处理指令（如 `#include`） | （TODO） | 输出整行 TODO |
| `int f(int a, ...) { ... }` | `fn f(a: i32, ...) -> i32 { ... }` | 顶层函数定义；函数名/参数/返回类型保留 |
| `int x = e;` / `int x;` | `let x: i32 = e;` / `let x: i32;` | 变量声明 |
| `x = e;` | `x = e;` | 赋值 |
| `x++` / `x--` | `x = (x + 1);` / `x = (x - 1);` | 语句或 for 的 update |
| `if (c) { } else { }` | `if (c) { } else { }` | `else if` 归约为嵌套 `if` |
| `while (c) { }` | `while (c) { }` | — |
| `for (init; cond; update) { }` | `init; while (cond) { body; update; }` | init 可为声明/赋值/空；cond 空为 `true` |
| `return e;` / `return;` | `return e;` / `return;` | — |
| `printf("text\n")` | `print("text")` | 纯字符串，末尾 `\n` 由 `print` 的行语义承担 |
| `printf("%d\n", e)` | `print(e)` | 单个格式符 + 结尾换行，输出该值一行 |
| `printf("a=%d b=%d\n", x, y)` | `print("a=", x, " b=", y)` | 多参数以空格连接输出一行（`Injex print` 语义） |
| `%%` | `%` | 转义百分号 |
| `%f` 等不支持的格式符 | （TODO） | 整条 `printf` 输出 TODO |
| 格式串非字面量 / 参数个数不符 | （TODO） | 输出 TODO，不静默丢弃 |
| 普通函数调用 `f(args)` | `f(args)` | 表达式或语句 |
| `//` / `/* */` 注释 | `//` 注释 | 保留注释文本 |
| 浮点字面量（`1.5` / `1e3`） | （TODO） | 整句降级为 TODO（Injex 源码本身支持这两种字面量，仅转译器尚不生成） |
| 其他无法识别语句 | （TODO） | 保留原行 |

数值运算 `+ - * / % == != < <= > >= && || !` 与括号表达式按优先级原样降级。

## 5. Python → Injex 映射表

| Python 语法 | Injex | 说明 / 限制 |
| --- | --- | --- |
| `int` 标注 / 小整数 | `i32` | 超 i32 范围的整数字面量 → `i64` |
| `bool` / `True` / `False` | `bool` / `true` / `false` | — |
| `str` / `string` | `string` | — |
| `list` / `[a, b]` | `Vec<T>` / `[a, b]` | 元素类型由首元素推断（i32/i64/string/bool） |
| `def f(a: int) -> int:` | `fn f(a: i32) -> i32 { ... }` | 参数无标注时按 `i32` 并输出 TODO |
| 返回类型推断 | `-> T` | 由首个 `return` 的值推断；无则返回空 |
| 缩进块 | `{ ... }` | 依据缩进层级还原嵌套 |
| `x = e`（首次） | `let x: T = e;` | 类型由表达式推断；未知类型附 TODO |
| `x = e`（已声明） | `x = e;` | 重新赋值，不重复 `let` |
| `if / elif / else` | `if / else { if ... }` | `elif` 归约为嵌套 `if` |
| `while c:` | `while (c) { ... }` | — |
| `for i in range(n):` | `let i = 0; while (i < n) { ...; i = (i+1); }` | 支持 `range(n)` 与 `range(a, b)` |
| `return e` / `return` | `return e;` / `return;` | — |
| `print(a, b)` | `print(a, b);` | 多参数以空格连接输出一行 |
| f-string `f"a={x}"` | `print("a=", x);` | 插值段拆为参数，空格对齐 |
| `and` / `or` / `not` | `&&` / `\|\|` / `!` | 比较与算术运算同 C 表 |
| `#` / `//` 注释 | `//` 注释 | 保留注释文本 |
| `class` / `@decorator` / `try` / `except` / `finally` / `with` / `yield` | （TODO） | 输出整行 TODO |
| `import` / `from ... import` / `lambda` / `eval` / `exec` | （TODO） | 输出整行 TODO |
| 缩进不一致 | （TODO） | 输出该行 TODO |
| 无法解析的语句 | （TODO） | 保留原行 |

函数入口：转译产物必须包含 `fn main()`；顶层语句按缩进归入 `fn main()` 或其它函数体。

## 6. 类型映射汇总

| 源类型（C） | 源类型（Python） | Injex |
| --- | --- | --- |
| `int` | `int` | `i32` |
| `long` | 超大整数 | `i64` |
| `char` | — | `u8` |
| `char *` / `const char *` | `str` | `string` |
| `bool` | `bool` | `bool` |
| — | `list` | `Vec<i32>` |
| `float` / `double` | — | TODO（转译器不生成浮点，退化为 `i32`；Injex f64 已支持） |

## 7. 报告格式（report.md）

批量转译生成 `report.md`，含逐文件统计表与 TODO 明细：

```
| 源文件 | 输出 | 成功语句 | TODO | 放弃 |
| --- | --- | ---: | ---: | ---: |
| ... | ... | n | n | n |
| **合计** | - | **N** | **N** | **N** |

## TODO 明细
### <源文件>
| 源行号 | 原代码 |
| ---: | --- |
| L | `原代码 — 原因` |
```

## 8. 验收

- C、Python 各至少 3 个 L1 程序：转译 → `injex check` 通过 → `injex run` 输出与预期一致。
- TODO 程序：不可转译语法全部输出 `TODO(transpile)` 注释，`check` 仍通过，报告统计与明细正确。
- CI 中 `transpile` job 自动执行上述验收（见 `.github/workflows/ci.yml`）。
