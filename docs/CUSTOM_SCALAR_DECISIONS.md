# 自创标量类型：分步拍板方案（第一步分叉已定 · 第二步待逐项拍板）

> 状态：**仅方案，不动代码**。第一步分叉项用户已拍"新类型类别"路线；本文给出该路线下
> 第二步各项的具体方案/候选/成本评估，供逐项拍板。拍板一项实施一项，分 commit 落地。
> 依据：`docs/CUSTOM_SCALAR_RECONCILIATION.md`（对账）、`docs/CUSTOM_SCALAR_TYPE_DESIGN.md`（能力+难点）。
> 前置事实：`std_types`/`const`/`std` 轮次已完成推送（`3edc0de`/`8c9198b`/`fcf0c2b`），本方案不触碰。

## 第一步 · 分叉项（已拍：新类型类别）— 本轮补齐语法候选

用户已拍：走"新类型类别"路线，引入类型声明语法、推翻"不引入 type 关键字"、CHANGELOG 记设计变更、
`is_struct` 谓词改类型类别谓词、白名单管道照搬。下面给语法形态 3 个候选供选（含字面量 f）。

### 语法候选（选一）

三个候选共享：**符号性进类型身份**（`u12` 与 `i12` 是不同类型；见第二步第 4 项）、
bit 宽作为类型参数、impl 绑定新类型、白名单管道照搬。差别在声明形态与字面量。

| 候选 | 声明语法 | 字面量（能力 f） | 优点 | 成本/风险 |
| --- | --- | --- | --- | --- |
| **A. type 关键字 + 参数化**（推荐） | `type U12 = scalar(bits: 12, signed: false);` | 后缀 `100u12`（沿用 `5i64`/`255u8`） | 单一 `type` 关键字统管别名与自创类型；参数化表达 bit/符号可扩展；后缀与现有惯例一致 | lexer 加 `type`/`scalar`(码值 66/67) + 后缀扫描扩展；parser `Type` 加 `Custom(String)` 变体；token 码值追加不 bump `.ixlib`（按 §模块拍板四门禁） |
| B. 专用关键字 `scalar` | `scalar U12(bits: 12, signed: false);` | 后缀 `100u12` | 与 `std_types` 别名（无新类型）区分更醒目；语法更短 | 多引入一个关键字 `scalar`；仍要后缀扫描；`type` 与 `scalar` 语义分叉需文档解释 |
| C. struct 复用 + 注解 | `struct U12 { @bits(12) @signed(false) }` 单字段 | 无专用后缀，靠 `U12::from(100)` | 不引入新关键字；复用现有 struct 设施 | 语义上仍是 struct，与"新类型类别"分叉结论矛盾；注解系统从零建；违背"推翻不引入 type"的拍板 |

**推荐 A**。理由：用户已明确接受推翻"不引入 type 关键字"，A 用 `type` 承载两种声明最自然；
后缀字面量与现有 `u8`/`i64` 后缀机制同构（`lexer/lib.rs:463-470`），增量明确。B 的"醒目区分"价值有限且多一个关键字；
C 与新类型类别路线自相矛盾，不建议。

**CHANGELOG 设计变更记录**（用户要求，选 A 后写入 `[Unreleased] ### Changed`）：
> - **设计变更：引入自创标量类型（推翻 v0.4「不引入 type 关键字」决策）**。原 `LIB_DESIGN.md:280-281`
>   决定自定义类型只复用 struct、不引入 type；本轮为支持"指定 bit 宽 + 自定义运算/转换/输出"改为新类型类别，
>   引入 `type ... = scalar(bits, signed)` 声明。旧 struct 程序不受影响（纯增量语法）；`std_types` 别名仍保留。

`is_struct` → 类型类别谓词：把 `parser/src/lib.rs:1917-1919` 的 `is_struct` 与 `:1861-1863` 的 `structs` 集合，
改为 `is_custom_type`（覆盖 `Named struct` ∪ `Custom scalar`），impl 绑定校验 `:1389-1395` 同步扩展。
白名单管道（`:1900-2092` desugar→MethodCall→`__impl_T_m`）照搬，仅把类型来源集合扩大。

## 第二步 · 逐项方案（基于新类型类别路线）

### 第 1 项 · 三难点各选一路线

#### 1a. bit 宽落地（升位+掩码 vs 逐后端物理不同 vs 混合）

| 路线 | 做法 | 三后端一致性 | 成本 | 对"指定内存 bit 数"的兑现 |
| --- | --- | --- | --- | --- |
| **1. 升位存储 + 掩码（推荐）** | 逻辑 bit 宽 N，物理统一用 i32/i64 承载；读写/运算后按 `(1<<N)-1` 掩码裁剪；有符号再符号扩展 | 高：三后端共用现有 i32/i64 压平（`ir_val_type` 两档 `wasm.rs:87-89`、LLVM `ir_basic_type` `lib.rs:1490-1499`、interp `Value`），无需新增物理类型 | **低**：codegen 零类型层改动，只需在运算/赋值路径插掩码；`size_of` 返回"逻辑字节"向上取整，沿用 IR 常量折叠 | 低；三后端物理统一，无 ABI 分裂；`sizeof_smoke.rs` 断言模型不动 | 
| 2. 逐后端物理不同 + 逻辑统一 | 原生 LLVM `iN` 真位宽、wasm i32+掩码、interp i64+掩码 | 低：三后端布局/ABI 分裂，`sizeof_smoke.rs:48-74` 一致性断言要重写，新类型 `size_of` 口径三后端不同 | 高 |
| 3. 混合（仅原生真 iN） | 原生用 LLVM iN，wasm/interp 升位 | 最低 | 最高，一般不推荐 |

**推荐路线 1（升位存储+掩码）**。关键说明：这意味着"指定 bit 数"是**逻辑位宽/值域语义**，不是物理内存承诺——
即 u12 逻辑上只有 12 位有效、越界按掩码处理，但物理仍占 i32/i64 槽。这是唯一能保住"三后端 size_of 一致 +
不需要重写 ABI"的路线，代价是"内存真实占用 N 位"不成立（对账报告 2.2/2.3 的冲突按逻辑语义解决）。
若你要物理真实（FFI / 精确内存布局），必须选路线 2 并接受一致性机制重做——请拍板确认选 1 还是 2。

### 运算安全边界的 fuel 方案（难点二）

调研结论：wasmtime 51.0.1 自带 fuel/epoch（默认 feature 即可用），但项目**完全未用**（`runtime/main.rs:97` 只有 `Engine::default()`）。三后端现状：

| 后端 | 可行性 | 成本 | 落点 |
| --- | --- | --- | --- |
| wasm / .injx（最易） | 高 | 低 | `runtime/main.rs:97-126` 加 `Config::consume_fuel(true)` + `add_fuel(N)`（或 epoch 中断）；**codegen 零改动**（wasmtime 按指令自动扣 fuel） |
| 解释器（中） | 高 | 中 | `Interpreter` 加计数器，`injex-interp/src/lib.rs:523`（While 回边）、`:348`（call_user 递归）等求值分支扣减；需覆盖全部 eval 路径 |
| 原生 exe/elf/macho（最难） | 仅粗粒度 | 中高 | 无运行时层：①LLVM IR 插桩全局 fuel 计数器 + trap（新 helper + 跨平台终止语义）；②CLI watchdog 超时 kill（cli 当前不运行 exe，`main.rs:699-702`，且无法语言层 catch） |

**推荐方案（先 WASM，分阶段）**：
1. 第一版只在 **wasm/.injx** 加 wasmtime fuel（`Config::consume_fuel(true)` + `Store::add_fuel(N)`），死循环 trap 转成可 catch 的 Injex 异常；改动集中在 runtime，codegen 零改。
2. 解释器与原生 exe **第一版不做**，在文档标注"fuel 仅 wasm 后端提供"的后端能力差异（沿用 `ISSUE-1` 的错误文案先例，`KNOWN_ISSUES.md:28-36`）。
3. 预算 `N` 需显著高于 `tests/bench/throughput.ix:11` 的 1000 万次循环，否则 bench 回归；CI 不跑 bench（`.github/workflows/ci.yml`），但手动 bench 要能过。
4. 深递归栈溢出不在 fuel 覆盖范围（三后端均是），挂账独立项。

> 备选：若你要"三后端都有 fuel"，解释器可做、原生 exe 只能 watchdog 粗粒度——成本高且语义不齐，建议第一版不取。

### 隐式转换红线三选一（难点三）— 用户初步倾向"限定作用域"，成本评估如下

三条路线的成本/风险（代码现状：`coerce_operand` `injex-ir/src/lib.rs:1611-1645`、`coerce_to_type` `injex-interp/src/lib.rs:1102-1145`，
文档四处 `LANGUAGE.md:27-35`、`LIB_DESIGN.md:301`、`PROGRESS.md:9`、`CHANGELOG.md:172`）：

| 路线 | 做法 | 改动面 | 风险 |
| --- | --- | --- | --- |
| 1. 全局推翻 | 所有类型可声明隐式转换 | coerce 两处 + 四处文档改写 + 三后端 + 静态检查同源（`main.rs:611-635`）+ 全量回归 | **最高**：改变所有现存程序的赋值/传参语义，回归面覆盖每个 `let`/调用 |
| 2. **限定作用域**（用户倾向） | 仅自创标量类型之间允许**声明的**隐式转换；内建 u8/i32/i64 之间红线不变 | coerce 两处加"若源/目标含 Custom 类型则查声明表"分支 + 新 `Instr::Cast`/转换表 + 三后端 + 文档改为"内建类型无隐式转换"口径 | **中**：新类型分支单独走，内建路径零改动→现有程序零回归；但需设计转换表/优先级/歧义规则（从零） |
| 3. 降级显式 | 不自创标量做隐式，只能显式转换函数 | 复用 `CastOp`（`injex-ir/src/lib.rs:1414-1432`）或 impl 命名方法，**不动 coerce 与红线** | **最低**：零回归；能力打折（用户 c 项未满足） |

**对你倾向路线 2 的成本结论**：方向合理、可控——**内建类型路径零改动是最大优势**，回归集中在新增的自创标量分支，
不动现存程序语义。代价是要从零建三样东西（现有代码无 Base）：
① 转换声明语法/表（如 `impl U12 { convert_to i32 { ... } }` 的声明形式）；
② 优先级/传递性（A→B→C 是否自动）、与字面量推断的优先级、双向歧义；
③ 三后端对拍测试（IR `Cast`/调用路径 + interp + native + wasm）。
估算改动面 ≈ 路线 3 的 3～4 倍、路线 1 的 1/3。若你想降本，可先做路线 3 打底、路线 2 作为 v2。

## 第 2 项 · 白名单扩展面（位运算必进；其余给建议）

现状：`BinOp` 已有 `Mod/Ne/Le/Ge/And(&&)/Or(||)`（`parser/src/lib.rs:70-101`），
但白名单只映射 `Add/Sub/Mul/Div/Eq/Lt/Gt/Neg/Index` 9 个（`:103-115,1879-1898`）；
**lexer 完全没有位运算 token**（`& | ^ << >>` grep 零命中，`lib.rs` 运算符区只有 `AndAnd/OrOr` 等）。

| 批次 | 运算符 | 语法层是否已存在 | 成本 | 建议 |
| --- | --- | --- | --- | --- |
| 必进 | 位运算 `and/or/xor/shl/shr`（& \| ^ << >>） | **否**：lexer 无 token、parser 无 BinOp variant、IR `UnOp/BinOp` 无对应 | **高**：要加 5 个 token 码值（66~70，追加不 bump）+ 5 个 BinOp variant + 三后端 native/wasm 运算符映射（`lower_binop` `injex-ir/src/lib.rs:1713`、wasm encoder）+ 白名单表 + 错误文案测试 | 进，但**独立成段**实施（与其余解耦），因涉及词法/IR/三后端全链路 |
| 建议同批 | `!=` `<=` `>=` `%` | **是**：BinOp 已有，仅白名单未映射 | **低**：只改白名单三张表（`Operator`/`method_name`/`operator_for_binop`）+ 错误文案测试；IR/native/wasm 标量语义已存在 | **建议同批进**：与位运算共用一次白名单扩展，边际成本低；补齐比较与取模的自定义能力 |
| 不建议本批 | `&&` `||` | 是（BinOp `And`/`Or`） | 中：`&&`/`||` 有短路语义，脱糖为方法调用会破坏短路，需专门设计 | 暂不进，挂账（与运算符白名单"无短路自定义"现状一致） |
| 永不 | `=` 赋值 | 是 | — | 赋值不是可重载运算 |

**建议**：位运算（必进）+ `!= <= >= %`（低边际成本）**分两个 commit**，前者是语法/IR 全链路、后者是白名单表扩展；`&& ||` 挂账。

## 第 3 项 · print 钩子：`__fmt__` 方法方案（含补齐 struct 打印缺口）

现状：print 分派封闭硬编码——IR `lower_print`（`injex-ir/src/lib.rs:1514-1524`）只认 i32/i64/bool/str，
struct/Vec 直接报错；三后端各写 helper（interp `Display` `injex-interp/src/lib.rs:57-82`、
native `lib.rs:1418-1485`、wasm `wasm.rs:1371-1449`）；**无按类型名分派格式化的钩子**，
但 `Named` 在 AST 保留名字（`parser/src/lib.rs:47`）、`Value::Struct` 保留名字（`injex-interp/src/lib.rs:50`）。

**方案确认（用户拍板方向：`__fmt__` 方法）**：
1. 白名单新增特殊方法名 `__fmt__`（约定：`impl T { fn __fmt__(self) -> string { ... } }`，返回 string）。
2. IR `lower_print`：对 `Custom` 类型（及 struct 补齐缺口）先查 `__fmt__` 方法是否存在——存在则脱糖为
   `ix_print_str(__impl_T___fmt__(val))`，复用现有 string 打印 helper；不存在则保留既有报错（"print 不支持类型 …"）。
3. 三后端：因脱糖后落到 `ix_print_str`，native/wasm **零新增 helper**；解释器 `Display` 分支对含 `__fmt__` 的类型调用该方法。
4. struct 打印缺口：同一机制覆盖 struct（有 `__fmt__` 即可 print，无则维持报错），补齐 interp 能打印而 exe/pkg 不能的差异。
5. 成本：IR `lower_print` 一个分支 + interp `Display` 一个分支 + `__fmt__` 白名单校验 + 文档/测试；**无需改 native/wasm 打印代码**。

> 风险点：`__fmt__` 返回 string 在 wasm 侧走字符串槽（`STR_SLOT`/`STR_LEN_OFFSET`，`wasm.rs:41-69`），
> 复用 `ix_print_str` 路径已验证（`encode_print :1432`），无新 ABI。

## 第 4 项 · 符号性进类型身份 + 真 u32 挂账关闭（确认项）

- **符号性进类型身份**：确认——`u12` 与 `i12` 是不同类型，符号性是类型声明的必填参数（见语法候选 A/B 的 `signed:` 字段）。
  这是指定 bit 宽类型的自然组成部分，避免"同 bit 宽不同符号"的隐式混用。
- **真 u32 挂账关闭**：确认。`LIB_DESIGN.md:396` 与 `docs/CUSTOM_SCALAR_TYPE_DESIGN.md` 能力 a 的"真 u32 提前兑现"，
  随本特性（可声明 bit 宽 + 符号性 = 可表达 u32）落地而关闭；`KNOWN_ISSUES.md` 无独立 u32 ISSUE，
  只需在 `LIB_DESIGN.md` 挂账段把"真 u32"标记为"由自创标量类型覆盖（待本特性实施）"，
  `f32` 因浮点不在本特性范围**继续挂账**。
- 注意：这是"计划关闭"，实际关闭动作与本特性实施 commit 同步；本方案文档阶段不改挂账正文（保持不动代码/文档正文的边界）。

## 拍板清单（逐项勾定）

**第一步（已拍）**：[x] 新类型类别路线；[ ] 语法候选 A / B / C（推荐 A）；[x] CHANGELOG 记设计变更（选 A 后写入）；[x] 谓词改类型类别、白名单管道照搬。

**第二步（待拍）**：
- [ ] 1a bit 宽落地：路线 1 升位+掩码（推荐，bit 宽=逻辑语义）vs 路线 2 逐后端物理不同（物理真实，成本高）
- [ ] 1b fuel：先 wasm 后端（推荐）vs 三后端全做（原生 exe 只能 watchdog 粗粒度）
- [ ] 1c 隐式转换红线：路线 2 限定作用域（用户倾向，成本中）vs 路线 3 降级显式（成本最低）vs 路线 1 全局推翻（成本最高）
- [ ] 2 白名单：位运算必进 + `!= <= >= %` 建议同批（两个 commit）；`&& ||` 挂账
- [ ] 3 `__fmt__` 方案确认（含 struct 打印缺口）
- [ ] 4 符号性进类型身份 + 真 u32 挂账关闭确认（f32 继续挂账）

> 本文件为方案文档。以上未勾定项不实施；勾定后按项分 commit，并先复核 `CUSTOM_SCALAR_RECONCILIATION.md` 的对账结论。
