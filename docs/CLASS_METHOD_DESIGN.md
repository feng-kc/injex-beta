# class 别名 + 方法轮设计（已落地）

> 状态：本轮已实现并通过解释器 / 原生 / WASM 三端对拍。用户类继承由后续轮次落地，
> 见 `docs/INHERITANCE_DESIGN.md`。
> 本文件记录 `class` 作为 `struct` 别名、内联方法糖，以及追加的 `default` 构造函数与
> `default` 重载的落地口径；三端对拍与负例测试均已入库。
> 本轮只支持 `default` 重载；普通 impl 方法与自由函数重载继续缓议。

## 1. 一句话结论

`class` 继续是 `struct` 的同义词；本轮只允许在 `class` / `struct` 声明体内把原本独立的
`impl` 方法写进来，parser 在 AST 阶段把它归一化为现有 `StructDef` + `ImplBlock`，
IR / native / wasm 指令、对象布局和异常匹配机制均不改。

## 2. 声明语法（字段 + 方法）

### 2.1 正式语法

```injex
class Point {
    x: i32,
    y: i32,
    fn sum(self) -> i32 { return self.x + self.y; }
    fn shifted(dx: i32) -> Point { return Point { x: dx, y: dx }; }
}
```

规则：

1. `class` 与 `struct` 都可带内联方法；两者仍是同义词，不产生新类型身份。
2. 字段写在方法之前；字段之间用逗号 `,`，最后一个字段后逗号可省略。
3. 方法写作 `fn name(params) -> Ret { ... }`，方法之间不需要逗号；方法体语法与现有
   `impl` 块中的 `fn` 完全相同。
4. 字段类型沿用现有受限集合：`i32` / `i64` / `u8` / `bool` / `string` / `Vec<T>` /
   已定义 struct 或自创标量；`f64` 字段仍不支持。
5. `class X : Error` 继续合法，且 `: Error` 是唯一允许的继承/异常标记；方法体不参与
   异常类判定。

### 2.2 脱糖规则

```injex
class Point { x: i32, fn sum(self) -> i32 { ... } }
```

在 parser 中等价归一化为：

```injex
struct Point { x: i32 }
impl Point { fn sum(self) -> i32 { ... } }
```

归一化后 AST 仍只有 `Item::Struct` 与 `Item::Impl`；不新增 `ClassDef`、不新增 IR 指令、
不新增后端入口。既有 `impl X { ... }` 继续保留，内联方法与独立 `impl` 可共存；同名
方法冲突仍按现有“impl 内方法重名”规则拒绝，不引入覆盖优先级。

## 3. 方法调用语法

1. 带 `self` 的实例方法：`obj.method(args)`，例如 `p.sum()`。
2. 不带 `self` 的关联函数：`Type::method(args)`，例如 `Point::shifted(1)`。
3. 现有校验原样保留：带 `self` 的方法用 `Type::method()` 调用报错；不带 `self` 的方法用
   `obj.method()` 调用报错。
4. 运算符白名单脱糖（`add` / `sub` / `eq` / `ne` / `index` 等）不变；内联定义的
   `fn add(self, other: Point)` 与独立 `impl` 定义等价。
5. `__fmt__` 仍是保留方法，签名必须是 `fn __fmt__(self) -> string`。

## 4. `this` 语义：沿用 `self`，按值拷贝

- 语言不引入 `this` 关键字；接收者仍写 `self`，且必须是第一个参数。
- `self` 是**值语义**，不是引用/指针/可变借用：方法内 `self.x = 1` 只改副本；要保留修改
  必须 `return self`。该语义与现有 struct 传参、赋值、catch 绑定完全一致。
- 方法可通过 `self.field` 读字段、写字段；没有隐式裸字段名访问（不能把 `self.x` 写成 `x`）。
- 不带 `self` 的关联函数不能访问实例字段；它只能构造新实例或调用其它函数。
- 不新增可变接收者、引用接收者、`&self` / `&mut self` 或虚方法。

## 5. 对象内存布局（native 与 wasm 的 struct 区对齐）

本轮**不改布局协议**：`class` 实例就是 struct 实例，没有对象头、vtable、引用计数或方法表。

| 视角 | 口径 | 实现来源 |
| --- | --- | --- |
| IR / wasm 规范布局 | `i64` / `f64` 为 `(8,8)`；其余为 `(4,4)`；按声明顺序 `align_up`，末尾整体对齐 8 | `crates/injex-ir/src/lib.rs::canonical_field_layout` / `canonical_layout` |
| wasm 实例区 | `STRUCT_BASE`~`STRUCT_END` bump 分配，字段偏移取 IR 规范 offset | `crates/injex-codegen/src/wasm.rs::emit_struct_alloc` / `StructNew` |
| native 实例区 | `malloc` 分配；指针 / `i64` / `f64` 为 8 字节、对齐 8，其余 4 字节；字段偏移取 `native_struct_layout` | `crates/injex-codegen/src/lib.rs::native_struct_layout` / `native_field_offset` |

- 用户可见的一致性通过字段读写结果与 `size_of()` 三端对拍保证；native 物理布局与 wasm
  规范布局本来就不承诺 FFI 一致，本轮不改变该决策。
- 混合字段对拍暴露的既有缝隙已按独立 `fix` commit 修复：`wasm::StructNew` 原按
  `字段数 * 4` 分配且所有字段走 `i32.store`，含 `i64` 字段时 wasm 校验失败；现改用 IR
  规范 `StructInfo.size` 分配，并按字段 IR 类型选择 `i32.store` / `i64.store`，与
  `StructCopy` 一致。后续 plain struct 直接断言又暴露 `FieldStore` 对 `i64` 写入同样误用
  `i32.store`，已通过给 `FieldStore` 携带字段类型修复。详见 `KNOWN_ISSUES.md` ISSUE-20、
  ISSUE-21。
- `docs/WASM_MEMORY_LAYOUT.md` 的 struct 区与 `ERR_MATCH_BITS` 地址表本轮不动，只补注
  “class 方法轮未改布局”。

## 6. 对异常类匹配机制的影响

必须保持不变，避免撞 ISSUE-16 修复：

1. `class X : Error` 仍由 parser 把 `Error.message` 平铺到字段表首位，并保持字段
   `offset = 0`；native/wasm 的 `SetError` 仍按 offset 0 读 message。
2. `StructInfo.is_error` / `parent` 的生成规则不变；struct 总数 >64 仍显式失败。
3. `exception_ordinals`（异常类紧凑序号、非异常类 `usize::MAX`）与
   `bits |= 1u64 << ordinal(ancestor)` 的位图构建不变。
4. `ERR_MATCH_BITS` 表地址 `300032~300544`、每行按 struct id 写 8 字节 u64、
   `ERR_TYPE` 写 struct id 的口径一字不动。
5. prelude struct 声明顺序与 id 不变，尤其 `UnsupportedPlatform` 仍在末尾。
6. 内联方法不增加字段、不改变 struct 数量、不改变异常类判定；方法体里的 `throw` /
   `try` 仍走既有 lowering。

允许：`class Boom : Error { code: i32, fn describe(self) -> string { ... } }`。
不允许：本轮引入 `class B : A`（A 为用户类）或任何多态/虚函数；现有
`Some(other) => Err("class 'X' 只能继承 Error")` 规则原样保留。

## 7. 三端对拍用例集

新增 `crates/injex-cli/tests/class_methods_smoke.rs`，每个用例均跑 interp / native / wasm
并逐字节比较：

| # | 用例 | 覆盖点 |
| --- | --- | --- |
| 1 | `class Point { x, y, fn sum(self) }`，`p.sum()` | 字段 + 内联方法声明、实例调用、字段读取 |
| 2 | `fn bump(self) -> Point { self.x = self.x + 1; return self; }`，`let q = p.bump(); print(p.x); print(q.x);` | `self` 按值语义、写副本、返回新实例 |
| 3 | `fn make(dx: i32) -> Point`，`Point::make(2)` 与 `p.make(2)` 的负例 | 关联函数语法、无 self/有 self 调用规则 |
| 4 | `class` 与 `struct` 各写一份等价字段 + 方法，比较 `size_of()` 与输出 | class 是 struct 别名，无新类型身份 |
| 5 | `fn add(self, other: Point)` / `fn eq(self, other: Point)` 内联，`p + q` 与 `p == q` | 运算符白名单脱糖仍走修饰名方法 |
| 6 | `class Boom : Error { code: i32, fn describe(self) -> string }`，`try/catch` 调用 `describe()` | 异常类带内联方法，`message` offset 0 与 catch 不变 |
| 7 | 混合字段 `i32 / string / i64 / Vec<string>` 的 class，`size_of()` + 每字段读写回环 | native 物理布局与 wasm 规范布局的用户可见一致性 |
| 8 | 负例：字段写在方法后、自定义父类 `class B : A`、`self` 不在首参 | 语法诊断清晰，无 panic |

复用并仍须全绿的现有回归：
- `crates/injex-cli/tests/exception_match_bits_smoke.rs`（ISSUE-16 三条，尤其 id≠ordinal catch）。
- `crates/injex-cli/tests/custom_types_smoke.rs`、`fmt_smoke.rs`、`sizeof_smoke.rs`。
- `tests/struct_methods.ix`、`tests/class_interop.ix`、`tests/exceptions_basic.ix` 对应 CI 步骤。

## 7A. default 构造函数与重载（本轮追加）

### 7A.1 语法与红线

```injex
class Point {
    x: i32,
    y: i32,
    fn default(x: i32, y: i32) {
        self.x = x;
        self.y = y;
    }
}

fn main() {
    let p: Point = default(Point, 1, 2);
    let q: Point = Point { x: 3, y: 4 };   // 字面量构造仍有效
}
```

1. `default` 是 `impl X` / 内联方法体中的特殊构造函数：**无 `self` 参数、无返回类型标注、
   无 `return expr;`**。带 `self` 或返回类型（哪怕只靠返回类型区分）均编译期拒绝。
2. 调用写作 `default(X, args...)`；第一个参数是**类型名**，不是运行期值，不参与传参。
3. 构造体只写 `self.field = expr;`。所有字段必须在构造体中赋值，缺失字段即编译错误，
   **不引入隐式零值**。`class X : Error` 的字段表含平铺的 `message`，同样必须赋值。
4. 构造体中禁止读取 `self`、调用 `self` 方法、构造自身类型（`X { ... }` 或
   `default(X, ...)`）；这些一律编译期拒绝，避免递归/半初始化对象。
5. 构造体允许 `throw` / `try` / 普通语句用于参数校验；抛 `InvalidArgument` 等异常走既有
   lowering，三端一致。
6. `X { ... }` 字面量构造继续保留，`default` 是第二个入口，两者互不影响。
7. 本轮不含继承；“构造函数与继承”留到下一轮继承设计文档回答。

### 7A.2 脱糖与内部名

- parser 把每个 `default` 归一化为普通函数 `__impl_X_default$n`（`n` 为该 impl 内
  `default` 的声明序号，从 1 起），并补返回类型 `X`。
- 每个**函数体顶层**的 `self.field = expr;` 变为对应字段的初始化表达式；其余语句按原顺序
  保留，末尾补 `return X { ... };`。嵌套在 `if` / `while` / `try` 内的字段赋值编译期拒绝
  （诊断明确提示），记录在 `KNOWN_ISSUES.md`，不静默忽略。
- IR / 解释器 / native / wasm 不新增指令，复用现有 struct 字面量与普通函数路径；返回类型与
  字段类型完整性由现有 lowering 二次校验。
- 诊断始终显示源名 `default` 与可读参数类型签名，不暴露 `__impl_` 内部名。

### 7A.3 重载与决议

- 同一 `impl X` 可声明多个 `fn default`，以**参数类型序列**区分。
- 调用时按实参的静态类型做**精确匹配**：无隐式转换、无整数提升、无 struct 子类型/父类型替换。
- 唯一匹配 → 通过；零匹配或多个匹配 → 编译错误并**列出候选签名**，例如：
  `default(X, 1) 无匹配；候选：default(i32)、default(string)`。
- 仅返回类型不同不构成重载（构造函数本就禁止返回类型）；签名完全相同的两个 `default`
  重复定义编译期拒绝。
- **本轮只支持 `default` 重载**；普通 impl 方法与自由函数重载继续缓议，登记在
  `KNOWN_ISSUES.md`。

### 7A.4 追加三端对拍用例

在 §7 的 `class_methods_smoke.rs` 中追加，每个用例仍跑 interp / native / wasm 并逐字节比较：

| # | 用例 | 覆盖点 |
| --- | --- | --- |
| 9 | `fn default(x, y)` + `default(Point, 1, 2)` | 单构造函数、字段全覆盖、类型名首参不参与运行期传参 |
| 10 | 缺字段 `fn default()`（结构体两字段） | 编译错误，无隐式零值 |
| 11 | `fn default(n)` 内 `if n < 0 { throw InvalidArgument { message: ... }; }`，调用侧 `try/catch` | 构造体参数校验抛异常，三端一致 |
| 12 | 构造体中 `default(X, ...)` / `X { ... }` / `self.x` 读取 | 自构造与半初始化读取均编译期拒绝 |
| 13 | 三个 `default(i32)` / `default(string)` / `default(i64)` 重载 | 精确匹配、签名修饰名、三端返回值一致 |
| 14 | `default(X, true)` 零匹配 / 两个同签名 `default` 重复 | 诊断列出候选签名，无 panic |
| 15 | `class Boom : Error { fn default(code) { self.message = "boom"; self.code = code; } }`，`throw default(Boom, 7)` + catch | 异常类构造含平铺 `message`，字段完整性与 catch 不变 |
| 16 | 同一类型既有字面量构造又有 `default` | 两个入口并存，字段与输出一致 |

## 8. 明确不做

- 用户类继承、多态、虚函数、接口/trait。
- 引用语义 / `&mut self` / 原地修改调用者对象。
- 对象头、vtable、方法表、引用计数。
- FFI 布局承诺，或把 native 物理布局改成 wasm 规范布局。
- 源码库导出 struct/class/impl：本轮仍只导出顶层 `fn`。
- 普通 impl 方法与自由函数重载；仅 `default` 重载在本轮支持。
- 构造函数中的嵌套字段赋值、读取/调用 `self`、构造自身类型；构造函数与继承的交互。
- 改动 `ERR_MATCH_BITS` 地址、异常序号机制、prelude 顺序与 64 上限。

## 9. 验收与提交边界

1. 本设计文档先以独立 `docs` commit 落地。
2. 实施轮按“parser 糖 → 测试 → 文档同步”分独立 `fix` / `docs` commit；不提交临时夹具。
3. 验收命令：`cargo test --workspace` 与 `cargo clippy --workspace --all-targets -- -D warnings`
   全绿，`git status --short` 为空。
