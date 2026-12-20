# 用户类继承轮设计（已拍板并实施）

> 状态：**已拍板并实施**。用户批准 `69e550d` 设计稿后按本轮落地；实现与验收见 §9。
> 前置：class 轮已验收（内联方法、`default` 构造与重载、ISSUE-18/19/20/21 均已登记）。
> 负面清单延续 class 轮：**只支持单继承**；不支持多态 / vtable / 引用语义；
> 不引入接口 / trait / 多继承 / 隐式转换。

## 0. 一句话结论

把现有的 `: Error` 特例推广为统一的单继承链：**字段沿父链平铺、方法沿父链静态查找、
异常匹配位图复用既有 `parent` 链**；不引入运行时类型信息，不改 struct id 分配、不改
`ERR_MATCH_BITS` 地址与语义。

---

## 1. 继承语法（必答）

### 1.1 语法

```injex
class Base {
    x: i32,
    fn get(self) -> i32 { return self.x; }
}
class Child : Base {
    y: i32,
    fn sum(self) -> i32 { return self.x + self.y; }
}
```

- `class X : Parent` / `struct X : Parent` 均合法（`class` 仍是 `struct` 别名）；
  `: Error` 继续合法，且**只是用户继承的一个特例**（见 §4）。
- 只允许**一个**直接父类；`class C : A, B`、接口列表、泛型父类一律语法错误。
- 父类必须是同文件顶层已定义的 struct/class（内置 `Error` 或其子类、用户类均可）；
  定义先后顺序不要求（与现有 `impl` 一致），但**继承图不得有环**。
- 禁止继承不透明类型 `Handle`；禁止把 `Error` 之外的内置类型当父类
  （`Process` / `Handle` 不可作父类）。

### 1.2 字段来源

- 子类字段表 = **父链全部字段按声明顺序平铺在前** + 子类自身字段在后，与现有
  `class X : Error` 把 `message` 平铺到 offset 0 的机制完全一致。
- 父类字段在子类中保持原名与类型；**不允许字段遮蔽**：子类声明与任一祖先同名的字段
  编译期报错（诊断指出祖先类型与字段名），不产生“同名覆盖”。
- IR 规范布局仍按平铺后的字段表计算；`size_of(Child)` 为平铺字段的规范 size，
  native 物理布局与 wasm 规范布局的不承诺关系不变。

### 1.3 方法来源

- 子类实例可调用祖先的 impl 方法（含内联方法与独立 `impl`），无需任何强制转换。
- 方法查找是**静态**的：从接收者声明类型开始沿父链向上，取第一个同名方法；
  无运行时分派、无 vtable。
- 继承对象在内存里没有对象头、没有父指针、没有方法表；父链关系只存在于编译期元信息。
- 内部方法分派允许子类实例作为祖先 struct 实参（祖先字段是平铺布局前缀），
  仅作用于 parser 脱糖出的 `__impl_*` 内部调用；用户级赋值、函数实参、返回不做隐式转换。

---

## 2. 方法覆盖（必答）

- 子类声明与祖先**同名**方法 = 覆盖（override）。必须**参数类型序列与返回类型完全一致**；
  任一不同即编译期报错，并列出子类与祖先的两条签名。诊断显示源名与声明类型，不暴露 `__impl_`。
- 本轮**不引入跨层级重载**：非 `default` 方法重载仍按 ISSUE-18 缓议；同一 `impl` 内
  同名方法重复定义继续按现有规则拒绝。
- 白名单运算符方法（`add` / `eq` / `index` 等）可被继承，也可被子类按同样规则覆盖；
  左侧 dispatch 仍只看接收者声明类型。
- `__fmt__` 可被覆盖，但签名必须仍是 `fn __fmt__(self) -> string`。
- **本轮不提供 `super` / `Parent::method(self)` 形式调用被覆盖的父实现**；覆盖后父实现
  在该调用点不可达。拍板实施时登记到 `KNOWN_ISSUES.md`，不作为隐式行为。
- `default` 构造函数不参与方法覆盖（它不是方法，见 §3）。

---

## 3. 构造函数与继承（必答节）

### 3.1 子类 default 如何初始化父类字段

- 父类字段已经**平铺进子类字段表**，所以子类构造体直接写 `self.<父字段> = expr;` 即可，
  例如 `class Boom : Error` 的子类仍写 `self.message = "...";`。
- 子类的每个 `default` 必须给**平铺后的全部字段**赋值（父字段 + 子字段），
  缺任一字段即编译期错误并列出字段名与声明来源；**没有隐式零值**。
- 子类构造体可调用祖先的构造函数取得祖先值并复制其字段，例如
  `let b: Base = default(Base, 1); self.x = b.x;`。构造祖先类型是合法的普通值构造；
  构造**自身类型**（`Child { ... }` / `default(Child, ...)`）仍按 class 轮红线拒绝。
- 构造体允许 `throw` / `try` 做参数校验；字段赋值仍只接受函数体顶层语句（ISSUE-19 延续）。

### 3.2 父类 default 重载的继承 / 屏蔽 / 叠加

- **不继承、不叠加、不屏蔽**：`default(Child, args...)` 的候选集**只含 Child 自己声明的
  `default`**。父类型的 `default` 永远是 `default(Base, ...)` 的候选。
- 若子类想提供与父类相同的参数签名，必须在子类**重新声明**一个 `default` 并自行给父字段
  赋值；不存在“自动转发给父类构造”的隐式行为。
- 零匹配 / 多匹配诊断只列当前类型的候选签名（沿用 ISSUE-18 的精确匹配与候选列表格式）。
- 子类未声明任何 `default` 时，`default(Child, ...)` 报“类型 Child 没有 default 构造函数”；
  字面量构造仍可用。
- `Child::default(...)` / `child.default(...)` 仍按 class 轮规则报“构造函数须用
  `default(X, ...)` 调用”。

### 3.3 字段齐全检查跨父子类怎么算

- 父类型自己的 `default` 只按**父类型的平铺字段表**检查；子类型的 `default` 按
  **子类型的平铺字段表**检查（包含父字段）。两者独立，互不豁免。
- 检查发生在 `prepare_inheritance` 之后，确保异常类 `message` 与用户祖先字段都已平铺。
- 诊断格式示例：
  `default 构造函数必须给所有字段赋值，缺少：Base.x、Child.y`。

---

## 4. Error 继承与用户继承的关系（必答）

- **统一为一条单继承链**：`Error` 是内置根类型，带 `message: string`；
  `: Error` 与 `: 用户异常类` 走同一套字段平铺与父链逻辑。
- `is_error` **沿父链传递**：父是错误类则子自动是错误类。于是
  `class MyErr : Boom`（Boom 为错误类）可直接 `throw` 且可被 `catch e: Boom` / `catch e: Error` 捕获。
- 非错误类可以继承非错误类；错误类也可以继承错误类；**不存在“继承 Error 但不是错误类”**
  的形态。父类为 `Error` 时 `message` 仍必须在 offset 0（现有约定不变）。
- `throw` 只接受错误类；`catch` 类型必须是错误类或其祖先（沿用现有静态校验）。
- **struct id 分配规则不变**：预置类型按固定顺序在前（`Error` → 内置异常类 → `Process` →
  `Handle` → `UnsupportedPlatform` 在末尾），用户类型按源码顺序在后；继承不改变 id。
- **ISSUE-16 位图机制不变**：
  - 异常类紧凑序号按 struct 顺序给所有 `is_error` 类型分配，非异常类为 `usize::MAX`；
  - `ERR_MATCH_BITS` 仍按 struct id 索引、每行 8 字节、地址 `300032~300544` 不变；
  - 每个错误类的 bits 仍由“自身 + 父链上所有异常类的序号”左移或得到，用户异常祖先同样入位；
  - `ERR_TYPE` 仍写 struct id；异常类数量 >64 与 struct 总数 >64 的显式失败保持。
- 用户继承**不改变**异常匹配表的地址、大小、写法规约；本轮只让父链里出现用户异常类。

---

## 5. Copy 语义在继承下的边界（必答）

- 子类实例就是**平铺后的 struct 值**：赋值、作为函数参数传入、作为返回值时，
  深拷贝全部字段（祖先字段 + 自身字段），与 class 轮 `self` 按值语义一致。
- `Vec<T>` 字段仍保持既有引用语义（共享底层数据），不因继承改变。
- **不提供隐式向上/向下转型**：`let b: Base = child;`、`let c: Child = base;` 以及
  把子类实例传给声明为祖先类型的普通函数参数，均编译期报错，提示“继承类型间无隐式转换，
  请显式构造目标类型或用继承方法”。理由：无运行时类型标签，静默截断会破坏 Copy 语义与 catch 匹配。
- 不提供 `instanceof` / 运行时类型判断；普通用户类之间**不参与** catch 匹配（catch 只走错误链位图）。
- 字段访问 `child.x`（x 为祖先字段）按平铺布局直接读写，无需转换。

---

## 6. mangle 规则（必答）

- 方法内部名仍由**声明类型**生成：`__impl_<DeclaringType>_<method>`。
  - 继承来的方法保留**父类的**内部名（如 `__impl_Base_get`），不插入子类名；
  - 子类覆盖生成自己的内部名（如 `__impl_Child_get`），与父类名不同、不会冲突；
  - 用户不能定义同名的顶层函数（现有重名检查继续生效）。
- 重载后缀（ISSUE-18 的 `__impl_X_default$n`）**按声明类型的 default 集合独立编号**。
  由于 default 不继承（§3.2），跨父子类不存在后缀碰撞。
- 查找规则：接收者声明类型 → 父链逐层向上；命中第一个同名方法即停止。
  这是**编译期静态解析**，无 vtable、无运行时分派。
- 诊断始终显示源名（如 `get`）与声明类型（如 `Base`），不出现 `__impl_` 前缀。

---

## 7. 三端对拍用例集（含负例）

新增 `crates/injex-cli/tests/inheritance_smoke.rs`，正例均跑 interp / native / wasm 并逐字节比较：

| # | 用例 | 覆盖点 |
| --- | --- | --- |
| 1 | `class Base { x, fn get(self) }` / `class Child : Base { y, fn sum(self) }`，`c.get()` / `c.sum()` | 字段平铺 + 继承方法静态查找 |
| 2 | `size_of(Base)` / `size_of(Child)` + 父字段与子字段读写回环 | 平铺布局三端一致 |
| 3 | 子类覆盖 `fn get(self)`，调用 `c.get()` 返回子类实现 | 覆盖规则、内部名不同 |
| 4 | 子类继承白名单方法（`fn add(self, other)`）后 `c + d` | 运算符白名单沿父链 dispatch |
| 5 | 三层链 `A : Error` → `B : A` → `C : B`，`throw C` 后分别 `catch C/B/Error` | 用户异常链 + ISSUE-16 位图 + 序号≠struct id |
| 6 | 错误类子类的 `default` 写 `self.message` 与父字段，`throw default(Sub, ...)` | 构造含平铺 message，catch 不变 |
| 7 | 子类 `default` 调用 `default(Base, ...)` 取祖先值并复制父字段 | 祖先构造合法、父字段显式初始化 |
| 8 | 子类未声明 `default`，`Child { ... }` 字面量构造仍可用 | 字面量与 default 并存 |
| 9 | 子类实例传参 / 返回后修改副本，原对象不变 | Copy 语义覆盖祖先字段 |
| 10 | 两个 default 重载签名在子类，精确匹配三端一致 | 重载不继承、内部名 `$n` 独立 |

负例（编译期诊断，带行列号、无 panic）：

| # | 负例 | 期望诊断要点 |
| --- | --- | --- |
| 11 | `class C : A, B` / 继承 `Handle` / 继承 `Process` | 只单继承、禁用父类清单 |
| 12 | `class A : B` 且 `class B : A`（含间接环） | 继承环 |
| 13 | 子类声明与祖先同名字段 | 字段遮蔽禁止，指出祖先类型 |
| 14 | 子类覆盖方法签名不同（参数或返回类型） | 列两侧签名 |
| 15 | 子类 `default` 漏赋父字段 | 缺字段清单含祖先字段 |
| 16 | `default(Child, args...)` 只匹配父类签名 | 候选集只含子类，列出候选 |
| 17 | `let b: Base = child;` / 反向赋值 / 子类传给声明为祖先类型的普通函数参数 | 继承类型间无隐式转换 |
| 18 | `child.default(...)` / `Child::default(...)` | 构造函数调用语法 |
| 19 | 子类 `default` 内 `Child { ... }` 或 `default(Child, ...)` | 自构造禁止 |

复用并仍须全绿的现有回归：
`class_methods_smoke.rs`、`exception_match_bits_smoke.rs`、`sizeof_smoke.rs`、
`custom_types_smoke.rs`、`fmt_smoke.rs`。

---

## 8. 明确不做（负面清单）

- 多继承、接口 / trait、Mixin、泛型继承。
- 多态 / vtable / 虚方法表 / 运行时方法分派 / `super` 调用。
- 引用语义 / `&mut self` / 原地修改调用者对象 / 对象头 / 引用计数。
- 隐式向上 / 向下转型、`instanceof`、普通用户类参与 catch 匹配。
- 跨库继承（本轮仍只同文件顶层）；继承默认方法重载（仅 `default` 有重载）。
- 改 `ERR_MATCH_BITS` 地址、异常序号机制、prelude 顺序、struct 数 64 上限。
- 改 native 物理布局承诺或 `FieldStore` / `StructNew` 的 store 宽度规则（ISSUE-20/21 已定）。

---

## 9. 验收与提交边界

1. 本设计文档先以独立 `docs` commit 落地；**用户拍板后才动工**。
2. 实施轮按“parser 继承展开 → 方法查找/覆盖 → 测试 → 文档同步”分独立 `fix` / `docs` commit；
   不提交临时夹具。
3. 验收命令：`cargo test --workspace` 与 `cargo clippy --workspace --all-targets -- -D warnings`
   全绿，`git status --short` 为空。
4. 遇未覆盖分歧：停下、列证据、写 `KNOWN_ISSUES.md`，继续不受影响的项。
