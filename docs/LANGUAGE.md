# Injex 语言规范

Injex 是一门通用编程语言，源码扩展名为 `.ix`。语法风格介于 Rust 与 Python 之间：简洁、有类型标注、表达式导向。

## 1. 词法

- 注释：`//` 行注释，直到行尾。
- 标识符：字母或下划线开头，后接字母、数字、下划线。
- 关键字：`let` `const` `fn` `return` `if` `else` `while` `import` `struct` `class` `permission` `impl` `throw` `try` `catch` `true` `false`（`use` 已废弃，一律用 `import "模块名";`）
- 类型关键字：`i32` `u8` `u16` `u32` `i64` `f64` `Vec` `bool` `string`
- std_types 别名关键字：`int`（→`i32`） `unsigned_int`（→`i64`，仅名字语义） `float` / `double`（→`f64`） `char`（→`u8`）。见第 2 节与 `LIB_DESIGN.md` 第 10 节。
- 字面量：整数字面量（如 `42`）、u8 整数字面量（如 `0u8` ～ `255u8`）、i64 整数字面量（如 `0i64`）、浮点字面量（如 `1.5`、`-2.25`、`1e3`、`1.5e-2`；小数点后须有数字，指数符号后可带 `+`/`-` 且至少一位数字）、字符串字面量（如 `"hello"`）、宽字符串字面量（如 `L"中文"`，编译期 UTF-16LE）、布尔字面量 `true` / `false`、Vec 字面量（如 `[1, 2, 3]`）。

## 2. 类型系统（v0.3）

| 类型 | 状态 | 说明 |
| --- | --- | --- |
| `i32` | 已支持 | 32 位有符号整数 |
| `u8` | 已支持 | 8 位无符号整数，范围 `0..=255` |
| `bool` | 已支持 | 布尔值 |
| `string` | 已支持 | UTF-8 字符串 |
| `i64` | 已支持 | 64 位有符号整数，字面量 `0i64`，上下文推断；支持四则、比较与一元 neg，与 `i32` 不隐式混合（见第 11 节） |
| `Vec<T>` | 已支持 | 动态数组，引用语义（见第 11 节） |
| 自定义 struct / class | 已支持 | 见第 9 节；两者完全等价，值语义为 Copy，可绑定 impl 方法（第 10 节） |
| `f64` | 已支持 | 64 位 IEEE 浮点；普通小数/指数字面量、变量、参数、返回值、四则运算与比较；`Vec<f64>` 与 struct 字段暂不支持（布局未改造） |

**f64 打印约定**：三后端逐字节统一为固定 6 位小数——解释器用 `format!("{:.6}", v)`，native 用 `printf("%.6f")`，WASM 用等价的手写定点格式化；例如 `1.5` 打印为 `1.500000`，`-2.25` 打印为 `-2.250000`。f64 与整数不做隐式转换，混合运算会明确报错。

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

顶层静态常量用 `const`，声明必须初始化，之后不可赋值（函数体内不支持 `const`，请用 `let`）：

```
const MAX: i32 = 100;
const OFFSET: i64 = -5i64;   // 编译期常量，支持负数字面量
fn main() { print(MAX); }
```

对 `const` 名字赋值会在静态检查与解释器两处被拒绝；若函数内有同名 `let`，则该名字在作用域内遮蔽全局常量、恢复可变。

**std_types 别名**（名字层面映射到现有类型，零转换）：`int`=`i32`、`unsigned_int`=`i64`、`float`/`double`=`f64`、`char`=`u8`（定宽 8 位）。`unsigned_int` 仅表达"非负意图"，不做无符号范围校验，负数赋值不报错；`float`/`double` 都是 `f64` 的活别名，可声明、赋值、参与算术/比较并打印。详见 `LIB_DESIGN.md` 第 10 节。

## 3. 运算符

- 算术：`+` `-` `*` `/` `%`
- 比较：`==` `!=` `<` `>` `<=` `>=`
- 逻辑：`&&` `||` `!`

自定义 struct 与自创标量可通过**方法形式**重载白名单运算符：`+ - * / % == != < <= > >= & | ^ << >>`
与一元 `-`、`[]`，分别对应同名方法 `add/sub/mul/div/mod/eq/ne/lt/le/gt/ge/and/or/xor/shl/shr/neg/index`。
仅左侧 dispatch：`1 + p` 报错并提示“请写 p + 1”；`&& ||` 不在白名单内（短路是控制流），
`=` 不参与重载。无镜像 fallback、无自由函数运算符重载。详见第 10 节。

自创标量追加规则：

- 同标量运算要求两侧为**同一自创标量类型**，或两侧到同一目标标量各有一条声明的直接 `implicit_to` 边；
  标量与内建整型之间仍不可隐式混合，须显式写 `as`。例如 `a + 1` 编译错，`a + (1 as U12)` 合法。
- 非比较运算结果按目标标量位宽掩码回卷：`4095u12 + 1u12 == 0`，`1u12 << 12u12 == 0`。
- 比较与 `eq` 方法必须返回 `bool`；其余运算方法返回内建整型后由编译器回写标量位宽。
- 一元 `-` 仅允许 signed 标量；unsigned 标量编译错。

### 声明式隐式转换 `implicit_to`

自创标量可在声明中追加可选具名参数 `implicit_to`，值是同符号且更宽的自创标量类型名：

```injex
type U12 = scalar(bits: 12, signed: false, implicit_to: [U16, U34]);
type U34 = scalar(bits: 34, signed: false);
type I12 = scalar(bits: 12, signed: true, implicit_to: [I16]);
```

- 省略即空表；自转换、重复目标、未知目标、跨 signed/unsigned 边界与非更宽目标均编译期拒绝，
  前向引用在全部类型声明收集后解析。
- 只列**直接边**，不链式：`U12 → U16`、`U16 → U32` 不推出 `U12 → U32`，需直达就在 `U12` 里显式写 `U32`。
- 调用/运算候选按「精确匹配 > 直接边」两层选择；多个直接边候选并列即编译错并列出候选签名/目标。
  内建 `u8/i32/i64` 之间及内建 ↔ 标量仍无隐式转换。
- unsigned 零扩展、signed 符号扩展；跨 32 位物理边界（≤32 位 i32 槽到 >32 位 i64 槽）由 IR
  `CastOp::ScalarToScalar` 统一登记，三后端只执行已选定转换。

### 显式转换 `as`

`x as T` 是**显式位模式转换**，不是函数调用，也不进入方法重载。仅支持内建整型
（`i32` / `u8` / `i64`）与自创标量之间双向转换：按目标位宽截断，signed 目标按符号位扩展；
不抛 panic / 运行时错误。例如 `300 as U8Scalar → 44`、`4300 as U12 → 204`、
`-1 as I12 → -1`、`4095i12 as i64 → -1`。

标量 ↔ `f64` / `string` / struct / class，以及标量 ↔ 标量（显式 `as` 不支持标量间转换；标量间自动升位只走上面的声明表）均在编译期拒绝并给出诊断。
内建整型之间的隐式转换红线不变，`size_of` 仍返回逻辑字节数，不因 `as` 改变物理布局口径。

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

## 6. `import` 语句与 `.ix` 源码库

顶层 `import "<lib>";` 用于导入库。库名是字符串字面量，裸标识符写法会报语法错误；`use` 已被确定性拒绝，
不要再使用旧的 `use symbiosis;` 写法。内置模块（`symbiosis` / `std`）无需导入即可调用。

库名支持分层路径，纯宏标准库统一放在 `macro/` 下；调用时使用叶子名作为命名空间：

```
import "macro/math";

fn main() {
    print(math::abs!(-3.25));
}
```

字符串宏库文件为 `libs/macro/str.ix`，命名空间为 `str::`（`string` 是类型关键字，不能作为宏命名空间）。
纯宏库由 `macro_rules!` 组成，`.ix` 源码天然承载宏定义，无需预构建中间产物。

### 源码库导出面

`import` 统一加载同名 `.ix` **源码库**：纯宏文件直接注册限定宏；含顶层可导出项的文件解析为 AST，
并在校验/归一化前注入消费者程序。导出面为：

| 顶层项 | 消费者调用形式 |
| --- | --- |
| `fn f(...)` | `lib::f(...)`；库内原名 `f(...)` 保留供库函数互调 |
| `struct S` | `lib::S { ... }`、`let x: lib::S` |
| `class C` | `lib::C { ... }` 与其 `impl` 方法 |
| `impl S { fn m(...) }` | 通过 `lib::S` 实例调用 `m(...)` |
| `type T = scalar(...)` | `let x: lib::T` |
| `const N: T = ...` | `lib::N` |

本地同名符号优先：若消费者已声明同名顶层项，源码库整体跳过，并在 stderr 给事实性警告，
列出冲突名与“已跳过该库”；不提供手工修正建议。复杂模块隔离不在此版范围。

源码库导出的是纯 Injex 项，三端保持一致；真正的 OS API 调用仍由 `ext` 库按单后端承诺处理。

### `extern fn` 声明

顶层 `extern fn` 声明外部函数，只有 native exe 后端承诺实际调用：

```injex
extern fn GetStdHandle(which: i32) -> i64;

fn main() {
    let h: i64 = GetStdHandle(-11);
    if (h != 0i64) { print("called"); }
}
```

解释器、WASM、ELF、Mach-O 遇到 `extern fn` 时在 IR 阶段报中文诊断：
`extern fn 仅 native 后端支持：...；当前后端：...`；不生成 LLVM 校验原文。
MessageBoxA 弹窗示例见 `examples/19_extern_message_box.ix`（自动化只构建、不运行），ANSI 字符串指针仅 ASCII。

### 函数值与 `#[repr(C)]`

顶层 `fn` 可作为裸 C 函数指针传给 `extern fn` 的 `fn(...) -> T` 形参，或写入 `#[repr(C)]` struct 的
函数指针字段；签名不匹配在 IR 阶段报中文诊断，列出期望与实际签名。`#[repr(C)]` struct 按 MSVC x64 C
规则排布：字段声明顺序、自然对齐、尾部补齐到最大成员对齐；未标注 `repr(C)` 的 struct 禁止传 extern。

函数值不做闭包捕获；Injex 内部一等函数值与显式 `align(N)` 仍挂账。
完整规则与对照表见 [`FFI.md`](FFI.md)。

### 宽字符与 W 系列

宽字符方案拍板为 `L"..."` 编译期 UTF-16LE 字面量（与 C 直觉一致），不采用通用 `utf16()` 转换内建。
`L"中文"` 在 IR 阶段按 UTF-16LE 编码并校验代理对；非法序列给中文诊断，不生成产物。
`fastwinapi` 提供 UTF-8 ↔ UTF-16LE 库内转换函数与 W 系列 API；A 系列保留，但 WinApi 推荐 W 系列。
解释器 / WASM 的既有诊断文本不变。

### 函数值与回调上下文（ISSUE-32/33/34）

`fn(参数类型...) -> 返回类型` 是合法类型，可作 `let` 标注、`Vec<fn(...)>` 元素、函数形参与返回值：

```injex
fn add(a: i32, b: i32) -> i32 { return a + b; }
fn main() {
    let ops: Vec<fn(i32, i32) -> i32> = [add];
    let f: fn(i32, i32) -> i32 = ops.get(0);
    print(f(2, 3));
}
```

- 顶层 `fn` 名在期望 `fn(...)` 类型的上下文里求值为静态函数指针（trampoline 存活期 = 模块存活期）。
- 一等函数值仅语言层，不进入 DLL 导出表（导出表仍只认 `#[export] pub fn`）。
- 过 FFI 的回调只接受顶层无捕获 `fn`；捕获状态通过显式 `user_data` 上下文指针建模，
  不支持真捕获闭包直接过 C ABI。详见 [`FFI.md`](FFI.md) 第 6 节。
- 函数值 / 间接调用仅 Windows native 后端支持，解释器 / WASM 维持中文诊断文本不变。

### 搜索顺序

| 优先级 | 搜索根 | 示例候选（import `macro/math`） |
| --- | --- | --- |
| 1 | `--lib-path` 各目录 | `<lib-path>/macro/math.ix` |
| 2 | 工作目录 | `<cwd>/macro/math.ix` |
| 3 | 二进制相对 `libs/` | `<exe dir>/libs/macro/math.ix` |
| 4 | 全局缓存（预留） | 包管理启用后登记版本化源码；当前不参与 |

未找到库时在 IR 阶段给中文诊断，列出实际搜索路径，只写事实，不附手工修正建议：
`库 'macro/math' 未找到；已搜索以下路径：...`。

`run`、`build -m exe/elf/macho`、`build -m pkg` 都在 lowering 前完成库装载与宏展开，因此三端都能带上库文件；
`.injx` 产物不内嵌库源码，运行时只读取 manifest 的权限声明。release 产物直接打包 `libs/**/*.ix`
到编译器同级 `libs/`，解压后零配置 import 即可三端运行。

库 = `.ix` 源码：纯宏库与其顶层导出项共用同一种源码形态。`.ixlib` 已退役，能力被源码库超集覆盖，
收敛为单一形态。包管理（版本/依赖解析）另立挂账，本轮不做。
完整函数清单与三端口径见 [`STDLIB.md`](STDLIB.md)。

## 7. 内置函数

| 函数 | 说明 |
| --- | --- |
| `print(...)` | 输出到标准输出，可接受多个参数；`f64` 固定按 6 位小数打印（见第 2 节） |
| `caller()` | `() -> string`，返回编译期静态注入的直接调用者名；顶层入口返回 `""`，无错误路径 |
| `u8_to_i32(x)` | `u8 -> i32` 显式转换（零扩展） |
| `i32_to_u8(x)` | `i32 -> u8` 显式转换；超出 `0..=255` 报错 |
| `math_sqrt(x)` | `(f64) -> f64`，平方根 |
| `math_pow(x, y)` | `(f64, f64) -> f64`，`x` 的 `y` 次幂 |
| `math_abs(x)` | `(f64) -> f64`，绝对值 |
| `math_floor(x)` | `(f64) -> f64`，向下取整 |
| `math_ceil(x)` | `(f64) -> f64`，向上取整 |
| `math_sin(x)` | `(f64) -> f64`，正弦（弧度） |
| `math_cos(x)` | `(f64) -> f64`，余弦（弧度） |
| `math_tan(x)` | `(f64) -> f64`，正切（弧度） |
| `strlen(s)` | `(string) -> i32`，按**字节**返回长度 |
| `str_at(s, i)` | `(string, i32) -> u8`，按字节下标取值；越界抛 `InvalidArgument` |
| `str_slice(s, a, b)` | `(string, i32, i32) -> string`，按字节返回 `[a,b)`；越界抛 `InvalidArgument` |
| `str_find(s, sub)` | `(string, string) -> i32`，首次出现的字节下标；未命中 `-1` |
| `str_trim(s)` | `(string) -> string`，去首尾 ASCII 空白 |
| `parse_i32(s)` / `parse_i64(s)` / `parse_f64(s)` | `(string) -> i32` / `i64` / `f64`；拒首尾空白，失败抛 `InvalidArgument` |
| `to_string(x)` | `(i32 / i64 / u8 / f64 / bool) -> string`；f64 固定 6 位 |
| `str_escape(s)` / `str_unescape(s)` | `(string) -> string`；仅 `\n` `\t` `\r` `\"` `\\` 五种转义，非法转义抛 `InvalidArgument` |
| `str_split(s, sep)` | `(string, string) -> Vec<string>`；空分隔符 / 单段超 252 字节抛 `InvalidArgument` |
| `str_bytes(s)` | `(string) -> Vec<u8>`，按字节恒等复制 |
| `str_from_bytes(b)` | `(Vec<u8>) -> string`；不校验 UTF-8，空 Vec 返回空串 |

字符串一律按 **UTF-8 字节序列**处理：索引/切片单位为字节，非法 UTF-8 不校验。
Vec 返回 ABI 与 252 字节分段上限见 `docs/VEC_WASM_ABI_DESIGN.md`；完整 API 状态见
`docs/STRING_API_DESIGN.md` 与 `LIB_DESIGN.md` §15.2.2。

8 个 `math_*` 内建的参数与返回值一律 `f64`，与整数**不做隐式转换**（传 `i32` 报错）；
调用按普通函数语法书写，纯计算、不抛异常。三后端语义一致：解释器用 Rust `f64` 方法，
原生后端映射到 C/libm 的 `sqrt` / `pow` / `fabs` / `floor` / `ceil` / `sin` / `cos` / `tan`，
WASM 包经 runtime 的 `injex_math` import 实现；打印仍按第 2 节的 f64 固定 6 位约定。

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

## 9. struct / class（v0.4）

`struct` 与 `class` 是同一概念的两个关键字：`class X { ... }` 与 `struct X { ... }` 完全等价，
都解析为同一种类型定义，`impl X`、字段访问和值语义对两者一致；两者可以在同一文件中混用。
**`class` 为 `struct` 同义词**：当前没有任何语义差异，二者都是 Copy 语义。
将来若引入引用语义可能让 `class` 分化，该计划已挂账（见 `LIB_DESIGN.md` 第 8 节），本节不处理。

用户对自定义结构化类型的通用称呼为“struct”。方法通过 `impl` 块绑定（见第 10 节）。

内置函数 `size_of(Type)` 返回该类型的**语言级逻辑字节数**（`i32`）。规范布局按声明顺序、自然对齐：
指针槽（`string` / `Vec<T>` / struct）4 字节，`i64` 8 字节且 8 字节对齐，整体末尾对齐到 8。
三后端返回值一致；原生后端的物理分配可能更大，字段偏移不暴露给用户。

### 定义（仅顶层）

```
struct Process {
    pid: i32,
    name: string,
    tag: u8,
}

// 等价写法
class Point {
    x: i32,
    y: i32,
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

- **解释器**（`injex run`）、**WASM 包**（`-m pkg` + `injex-runtime`）与
  **原生后端**（`-m elf` / `-m exe`）行为一致。
- `injex run` 默认在解释前跑一遍静态类型检查（复用 IR lowering，丢弃产物），静态错误在执行前报出；
  需要旧解释器动态行为时加 `--no-typecheck`。
- WASM 后端用线性内存 bump 分配器实现 struct 实例（IR 布局：每字段 4 字节，`i64` 字段 8 字节对齐），
  `obj.field` 按字段类型编译为 `i32.load` / `i64.load`（base + offset）。堆区 64 KiB，
  越界会 trap（无回收）。
- 原生后端用 `malloc` 分配实例，按 x86_64 ABI 重新计算字段偏移（指针与 `i64` 8 字节对齐）；
  `FieldLoad` / `FieldStore` 编译为 `i8*` 字节偏移 + `load/store`，`StructCopy` 用 `memcpy`。

## 10. impl 方法与 self（v0.3 阶段二）

struct 可以绑定 `impl` 块来定义方法（Rust 风格），支持单继承（见 §10.2），
但仍不支持跨文件 impl / 泛型方法 / trait；运算符重载仅限第 3 节列出的固定白名单，且只映射为方法调用。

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
  `self` 作为第一个实参传入。IR / 解释器 / WASM / LLVM codegen 均复用普通函数路径，因此
  **解释器、`-m pkg` + `injex-runtime` 与 `-m elf/exe` 行为完全一致**。
- impl 方法对 `class` 与 `struct` 同样有效；原生后端按第 9 节的 64 位布局处理 `self` 指针。

### 内联方法与 default 构造函数（class 方法轮）

`class` / `struct` 声明体内可直接写方法，parser 归一化为等价的 `StructDef` + `ImplBlock`；
字段必须写在方法之前，内联方法与独立 `impl` 可共存：

```
class Point {
    x: i32,
    y: i32,
    fn sum(self) -> i32 { return self.x + self.y; }
    fn default(x: i32, y: i32) {
        self.x = x;
        self.y = y;
    }
}
fn main() {
    let p: Point = default(Point, 1, 2);
    print(p.sum());
    let q: Point = Point { x: 3, y: 4 };  // 字面量构造仍有效
}
```

`default` 是无返回值构造函数：无 `self`、无返回类型、无 `return expr;`，调用时第一个参数是
类型名（不是运行期值）。构造体只写函数体顶层的 `self.field = expr;`，必须覆盖**全部字段**
（异常类含平铺的 `message`），缺失即编译错误，不提供隐式零值；构造体中禁止读取 `self`、
调用 `self` 方法或构造自身类型，但允许 `throw` / `try` 做参数校验。

同一 `impl` 可声明多个 `fn default`，按「参数类型序列精确匹配 > 自创标量直接 `implicit_to` 边」两层决策：
内建类型与旧路径仍无隐式转换/整数提升；精确匹配唯一通过，无精确匹配时直接边候选唯一才通过，
多个直接边候选并列报编译错误并列出候选签名。仅返回类型不同不构成重载。
本轮**只支持 `default` 重载**；普通 impl 方法与自由函数重载暂不支持。详细口径与限制见
`CLASS_METHOD_DESIGN.md`、`KNOWN_ISSUES.md`。

### 单继承（继承轮）

`class` / `struct` 可写 `: Parent` 单继承，`: Error` 只是同一机制的特例：

```injex
class Base {
    x: i32,
    fn get(self) -> i32 { return self.x; }
}
class Child : Base {
    y: i32,
    fn sum(self) -> i32 { return self.x + self.y; }
}
fn main() {
    let c: Child = Child { x: 3, y: 4 };
    print(c.get());  // 3：继承方法
    print(c.sum());  // 7
}
```

- 只支持单继承；`class C : A, B`、继承环、`Handle` / `Process` 作父类均编译期报错。
- 父链字段按祖先优先平铺进子类；不允许字段遮蔽。子类 `default` 必须给平铺后的全部字段赋值。
- 方法从接收者声明类型沿父链静态查找；同名方法覆盖要求参数与返回类型完全一致，无 `super`。
- `default` 构造函数不继承、不叠加、不屏蔽；候选集只含当前类型自己声明的 `default`。
- **不提供隐式向上/向下转型**：`let b: Base = child;`、反向赋值以及把子类传给声明为祖先
  类型的普通函数参数都编译期报错；字段访问与继承方法调用不需要转换。
- 不引入多态、vtable、引用语义、`instanceof`；异常匹配继续走既有错误链位图。
  完整设计见 `INHERITANCE_DESIGN.md`。

## 11. Vec\<T\> 与 i64（v0.4 已修复限制）

- **`i64`**：64 位整数，字面量后缀 `0i64`；整数字面量在 `i64` 上下文自动推断。
- **整数 / Vec 三条口径**：裸整数字面量（如 `0`、`3`）默认 `i32`；`v.len()` 返回 `i32`；
  `v.get(i)` / `v.set(i, x)` 的下标必须是 `i32`，不接受带后缀的 `i64` / `u8` 字面量。
- **`Vec<T>`**：动态数组，T 为 `i32`/`i64`/`u8`/`bool`/`string`/已定义 struct/嵌套 Vec。
  字面量 `[a, b, ...]`。**引用语义**：赋值/传参共享同一底层数据（与 struct 的 Copy 语义不同）。
  内置方法：`v.len() -> i32`、`v.get(i) -> T`、`v.push(x)`、`v.set(i, x)`。
  元素类型与下标类型无关；`xs.get(0i64)` / `xs.get(0u8)` 会在 IR lowering 阶段报
  `Vec 下标必须是 i32，发现 i64/u8；元素类型与下标类型无关`，不会生成跨后端不一致的产物。
  `v.get(i)` 下标越界（含负数下标）抛可 catch 的 `InvalidArgument`，三后端一致。WASM 后端用 `{ptr,len,cap}` 堆描述符实现；解释器用共享数据实现；
  原生后端用 `malloc` 分配的 `{ptr:i64,len:i32,cap:i32}` 描述符实现。
- v0.4 已修复：`Vec.push` 在 WASM 上按倍增策略扩容；`print(i64)` 不再截断到低 32 位；
  空 Vec 字面量 `[]` 可按声明/返回/实参上下文推断元素类型（ISSUE-4），无上下文时明确报错，
  不再静默回退为 `Vec<i32>`。

## 12. 异常机制（v0.4 阶段 1）

Injex 的异常基于显式错误槽：调用点检查错误标志并分派到 `try` 的 catch 链。
函数签名**不标注 `throws`**，也不支持受检异常、`finally`、多重继承、`panic/recover`
或异常跨 WASM 边界传播。

### 12.1 预置异常类

prelude 预置以下类型，用户不可重定义（重定义会在解析期报“重复定义”）：

```
class Error { message: string }
class PermissionDenied : Error {}
class ProcessNotFound : Error {}
class InvalidHandle : Error {}
class NotImplemented : Error {}
class UnsupportedPlatform : Error {}
class Io : Error {}
class InvalidArgument : Error {}
```

用户类可单继承 `Error`（或已有 `Error` 子类），也可按 §10.2 单继承其他用户类；
`Error.message` 会被平铺到子类字段表。`is_error` 沿父链传递，异常子类仍是普通
class/Copy 语义，`impl X` 照常可用；没有虚函数或运行时多态。

### 12.2 throw / try / catch

```
class NotFound : Error {
    code: i32,
}

fn load() {
    throw NotFound { code: 404, message: "missing" };
}

fn main() {
    try {
        load();
    } catch e: NotFound {
        print(e.code);
        print(e.message);
    } catch e: Error {
        print("fallback");
    }
}
```

- `throw <expr>` 的静态类型必须是 `Error` 或其子类，编译期拒绝 `throw 404` 这类表达式；
  `throw` 之后的语句不可达，会给出编译期警告。
- `catch e: T` 按书写顺序匹配，首个匹配生效；`Error` 兜底捕获所有异常。
  `e` 是捕获值的副本（struct Copy 语义），修改它不影响原异常。
- 未捕获异常在 stderr 输出 `Uncaught <类型名>: <message>` 并以退出码 1 结束。
  解释器、`-m pkg` + `injex-runtime` 与 `-m elf/exe` 的输出和退出码一致。
- 原生后端（`-m elf/exe`）已支持异常：用全局错误槽与 IR 中显式的 `IsError`/`CondBr` 分派实现；
  catch 顺序、`Error` 兜底与宿主 API 权限拒绝语义与另两个后端一致。

### 12.3 宿主 API 错误

`injex-std` 内部保留错误类别枚举，宿主 API 失败时映射为同名的内置异常类：
`PermissionDenied` / `ProcessNotFound` / `InvalidHandle` / `NotImplemented` / `UnsupportedPlatform` /
`Io` / `InvalidArgument`。`UnsupportedPlatform` 用于当前平台明确不提供该 API
（如 macOS 的 `inject::library`，因 SIP 无计划支持），消息说明平台能力边界；
权限检查仍先于平台能力检查。macOS 内存操作需要 root，非 root attach 返回
`PermissionDenied` 且 message 含 `requires root`，详见 `docs/SYMBIOSIS.md`。
权限检查仍发生在任何系统调用之前；拒绝现在是可 catch 的异常，但检查顺序与行为不变。
例如：

```
try {
    let procs: Vec<Process> = host::list();
} catch e: PermissionDenied {
    print(e.message);
}
```

## 13. 声明宏（v0.4 阶段 2）

声明宏是纯编译期的模式匹配 → AST 展开，不是过程宏；IR、解释器、WASM 与原生后端
看到的是展开后的普通 AST，无需感知宏存在。

### 13.1 定义与调用

```
macro_rules! vec_of {
    ($($x),*) => { [ $($x),* ] }
}

fn main() {
    let v: Vec<i32> = vec_of!(1, 2, 3);
}
```

- `macro_rules!` 只能出现在顶层；宏名全局唯一，重复定义编译期报错。
- 宏调用可出现在表达式位置，也可作为语句；语句宏可展开为多条语句。
- 规则按书写顺序匹配，首个匹配规则生效。

### 13.2 片段与重复

支持片段说明符：`expr` / `ident` / `literal` / `ty` / `stmt`。
支持 `$($x),*` 形式的重复（也接受 `+` 与 `;` 分隔）；`$x` 单独出现表示替换单个片段。
支持嵌套宏调用：展开产物会再次进入展开器。

```
macro_rules! declare {
    ($n:ident, $v:expr) => { let $n: i32 = $v; }
}
```

### 13.3 展开时机与诊断

- parser 先产出 AST；宏定义在收集后移除，调用在校验与归一化之前展开。
- 展开产物重新进入继承/类型/方法等校验流程；展开后的类型错误照常报错。
- 错误位置指向展开后的代码，并附 `宏调用链: 行:列 -> 行:列`。
- 未定义宏、无匹配规则、递归超过 64 层均为编译期友好错误。

### 13.4 本阶段不做

过程宏、宏属性、递归生成 `macro_rules!`、求值期运算（如 `$($x + 1)`）仍不做。
宏导出与跨库共享**已支持**（`.ix` 源码库直接承载 `macro_rules!`，消费者侧调用点展开，见
`FFI.md` 与第 6 节）；`libs/macro/math.ix` 是“库 = 宏包装内建”的样板，
`maths::sqrt!(9.0)` 等宏展开为 `math_sqrt(9.0)` 内建调用。

## 14. symbiosis 注入模块（v0.3 阶段三结构化 API）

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

## 15. symbiosis 注入模块（v0.2 旧 API，已废弃）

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
`PermissionDenied` 异常（可 catch；消息明确指出缺失的 permission 字段，禁止裸 panic）。

原生模式由 `injex-std` 提供宿主实现；包模式（`.injx`）经 wasmtime host function 桥接，
权限来自 `manifest.toml` 的 `[permissions]` 段。两种模式行为一致。

## 16. 权限类与库自定义权限（v0.4 阶段 3）

内置权限类由 prelude 预置，用户不可重定义：

```ix
permission ProcessRead { }   // 内部实现，语法形式在本阶段固定为空体
permission Inject { }
permission Network { }
```

现有三个布尔权限 `process_read` / `inject` / `network` 是这三个内置类的兼容视图；所有 API 检查统一为
“当前授权集是否包含所需权限类”。CLI `--allow process-read|inject|network` 与 manifest
`[permissions]` 的旧字段保持向后兼容。

库作者可以定义自定义权限类：

```ix
permission NetProxy { }
```

规则：

- 自定义权限默认拒绝，没有任何隐式授权路径。
- 使用者必须在 manifest 中显式声明：
  `[permissions] extra = ["stringx.NetProxy"]`；CLI 对应 `--allow stringx.NetProxy`。
- 库 manifest 必须通过 `[permissions].defined` 列出全部定义，并通过 `[exports].permissions`
  导出允许使用者申请的子集；导出集合必须是定义集合的子集。
- runtime 加载时校验 `extra` 中每个 `<库名>.<权限名>` 都存在于对应库的导出清单；
  拼错、未定义或未导出均拒绝运行。
- 不支持权限继承、组合、参数化或运行时升降级。

模块自定义异常类不参与权限系统：库可定义 `class ProxyError : Error` 并 `throw`，
使用者可按普通类型链 `catch`（包括 `Error` 兜底），无需任何授权。
