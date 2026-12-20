# 自创标量类型：分步拍板方案（已逐项拍板 · 按 7 步实施）

> 状态：**方案已逐项拍板，按 7 个 commit 顺序实施**。第一步语法选 A（候选 C 不再讨论）；
> 第二步 1a / 1b / 1c / 白名单 / `__fmt__` / 符号性均按用户拍板结论定稿。
> 第①步（type 语法 + 声明/字面量）、第②步（升位+掩码 + `size_of` 逻辑值）、
> 第③步（类型类别 dispatch + `!= <= >= %`）、第④步（位运算 token 全链路）、
> 第⑤步（`__fmt__` + struct 默认格式）、第⑦步（wasm fuel）以及显式 `as` /
> 运算符返回规则收尾已落地；第⑥步（隐式转换声明表）按本轮范围继续挂账，
> 后续步骤见文末「实施顺序」。
> 依据：`docs/CUSTOM_SCALAR_RECONCILIATION.md`（对账）、`docs/CUSTOM_SCALAR_TYPE_DESIGN.md`（能力+难点）。
> 前置事实：`std_types`/`const`/`std` 轮次已完成推送（`3edc0de`/`8c9198b`/`fcf0c2b`），本方案不触碰。

## 第一步 · 分叉项（已拍：新类型类别 + 语法 A）

用户已拍：走"新类型类别"路线，引入类型声明语法、推翻"不引入 type 关键字"、CHANGELOG 记设计变更、
`is_struct` 谓词改类型类别谓词、白名单管道照搬。语法候选 **A 已选中，C 不再讨论**。

### 语法候选（A 已选）

三个候选共享：**符号性进类型身份**（`u12` 与 `i12` 是不同类型；见第二步第 4 项）、
bit 宽作为类型参数、impl 绑定新类型、白名单管道照搬。差别在声明形态与字面量。

| 候选 | 声明语法 | 字面量（能力 f） | 优点 | 成本/风险 |
| --- | --- | --- | --- | --- |
| **A. type 关键字 + 参数化（已选）** | `type U12 = scalar(bits: 12, signed: false);` | 后缀 `100u12`（沿用 `5i64`/`255u8`） | 单一 `type` 关键字统管别名与自创类型；参数化表达 bit/符号可扩展；后缀与现有惯例一致 | 实现细化：lexer 仅新增 `KwType=66` 与 `IntCustom=67`；`scalar`/`bits`/`signed` 按普通标识符解析；第①步未引入 IR `Custom` 变体；token 码值追加不 bump `.ixlib`（按 §模块拍板四门禁） |
| B. 专用关键字 `scalar`（未选） | `scalar U12(bits: 12, signed: false);` | 后缀 `100u12` | 与 `std_types` 别名（无新类型）区分更醒目；语法更短 | 多引入一个关键字 `scalar`；仍要后缀扫描；`type` 与 `scalar` 语义分叉需文档解释 |
| C. struct 复用 + 注解（不再讨论） | `struct U12 { @bits(12) @signed(false) }` 单字段 | 无专用后缀，靠 `U12::from(100)` | 不引入新关键字；复用现有 struct 设施 | 语义上仍是 struct，与"新类型类别"分叉结论矛盾；注解系统从零建；违背"推翻不引入 type"的拍板 |

**已选 A**。理由：用户已明确接受推翻"不引入 type 关键字"，A 用 `type` 承载两种声明最自然；
后缀字面量与现有 `u8`/`i64` 后缀机制同构（`lexer/lib.rs` 数字后缀扫描），增量明确。
B 的"醒目区分"价值有限且多一个关键字；**C 用户已明确不再讨论**。

### `type` 右侧形态与扩展性（文档约定）

- `type` 右侧保留**两种形态**：
  1. **别名形态**：`type MyInt = i32;`，名字映射到既有类型，与 `std_types` 别名同语义（零转换、IR 零改动）。
     目前别名仍由 `std_types` 关键字（`int` / `unsigned_int` / `float` / `double` / `char`）提供，
     `type` 的别名形态为保留语法，后续单独接入。
  2. **`scalar` 形态**：`type U12 = scalar(bits: 12, signed: false);`，本次引入的新类型类别，
     第①步已实现声明解析与 `uN`/`iN` 后缀字面量。
- **预留将来聚合视图（aggregate view）扩展位**：`type` 语法结构上保留第三种右侧形态，用于位级 struct 视图；
  本阶段不定义其语法与语义，不实施。
- 实现细节：token 码值只追加两个（`KwType=66`、`IntCustom=67`）；`scalar` 不是关键字，
  而是 `parse_type_decl` 按标识符字符串校验，故不为它分配 token 码值。

**CHANGELOG 设计变更记录**（已写入 `[Unreleased] ### Changed`）：
> - **设计变更：引入自创标量类型（推翻 v0.4「不引入 type 关键字」决策）**。原 `LIB_DESIGN.md:280-281`
>   决定自定义类型只复用 struct、不引入 type；本轮为支持"指定 bit 宽 + 自定义运算/转换/输出"改为新类型类别，
>   引入 `type ... = scalar(bits, signed)` 声明。旧 struct 程序不受影响（纯增量语法）；`std_types` 别名仍保留。

`is_struct` → 类型类别谓词（**第③步实施**）：把 `parser/src/lib.rs` 的 `is_struct` 与 `structs` 集合，
改为 `is_custom_type`（覆盖 `Named struct` ∪ `Custom scalar`），impl 绑定校验同步扩展。
白名单管道（desugar→MethodCall→`__impl_T_m`）照搬，仅把类型来源集合扩大。

## 第二步 · 逐项方案（已逐项拍板）

### 第 1 项 · 三难点各选一路线

#### 1a. bit 宽落地（✅ 已拍：升位存储 + 掩码）

| 路线 | 做法 | 三后端一致性 | 成本 | 对"指定内存 bit 数"的兑现 |
| --- | --- | --- | --- | --- |
| **1. 升位存储 + 掩码（已拍）** | 逻辑 bit 宽 N，物理统一用 i32/i64 承载；读写/运算后按 `(1<<N)-1` 掩码裁剪；有符号再符号扩展 | 高：三后端共用现有 i32/i64 压平（`ir_val_type`、`ir_basic_type`、interp `Value`），无需新增物理类型 | 低：codegen 零类型层改动，只需在运算/赋值路径插掩码；`size_of` 返回"逻辑字节"向上取整 | 低；三后端物理统一，无 ABI 分裂；`sizeof_smoke.rs` 断言模型不动 |
| 2. 逐后端物理不同 + 逻辑统一 | 原生 LLVM `iN` 真位宽、wasm i32+掩码、interp i64+掩码 | 低：三后端布局/ABI 分裂，`sizeof_smoke.rs` 一致性断言要重写 | 高 | 高（物理真实） |
| 3. 混合（仅原生真 iN） | 原生用 LLVM iN，wasm/interp 升位 | 最低 | 最高，不推荐 | 中 |

**已拍路线 1（升位存储+掩码）**。关键说明：这意味着"指定 bit 数"是**逻辑位宽/值域语义**，不是物理内存承诺——
即 u12 逻辑上只有 12 位有效、越界按掩码处理，但物理仍占 i32/i64 槽。这是保住"三后端 size_of 一致 +
不重写 ABI"的路线，代价是"内存真实占用 N 位"不成立（对账报告 2.2/2.3 的冲突按逻辑语义解决）。
`size_of` 返回逻辑值，一致性测试照旧保住。

#### 1b. 运算安全边界的 fuel（✅ 已拍：先 wasm）

调研结论：wasmtime 51.0.1 自带 fuel/epoch（默认 feature 即可用），但项目**完全未用**
（`runtime/main.rs` 只有 `Engine::default()`）。三后端现状：

| 后端 | 可行性 | 成本 | 落点 |
| --- | --- | --- | --- |
| wasm / .injx（最易） | 高 | 低 | `runtime/main.rs` 加 `Config::consume_fuel(true)` + `Store::set_fuel(N)`；**codegen 零改动** |
| 解释器（挂账） | 高 | 中 | `Interpreter` 加计数器，While 回边 / call_user 递归等求值分支扣减；需覆盖全部 eval 路径 |
| 原生 exe/elf/macho（挂账） | 仅粗粒度 | 中高 | 无运行时层：LLVM IR 插桩全局 fuel 计数器 + trap，或 CLI watchdog 超时 kill |

**已拍方案（实施时按 wasmtime 51.0.1 实际 API 修正）**：第一版只在 **wasm/.injx** 加 wasmtime fuel
（`Config::consume_fuel(true)` + `Store::set_fuel(N)`；该版本没有 `add_fuel`），预算默认 1,000,000,000，
显著高于 `tests/bench/throughput.ix` 的 1000 万次循环；可用 `INJEX_FUEL` 覆盖。
实例化阶段先用较小的 `INIT_FUEL`，实例化完成后再设为正式预算，避免小预算在实例化期误 trap。
**实施收窄**：死循环触发 `Trap::OutOfFuel`，runtime 输出 `Uncaught OutOfFuel` 并以退出码 1 结束，
**不是可 catch 的 Injex 异常**（原拍板中的"转成可 catch 异常"未实施，需在异常语义重新拍板后另行处理）。
**解释器 fuel 与原生 watchdog 挂账**，触发条件写明"CLI 提供 exe 运行入口时"。
深递归栈溢出不在 fuel 覆盖范围（三后端均是），**另行挂账**。文档需标注"fuel 仅 wasm 后端提供"的后端能力差异。

#### 1c. 隐式转换红线（✅ 已拍：限定作用域，一步到位）

三条路线的成本/风险（代码现状：`coerce_operand` `injex-ir/src/lib.rs`、`coerce_to_type` `injex-interp/src/lib.rs`，
文档四处 `LANGUAGE.md`、`LIB_DESIGN.md`、`PROGRESS.md`、`CHANGELOG.md`）：

| 路线 | 做法 | 改动面 | 风险 |
| --- | --- | --- | --- |
| 1. 全局推翻 | 所有类型可声明隐式转换 | coerce 两处 + 四处文档改写 + 三后端 + 静态检查同源 + 全量回归 | 最高：改变所有现存程序的赋值/传参语义 |
| 2. **限定作用域（已拍）** | 仅自创标量类型之间允许**声明的**隐式转换；内建 u8/i32/i64 之间红线不变 | coerce 两处加"若源/目标含 Custom 类型则查声明表"分支 + 新 `Instr::Cast`/转换表 + 三后端 + 文档改为"内建类型无隐式转换"口径 | 中：内建路径零改动→现有程序零回归；需从零建转换表/优先级/歧义规则 |
| 3. 降级显式（未选） | 不自创标量做隐式，只能显式转换函数 | 复用 `CastOp` 或 impl 命名方法，不动 coerce 与红线 | 最低：零回归；能力打折 |

**已拍路线 2，一步到位**：不做"显式打底 v2 升级"——两套规则表建两遍是假降本真加价。
纳入计划的从零建设三样：① 转换声明语法/表；② 优先级/传递性、与字面量推断的优先级、双向歧义规则；
③ 三后端对拍测试（IR `Cast`/调用路径 + interp + native + wasm）。内建类型路径零改动是回归安全的底线。

**实施收窄（本轮）**：拍板路线 2 的 ⑥（隐式转换声明表）**不在本轮实施**，继续挂账；本轮只落地显式 `x as T`
（内建整型 ↔ 自创标量，按位模式截断/符号扩展，不进重载）。显式 `as` 不是 ⑥ 的"显式打底 v2"，
也没有引入声明表、优先级或传递性；`coerce_operand` / `coerce_to_type` 的内建红线与 `size_of` 逻辑布局口径均不变。

## 第 2 项 · 白名单扩展面（✅ 已拍）

现状：`BinOp` 已有 `Mod/Ne/Le/Ge/And(&&)/Or(||)`（`parser/src/lib.rs`），
但白名单只映射 `Add/Sub/Mul/Div/Eq/Lt/Gt/Neg/Index` 9 个；
**原 lexer 没有位运算 token**（`& | ^ << >>`），`&& ||` 走独立的 `AndAnd/OrOr`。

| 批次 | 运算符 | 语法层是否已存在 | 成本 | 拍板 |
| --- | --- | --- | --- | --- |
| 必进 | 位运算 `and/or/xor/shl/shr`（& \| ^ << >>） | 否：需加 token + BinOp variant + IR/三后端运算符映射 | 高：词法/IR/三后端全链路 | **独立 commit 做**（第④步） |
| 同批 | `!=` `<=` `>=` `%` | 是：BinOp 已有，仅白名单未映射 | 低：只改白名单三张表（`Operator`/`method_name`/`operator_for_binop`）+ 错误文案测试 | **同批进**（第③步，与类型谓词改造一起） |
| 挂账 | `&&` `||` | 是（BinOp `And`/`Or`） | 中：短路语义会被方法调用破坏 | **挂账**：短路=控制流，与纯函数运算体前提冲突；理由写入文档 |
| 永不 | `=` 赋值 | 是 | — | 赋值不是可重载运算 |

## 第 3 项 · print 钩子（✅ 已拍：`__fmt__` 方法）

现状：print 分派封闭硬编码——IR `lower_print` 只认 i32/i64/bool/str，struct/Vec 直接报错；
三后端各写 helper；**无按类型名分派格式化的钩子**。

**已拍方案**：
1. 白名单新增特殊方法名 `__fmt__`（约定：`impl T { fn __fmt__(self) -> string { ... } }`，返回 string）。
2. IR `lower_print`：对 `Custom` 类型（及 struct）先查 `__fmt__` 方法——存在则脱糖为
   `ix_print_str(__impl_T___fmt__(val))`，复用现有 string 打印 helper；不存在则保留既有报错。
3. 三后端：脱糖后落到 `ix_print_str`，native/wasm **零新增 helper**；解释器 `Display` 分支调用该方法。
4. **struct 自动生成默认 `__fmt__`**：格式 `{field: value, ...}`；**自创标量必须用户显式声明 `__fmt__`**
   （输出形式是用户语义的一部分）。同一机制覆盖 struct 打印缺口（此前 interp 能打印、exe/pkg 不能）。
5. 成本：IR `lower_print` 分支 + interp `Display` 分支 + `__fmt__` 白名单校验 + 默认 `__fmt__` 生成 + 文档/测试；
   不改 native/wasm 打印代码。

> 风险点：`__fmt__` 返回 string 在 wasm 侧走字符串槽（`STR_SLOT`/`STR_LEN_OFFSET`），
> 复用 `ix_print_str` 路径已验证，无新 ABI。

## 第 4 项 · 符号性进类型身份 + 真 u32 挂账（✅ 已拍）

- **符号性进类型身份**：确认——`u12` 与 `i12` 是不同类型，符号性是类型声明的必填参数。
- **真 u32 挂账关闭**：确认，随本特性实施 commit 同步关闭；`LIB_DESIGN.md` 挂账段届时标记
  "由自创标量类型覆盖"，`KNOWN_ISSUES.md` 无独立 u32 ISSUE。**`f32` 因浮点不在本特性范围继续挂账**。

## 拍板清单（全部已勾定）

**第一步（已拍）**：[x] 新类型类别路线；[x] 语法候选 A（C 不再讨论）；[x] CHANGELOG 记设计变更（已写入 Unreleased）；
[x] 谓词改类型类别、白名单管道照搬。

**第二步（已拍）**：
- [x] 1a bit 宽落地：升位存储 + 掩码（逻辑语义），`size_of` 返回逻辑值，一致性测试保住。
- [x] 1b fuel：先 wasm（`Config::consume_fuel`，预算 > 1000 万次循环）；解释器 fuel + 原生 watchdog 挂账，
  触发条件"CLI 提供 exe 运行入口时"；深递归栈溢出另行挂账。
- [x] 1c 隐式转换红线：限定作用域（仅自创标量间声明的隐式转换），一步到位；内建类型红线不变。
- [x] 2 白名单：`!= <= >= %` 同批（三张表）；位运算 5 个独立 commit 全链路；`&& ||` 挂账（短路=控制流）。
- [x] 3 `__fmt__` 确认；struct 自动生成默认 `__fmt__`（`{field: value}`），自创标量必须显式声明。
- [x] 4 符号性进类型身份；真 u32 关闭动作与实施 commit 同步；`f32` 继续挂账。

## 实施顺序（每个 commit 均带回归锁 + 三后端对拍测试）

1. ① type 语法 + 声明/字面量（lexer 码值 66/67）——**已落地**（`custom_scalar_step1_smoke.rs`，5 项含三后端对拍）。
2. ② 升位 + 掩码布局 + `size_of` 一致性——**已落地**（`custom_scalar_step2_smoke.rs`，3 项含三后端对拍）：
   bit 宽 1..=64，≤32 位物理 i32 / >32 位 i64；`size_of` 返回 `ceil(bits/8)` 逻辑字节；未声明后缀与重复声明拒绝。
3. ③ 运算 dispatch 破谓词门槛 + 白名单扩 `!= <= >= %`——**已落地**
   （`custom_scalar_ops_smoke.rs`，2 项含三后端对拍与诊断文案）：谓词改为 struct ∪ 自创标量；
   三张表同批加 `ne/le/ge/mod`；`&& ||` 按拍板挂账。
4. ④ 位运算 token 全链路（5 个运算符，独立 commit）——**已落地**
   （`bitwise_smoke.rs`，2 项含三后端对拍）：token 68–72、IR/三后端映射、白名单 `and/or/xor/shl/shr`；
   `&& ||` 短路语义不变。
5. ⑤ `__fmt__` 钩子 + struct 默认格式——**已落地**（`fmt_smoke.rs`，3 项含三后端对拍）：
   显式 `__fmt__` 以字符串调用复用现有打印 helper；struct 默认内联 `{field: value}`；自创标量无 `__fmt__` 拒绝 print。
6. ⑥ 隐式转换声明表 + 规则（最重）——**挂账，本轮不实施**；显式 `as` 已落地但不等于隐式转换表。
7. ⑦ wasm fuel——**已落地**（`wasm_fuel_smoke.rs`，正常程序三端对拍 + 仅 wasm 端 fuel 耗尽）；
   wasmtime 51.0.1 用 `Store::set_fuel`，`OutOfFuel` 目前是不可 catch 的 runtime 失败。
8. 运算符返回规则 + 显式 `as` 收尾——**已落地**（`custom_scalar_ops_smoke.rs`，7 项三端对拍与负例）：
   同标量运算回卷、比较返回 bool、unsigned `neg` 拒绝、`as` 截断/扩展与非法目标诊断。

> 本文件记录最终拍板结果；未勾定项不存在。挂账项（⑥ 隐式转换表、解释器/原生 fuel、`&& ||`、深递归、
> `f32`、聚合视图、`type` 别名形态）在触发条件满足前不实施。
> `size_of` 继续返回逻辑字节数；FFI / C 互操作出现前不升格为物理布局 v2。
