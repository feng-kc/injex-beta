# Injex 库系统（`.ixlib`）设计

> 版本：第一版（节 1：ISSUE-6 宏导出决策）
> 状态：用户已确认方案 a（宏随库导出、消费者侧展开、分两期）；**节 1～4 已实现并关闭**。
> 正式决策记录见本文档第 2 节；节 2（格式）、节 3（use 装载）、节 4（链接 + build --lib）落地对照
> 见第 3 节；全局缓存写入与失效（节 5）已实现，落地对照见第 3 节末。
> 注：本文档中的“第 N 节”指本文档章节；文中“库系统节 N”指库系统实施阶段，二者不同。

## 0. 前置说明：当前实现的硬事实

以下不是推测，是本轮对代码的核对结果，后续设计必须遵守：

1. **宏是 parse 阶段的纯 token 展开**。`macro_rules!` 的定义收集、调用记录、匹配展开全部在
   `crates/injex-parser/src/macros.rs`（约 839 行）完成；入口是
   `crates/injex-parser/src/lib.rs:394-436` 的 `parse_program`：
   收集 `MacroDef` → 注入 prelude → `expand_program`（第 423 行）→ 继承/校验/归一化。
   展开产物是普通 AST，最终 `Program` 里没有 `Item::Macro`。
2. **位置体系没有文件维度**。`Position { line, column }`（`injex-lexer/src/lib.rs:9-14`），
   展开时所有 token 的 `pos` 被统一改成调用点位置（`macros.rs:342-345`、`428-432`），
   错误链 `Trace = Vec<(usize,usize)>`（`macros.rs:15`）按 `(行,列)` 查 thread-local 表。
   要"定位回库源码"，必须先给位置加文件标识。
3. **ISSUE-4 的教训已固化**：`[]` 没有自描述类型，元素类型必须来自展开后 AST 所在的期望类型
   上下文（`injex-ir/src/lib.rs:1114-1129` 的 `lower_expr_expected`）；无上下文时必须显式报错，
   消息含"宏展开产物中无法推断空 Vec 的元素类型"，再由 CLI 追加 `宏调用链`。
   推论：**宏必须在消费者侧、调用点展开**，绝不能在库构建侧预先展开成带类型的产物。
4. **`use` 目前是占位**：`UseDecl`/`Item::Use` 只在 parser 出现（`lib.rs:339-344,359,650-656`），
   IR 的 `lower_program` 忽略它；文档 `LANGUAGE.md:70-76` 明示"语法层接受、运行时忽略"。
5. **`.ixlib` 没有任何实现**：只有 `KNOWN_ISSUES.md:137-150` 的决策项和
   `injex-codegen/src/pkg.rs:71-89` 的 `[exports] modules = []` 占位 manifest。

## 1. 节 1 决策：宏能否被库导出

### 方案 a：宏随 `.ixlib` 导出，`use` 后调用点展开

**编译模型**：消费者 parse → 读取库导出的宏表 → 注册为带命名空间的宏定义 →
`expand_program` 在调用点展开 → 校验/IR。库里的宏以**原始 token 流**保存，不是 AST、更不是 IR。

- **宏元数据格式**：`MacroDef { name, rules: [{ pattern_tokens, template_tokens, rule_pos }], def_pos }`
  的可序列化形式；`TokenKind` 需要稳定的数值编码，字面量保留原文；位置必须带文件 id；
  同时存宏表摘要（hash）供增量编译判断失效。
- **展开类型上下文**：展开发生在消费者 parse 阶段、校验与 lowering 之前，产物天然位于消费者的
  `let` / `return` / 调用实参上下文中，直接复用 `lower_expr_expected`；**不在库侧预展开**，
  不为宏产物存储任何类型信息；无期望类型时沿用 ISSUE-4 的"显式报错 + 宏调用链"策略。
- **错误定位回库源码**：位置升级为 `FileId + line + column`；展开 token 仍打调用点位置（保证
  下游错误指向消费者），同时 `MacroDef.rule_pos` 保留库内定义位置，展开期错误（未定义、无匹配
  规则、片段未绑定）输出"调用点 + 库中规则位置"双位置；`append_macro_trace` 的链条目携带文件。
- **命名空间**：宏名限定为 `库名::宏名`，本地宏优先，跨库同名冲突报错，不做隐式覆盖。

| 维度 | 评价 |
| --- | --- |
| 编译模型复杂度 | 中高：新增"加载库宏表"阶段；`defs` 从 `HashMap<String,_>` 改为限定名表；位置体系要加文件维度 |
| 缓存/增量编译 | 有额外依赖边：库宏 token 变更要使所有消费者失效；需把宏表 hash 纳入缓存键（节 5 必须处理） |
| 错误消息质量 | 最好：消费者调用点 + 库内规则位置双定位，类型错误复用 ISSUE-4 的上下文报错与调用链 |
| 对 `.ixlib` 格式的约束 | 最强：必须存原始 token 流、文件 id、宏表 hash、限定名导出表 |
| 与现有宏引擎关系 | 直接复用：展开语义不变，只是 `defs` 来源从单文件扩展到"本地 + 库导入" |
| 跨库类型推断正确性 | 正确：消费者侧展开保证上下文；库侧预展开一定会错（ISSUE-4） |

### 方案 b：宏仅限单文件，不进库

**编译模型**：库构建时按其自身文件正常展开，导出的 `.ixlib` 里**不得含任何宏定义或宏调用标记**；
消费者完全看不到库的宏表，现有 `parse_program` 一行不改。

- **库内使用宏的限制规则**：库源码内部可以用 `macro_rules!`，但必须在库构建期展开完毕；
  产物中若残留 `Item::Macro` 或 `\0injex-macro#` 标记，构建失败并报"库产物不得包含未展开宏"。
- **错误消息**：`lib::foo!()` 或未限定 `foo!()` 在库场景下分别报
  "库不导出宏，请改用普通函数或把宏定义复制到本地文件"；未定义宏错误区分本地与"来自库名"。
  位置体系无需改，所有错误仍是单文件坐标。

| 维度 | 评价 |
| --- | --- |
| 编译模型复杂度 | 最低：零新增阶段，现有引擎与位置体系完全不动 |
| 缓存/增量编译 | 最简单：库产物无 token 依赖，变更只影响 ABI/IR 层，无宏失效传播 |
| 错误消息质量 | 够用但功能受限：能说清"不导出"，无法提供库内规则位置；用户需复制宏 |
| 对 `.ixlib` 格式的约束 | 最弱：不存宏段；仅需保留可选段与"产物无宏"断言 |
| 与现有宏引擎关系 | 完全不变 |
| 跨库类型推断正确性 | 不适用（无跨库宏）；库自身展开仍走 ISSUE-4 上下文规则 |

### 方案 c（第三选项）：受限导出——只导出无片段捕获的模板宏

**编译模型**：允许库导出"纯替换模板"——定义体中**不含 `$` 绑定**的宏（常量、固定表达式、
固定语句模板）。`use` 后在调用点做直接 token 替换，不进入模式匹配引擎。

| 维度 | 评价 |
| --- | --- |
| 编译模型复杂度 | 介于 a/b：复用 a 的加载阶段和文件位置，但跳过 pattern/template 匹配与重复片段 |
| 缓存/增量编译 | 同 a，需要依赖边与 hash，但宏表更小、规则更简单 |
| 错误消息质量 | 同 a 的双定位；语义简单，几乎不会出现片段绑定类错误 |
| 对 `.ixlib` 格式的约束 | 同 a，但宏记录只需 `template_tokens + pos`，无 pattern 段 |
| 覆盖能力 | 只覆盖"导出常量/常用表达式"，覆盖不了 `vec_of!` 这类带捕获的宏 |

## 2. 正式决策记录（节 1 结论）

> **决策（用户已确认，2026-12-13）：采用方案 a——宏随 `.ixlib` 导出，消费者 `use` 后在调用点展开，分两期落地。** 本节自此关闭。
>
> **架构约束（源自 ISSUE-4，强制，不得绕过）：宏只能在消费者侧、调用点展开；严禁库构建侧预展开。**
> 理由：`[]` 等宏展开产物没有自描述类型，元素类型必须来自消费者上下文
> （`injex-ir/src/lib.rs:1114-1129` 的 `lower_expr_expected`）。库侧预展开会丢失该上下文，
> 必然重现 ISSUE-4“无法推断空 Vec 的元素类型”。未来除非有显式新决策覆盖本条，任何节的实现
> 都不得在库侧把宏展开为带类型产物，也不得为宏产物存储类型信息。
>
> **第一期能力边界**：仅支持现有单文件宏能力——五类片段（`expr`/`ident`/`literal`/`ty`/`stmt`）、
> `$($x),*` 重复、嵌套宏调用；限定名 `库名::宏名` 从第一期就有。明确不做递归生成 `macro_rules!`、
> 嵌套重复模板（现有引擎已拒绝，库导出不放宽）。
>
> **已知代价（接受）**：库宏变更会使所有消费者缓存失效（无精确依赖图）。本节仅登记为输入约束；
> **库系统节 5 必须给出“库宏 hash”设计**并纳入消费者缓存键，不得省略。
>
> **验收锚点**：`tests/lib_macro_export.ix`（库导出宏 + 消费者 use + 调用点展开 + 类型推断正确），
> 当前为不可运行占位，库系统节 3/4 落地后启用。详见本文档第 5 节。

**采纳理由（原推荐依据，保留备查）：**

1. **语义最贴合现状**：现有宏本来就是 parse 阶段 token 展开、调用点退化成普通 AST。a 只是把
   `defs` 的来源从"当前文件"扩展为"当前文件 + 库导入"，不引入新的展开语义，回归面最小。
2. **这是 ISSUE-4 唯一正确的方向**：空 `Vec`、无自描述字面量的类型必须来自消费者上下文，只有
   "消费者侧展开"成立；b 虽然回避了问题，但也让库无法提供任何语法便利，用户只能复制粘贴，
   与 `.ixlib` 的初衷相悖。
3. **文件维度位置是节 3/4 的公共基础设施**：跨库符号解析、链接冲突定位同样需要知道"哪个库的
   哪一行"。因此 a 的位置改造成本不是 a 专属，节 3 迟早要付；趁节 1 一次做完更省。
4. **复杂度可用边界控制**：第一期只支持与现有单文件宏相同的能力（五类片段、`$()*` 重复、
   嵌套调用），**明确不支持递归生成 `macro_rules!`、嵌套重复模板**；限定名 `库名::宏名` 从第一天
   就有，避免以后补命名空间破坏产物兼容。

**备选（未采纳）**：b（库不导出宏）是“最快拿到 `.ixlib`、诊断风险最低”的安全退路；
c（仅导出无捕获模板宏）是 a 的低成本缩水版。用户已确认选 a，二者仅作决策留档，不实施。

## 3. 对节 2（`.ixlib` 文件格式）的输入：约束清单

无论最终选 a / b / c，节 2 的文件格式必须满足以下约束（a/c 为强约束，b 为保留约束）：

| 编号 | 约束 | a | b | c |
| --- | --- | --- | --- | --- |
| F1 | 文件头含 `format_version` 与 `macro_model = none / restricted / full` | 必 | 必 | 必 |
| F2 | 预留可选 `[macros]` 段；`none` 时为空且消费者必须忽略 | 必 | 必（占位） | 必 |
| F3 | 位置可序列化：`FileId + line + column`，`FileId` 能映射到库源文件路径 | 必 | 必（供节 3 跨库诊断） | 必 |
| F4 | 导出符号表必须限定名（库名前缀），本地符号优先、跨库冲突报错 | 必 | 必 | 必 |
| F5 | 存源码/导出表摘要（hash），供节 5 增量编译判断失效 | 必 | 必 | 必 |
| F6 | `[macros]` 记录保存**原始 token 流**（非 AST / IR），含 `pattern_tokens`、`template_tokens`、`rule_pos`、`def_pos` | 必 | 否 | 仅 template |
| F7 | 库产物不得出现半展开状态：要么保留未展开宏定义（a/c），要么完全无宏（b） | 必 | 必 | 必 |
| F8 | **不为宏展开产物存储类型信息**；类型由消费者上下文提供（ISSUE-4） | 必 | 必 | 必 |
| F9 | 保留库源文件路径/名称元数据，供"调用点 + 库内规则位置"双定位诊断 | 必 | 可选 | 必 |
| F10 | `use` 的语义定义为"加载库符号表"；宏表必须在消费者 `expand_program` 之前装载 | 必 | 不适用 | 必 |

### 节 2 落地对照（已实现，方案 a）

实现位于 `crates/injex-codegen/src/ixlib.rs`，格式说明见 `INJX_FORMAT.md` 的 Foreign libraries 章节。

| 编号 | 落地情况 |
| --- | --- |
| F1 | `manifest.toml` 的 `[injex].version = "0.1"` 与 `macro_model = none/restricted/full`（`MacroModel` 枚举） |
| F2 | ZIP 内含可选 `macros.bin`；`none` 时宏表须为空且 `read_library` 拒绝非空，消费者忽略宏段 |
| F3 | `SrcPos { file_id, line, column }` 随宏/规则/token 一同序列化，`file_id` 由 `sources.toml` 映射路径 |
| F4 | `ExportedMacro.name` / `exports.symbols` 强制 `库名::` 前缀，构建时校验，否则拒绝 |
| F5 | `[macros].hash` = FNV-1a 64（覆盖 `macros.bin` + `exports.symbols`）；`read_library` 校验一致性，节 5 据此失效全部消费者 |
| F6 | `macros.bin` 存 `pattern`/`template` 原始 `Vec<Token>`（codec 1，小端）+ `rule_pos`/`def_pos`；token 字节序列往返无损 |
| F7 | 格式只容纳完整未展开宏定义；`none` 与宏表非空互斥校验，不存在半展开态 |
| F8 | `macros.bin` 不含任何类型信息；类型由消费者上下文推断（架构约束，测试 `macro_table_stores_raw_tokens_only_no_type_info`） |
| F9 | `sources.toml` 的 `[files].files` 数组保存库源路径，索引即 `FileId`，供双定位诊断 |
| F10 | 节 3 已在消费者 `expand_program` 前经 `parse_program_with_macros` 注入库宏；`use` 装载语义已实现 |

### 节 3 落地对照（已实现，`use` 装载与库符号表）

实现位于 `crates/injex-codegen/src/library.rs`（装载层）、`crates/injex-parser/src/lib.rs`
（`scan_use_modules` / `parse_program_with_macros`）、`crates/injex-cli/src/main.rs`（CLI 集成）。

- **搜索优先级**：`--lib-path` > 当前源文件目录 > `~/.injex/cache/<name>-*/`；全局缓存只读，
  目录缺失/为空静默跳过（写入留节 5）。未找到时错误列出全部实际搜索路径。
- **版本校验**：`LibraryLoadError::VersionIncompatible` 带库版本与请求版本（`IXLIB_FORMAT_VERSION`）双方版本号。
- **冲突语义（节 4 链接语义预演，测试钉住）**：本地符号优先、遮蔽库符号不报错；
  两个库导出同名符号报 `SymbolConflict`。`LibraryRegistry` 提供 `resolve`/`is_local`。
- **verbose 日志**：装载成功打印 `injex: 已装载库 '<name>'（格式版本 <v>，来源 <path>）` 到 **stderr**
  （不污染 `injex run` 的 stdout 程序输出）。
- **架构约束**：库宏以原始 token 流从 `.ixlib` 读出（`read_library`），经 `ExportedMacro -> MacroDef`
  仅搬运 token 与位置、不注入类型；消费者侧调用点展开，类型由 `let e: Vec<i64>` 上下文推断。

### 节 4 落地对照（已实现，跨库符号链接 + 宏表接入 + build --lib）

实现位于 `crates/injex-parser/src/{lib,macros}.rs`（双定位与宏提取）、
`crates/injex-codegen/src/{ixlib,library}.rs`（前缀复核 + 冲突增强）、
`crates/injex-cli/src/main.rs`（CLI 集成）。

- **`build --lib`**：`injex build --lib tests/libsrc/mylib.ix [-o out.ixlib]`。宏停在展开前由
  `collect_macro_defs` 收集（原始 token 流），加库名前缀写入宏表；顶层 `fn`/`struct`/`class`
  名加前缀写入 `exports.symbols`；`macro_rules` 只进宏表不重复计入符号表。`--mode` 仅在非
  `--lib` 构建时必填。端到端测试以真实 CLI 从库源构建 `.ixlib`，不再用 API 手搓 token。
- **双定位（F3/F9）**：`SourcePos { file_id, line, column }` 随 `MacroDef`/`MacroRule` 进入展开器；
  CLI 装载库后注册全局文件表并把每个库的 `SrcPos.file_id` 重映射到全局基址（`file_id=0` 为
  消费者主文件，`>=1` 索引库文件表）。展开期规则错误经 `macro_error_with_src` 给出“库内规则位置”；
  IR 错误经 `append_macro_trace` 追加“宏调用链 + 库内规则位置”。`ExportedMacro -> MacroDef`
  转换锁有单测保证不丢 `file_id`/`line`/`column`。
- **链接深度（约定）**：仅做“符号解析与校验”。`库名::符号` 限定路径校验导出表存在性；
  宏调用 `库名::宏!()` 交消费者调用点展开；**真实跨库函数调用**明确报
  “库符号已解析但 .ixlib 不含可执行代码（代码分发为节 2 格式 v2 预留）”，不静默降级为
  “未定义函数”。可执行代码分挂账见 `KNOWN_ISSUES.md` ISSUE-6。
- **冲突机制 A + 消歧（F4）**：两个库导出同名符号直接报错，错误含双方库名 + `.ixlib` 路径 +
  库内文件位置，并提示用 `库名::符号` 限定名消歧。本地同名符号（fn/struct/class/macro）
  遮蔽库导出（local-wins），只在 verbose/stderr 打印“本地 fn helper 遮蔽了库 mylib::helper”，
  不进错误流。
- **防篡改复核**：`read_library` 校验限制名导出表每一项的库名前缀与 `[package].name` 一致；
  不一致报“库包声明名与导出前缀不一致，可能已损坏/被篡改”，区别于普通符号冲突。该校验独立于
  hash——仅改声明名不会破坏 hash，但会让导出前缀自相矛盾。
- **架构约束不变**：库侧不预展开、不为宏产物存类型；限制名 `库名::宏名` 从第一天就有。

### 节 5 落地对照（已实现，全局缓存写入与失效）

实现位于 `crates/injex-codegen/src/cache.rs`（记录 / 判定 / 原子写）、
`crates/injex-codegen/src/library.rs`（缓存候选过滤）、`crates/injex-cli/src/main.rs`（写入与重建触发）。
端到端测试 `crates/injex-cli/tests/lib_cache_smoke.rs`，单测覆盖 7 项。

- **失效策略：内容 hash（方案 a）**。每次 `use` 读取记录中的 `source_path`，以 FNV-1a 64 计算源码摘要，
  与 `source_hash` 比对；同秒修改、空白改动、时钟回拨均不会漏判。未采用 mtime 是因为秒级精度会漏判
  同秒修改，且跨机拷贝 / git checkout 会误判。
- **缓存布局**：`~/.injex/cache/<name>-<version>/{<name>.ixlib, record.toml}`，`<version>` 取 `.ixlib`
  格式版本 `0.1`。目录名跨编译器补丁稳定；编译器升级由记录字段判定并原地覆盖，不新建目录。
- **记录字段**：`lib_name`、`lib_version`、`source_path`、`source_hash`、`built_at`（Unix 秒）、
  `injex_version`（编译器版本）、`ixlib_format_version`。编译器升级、格式升级、库名不符、版本段不符
  均判失效；`.ixlib` 宏表 hash（F5）仍由格式层 `read_library` 复核，两者独立。
- **写入时机与并发**：`injex build --lib` 除用户 `-o` 输出外自动写缓存；`.ixlib` 与 `record.toml`
  各自写 `*.tmp-<pid>-<n>` 后 `rename` 原子替换，先替换 `.ixlib`、最后替换 `record.toml`（提交点）。
  写缓存失败只在 stderr 告警，不阻断构建。
- **失效重建**：`use` 装载前，若不存在 `--lib-path` / 当前目录候选，且缓存判定失效且记录仍保有源路径，
  则从该源重新构建并覆盖缓存，随后仍走原装载顺序；重建失败只跳过缓存，缓存永不成为致命错误源。
- **容错**：记录损坏 / 缺失、`.ixlib` 半写、版本不符、源缺失一律判为失效并静默跳过，装载层只把
  通过新鲜度校验的缓存目录纳入候选。README 式保证：`--lib-path > 当前目录 > 全局缓存` 优先级未变。
- **测试锚点**：写入→复用免重建（record 未被重写）、源码摘要变化→失效重建且二次运行稳定、`.ixlib`
  损坏→自愈、`--lib-path` 压过缓存；单测另覆盖编译器版本升级失效、Windows 路径记录往返、临时文件无残留。

## 4. 明确不做

- ISSUE-7（异常元数据二进制分发）——单独阶段。
- 任何 symbiosis / 平台后端工作。
- 递归生成 `macro_rules!`、嵌套重复模板（现有引擎已拒绝，库导出不放宽）。
- 节 2～5 的实现（文件格式、`use` 解析、链接器、缓存）已逐个落地；剩余全量回归等属于后续阶段，
  均在节 1 确认后按节推进。

## 5. 最小可执行验收锚点

- 夹具：`tests/lib_macro_export.ix`，覆盖ISSUE-6 决策声明的最小闭环：
  **库导出宏 + 消费者 `use` + 调用点展开 + 类型推断正确**。
- 断言形态（库系统节 3/4 落地后启用）：库侧导出一个产生空 `Vec` 的宏（如 `empty_vec!()`），
  消费者 `use` 该库并以限定名 `libname::empty_vec!()` 在 `let e: Vec<i64>` 期望上下文中调用；
  要求展开后元素类型由消费者上下文推断成功、`e.push(42i64)` 成立、解释器与 `-m pkg` 输出一致。
  该断言直接锚定本文档第 2 节的“消费者侧展开”架构约束与 ISSUE-4 的类型推断回归。
- 当前状态：**已解除占位并端到端运行**（库系统节 3 起，节 4 改为 CLI 构建库）。集成测试
  `crates/injex-cli/tests/lib_export_smoke.rs` 先用真实 CLI 从库源 `tests/libsrc/mylib.ix`
  执行 `injex build --lib` 产出 `mylib.ixlib`（不再用 API 手搓 token），再运行该夹具：
  `injex run tests/lib_macro_export.ix --lib-path <dir> --verbose`，
  断言 stdout 为 `1\n42`、stderr 含 verbose 日志。`cargo test --workspace` 自动覆盖。

## 6. 本节状态（节 1：已关闭）

- [x] a / b / c 方案对比与推荐（本文件第 1、2 节）
- [x] 对节 2 文件格式的约束清单（本文件第 3 节）
- [x] 用户确认方案 a（宏随库导出、消费者侧展开、分两期）
- [x] 把确认结果写成正式决策记录并关闭本节（本文件第 2 节）
- [x] 最小可执行验收锚点夹具落盘为不可运行占位（本文件第 5 节）
- [x] 全量测试 + `clippy -D warnings` 全绿后，独立 commit `v0.5-lib: s1 ...` 并 push

## 7. 节 5 状态（全局缓存：已关闭）

- [x] 编码前产出内容 hash vs mtime 的失效策略对比与推荐（内容 hash）
- [x] 记录字段与目录版本语义（`source_hash` / `built_at` / `injex_version` / 格式版本）
- [x] 原子写入（临时文件 + `rename`，record 为提交点）
- [x] 容错读取：损坏 / 过期 / 版本不符静默跳过，缓存不成为故障源
- [x] 失效重建：仅无更高优先级候选时从记录源路径重建覆盖
- [x] 四类必需端到端测试 + 编译器升级单测
- [x] 全量测试 + `clippy -D warnings` 全绿后独立 commit `v0.5-lib: s5 ...` 并 push

## 8. 自定义类型 + 运算符重载（第一版：已关闭）

用户确认的三项设计（先对比、后实施）：

1. **a1：方法调用脱糖为自由函数 `Point::add`**。parser 归一化阶段把白名单运算符改写为
   `mangle_method` 修饰名调用；IR 不新增 method 节点，三后端与 `.ixlib` 导出链路零改动。
   白名单：`add/sub/mul/div/eq/lt/gt/neg/index`（对应 `+ - * / == < >`、一元 `-`、`[]`）。
   仅左侧 dispatch：`1 + p` 报错并提示“请写 p + 1”，不暴露 `__impl_*` 内部名；
   每个白名单运算符各有一条错误文案测试。
2. **b1：解释器 struct 用槽位向量**。`Value::Struct(String, Vec<Value>)` 按声明顺序存字段，
   字段名经 struct 定义映射为索引；替代原 `HashMap`，消除字段访问的字符串哈希。
3. **复用现有 `struct`，不引入 `type` 关键字**。`class` 经核实与 `struct` 完全等价
   （同一 parser 分支 + `class_is_equivalent_to_struct` 测试），文档标注“`class` 为 `struct` 同义词”。

### 8.1 规范布局与 `size_of()`（按“修现存 bug”记）

修复前 `StructInfo.size` 按 wasm32 口径算（`string` 字段 4 字节 → `struct S { p: string, x: i32 }`
为 8），原生后端按 64 位物理布局算（16），`size_of()` 若取物理值会三后端不一致。

- 在 `injex-ir` 抽出唯一规范布局 `canonical_layout` / `StructInfo::layout`：
  声明顺序 + 自然对齐，指针槽（`string` / `Vec` / struct）4 字节，`i64` 8 字节且 8 字节对齐，
  末尾对齐到 8。IR 字段偏移、`size_of`、解释器槽位索引都取自它。
- **决定：逻辑大小 ≠ 原生物理大小**。原生后端保留自身 8 字节指针槽的 malloc 布局，
  `size_of()` 返回规范逻辑大小；字段偏移不暴露给用户，差异不可观测。
- **挂账（FFI / C 互操作）**：FFI 章节出现时，逻辑布局必须升格为物理布局（布局规范 v2），
  届时需重新审视 4 字节指针槽并重新评估三后端一致性策略。
- **挂账（class 分化）**：若将来引入引用语义，`class` 可能与 `struct` 分化；本节不处理。
- 三路一致性测试 `crates/injex-cli/tests/sizeof_smoke.rs` 用上述 `struct S` 断言解释器、
  `-m exe`、`-m pkg` 都输出 `8`。

### 8.2 范围外（按骨架严格执行）

泛型、trait/接口、隐式转换、运算符镜像 fallback、自由函数运算符重载、`#[repr]` 控制、
字段偏移暴露、析构 / 所有权语义；白名单外运算符一律不映射。

### 8.3 验收

- `crates/injex-cli/tests/custom_types_smoke.rs`：9 个白名单运算符正例（三后端）、
  9 条“请写 …”错误文案、白名单外不映射、嵌套 struct 槽位顺序与字段写回。
- `size_of` 三路一致性、`struct`/`class` 既有回归全部通过。

## 9. `.ixlib` 完善前置核对报告（只核对，不实施）

> 本节是下一阶段“模块系统与标准库”的设计输入，依据当前代码逐项核对，不含任何实现改动。
> 前置加固（内置模块保留名 + 共享常量 + 符号校验豁免）已随 commit `53820f7` / `53ceb05` 落地，
> 两集合定义见 `injex-ir/src/lib.rs` 的 `BUILTIN_MODULES` / `BUILTIN_API_NAMESPACES`。

### 9.1 `.ixlib` 格式现状盘点

| 项 | 现状 | 证据 |
| --- | --- | --- |
| 物理容器 | ZIP：`manifest.toml` + `macros.bin` + `sources.toml` | `ixlib.rs:1-8` |
| 格式版本 | `IXLIB_FORMAT_VERSION = "0.1"`，独立于 `.injx` 的 `FORMAT_VERSION` | `ixlib.rs:26` |
| 符号表结构 | `[exports]` 下 `modules = []`（当前恒空）/ `macros = [...]` / `symbols = [...]`（限定名 `库名::符号`）/ `permissions = [...]` | `ixlib.rs:151-159`、`LibraryPackage.exports` `ixlib.rs:122` |
| 宏表 | `macros.bin` 原始 token 流，`MACRO_CODEC_VERSION = 1`、magic `IXMACRO1`；hash = FNV-1a 64 覆盖 macros.bin + exports | `ixlib.rs:28-30,347` |
| symbiosis 痕迹 | **无**：`ixlib.rs` / `library.rs` / `cache.rs` 均无 `symbiosis` / `BUILTIN` 字样 | grep 全空 |
| 结论 | 当前 `.ixlib` 不携带模块/内置模块语义。import 节若让 `modules` 非空或引入模块级解析，**须 bump `IXLIB_FORMAT_VERSION`（0.1→0.2）** 并在 `read_library` 加版本兼容分支；否则旧读者会静默忽略新字段。 | — |

### 9.2 `use` → `import` 迁移面预估

| 文件 | 触及点 | 改动性质 |
| --- | --- | --- |
| `injex-lexer/src/lib.rs` | `TokenKind::Use` 编码固定为 `13`（`lib.rs:239`），`from_code(13)` 对称（`lib.rs:307`） | 新增 `Import` 须分配新码值（如 59 之后扩展上界），**不得改 13**；`Display`/关键字映射（`lib.rs:169,676`）同步 |
| `injex-codegen/src/ixlib.rs` | `token_kind_codes_are_stable_and_roundtrip` 钉住 `Eof=1` / `Dot=58` / `from_code(0)=None` / `from_code(59)=None`（`ixlib.rs:582-604`） | 扩码值须同步改上界断言；`macros.bin` 里已往 token 流的码值解释不变，故历史 `.ixlib` 仍可读 |
| `injex-parser/src/lib.rs` | `UseDecl`（`lib.rs:405`）、`Item::Use`（`425`）、`parse_use`（`743`）、`scan_use_modules`（`1592`） | import 语法可复用 `UseDecl` 结构或新增 `ImportDecl`；`scan_use_modules` 是最靠近装载的扫描面，须决定扫 use / import / 两者 |
| `injex-cli/src/main.rs` | 装载循环 `for name in scan_use_modules(...)`（`main.rs:460`） | 迁移时此处是单一分支点，须统一处理 use（过渡期保留）与 import |
| 测试 | `builtin_use_smoke.rs`、`builtin_reserved_name_smoke.rs`、`lib_export_smoke.rs`、`lib_cache_smoke.rs` 均以 `use X;` 写夹具 | import 落地后须决定：夹具迁 import / 保留 use 兼容测试；`use symbiosis;` 废弃路径由 import 节定，前置加固不删除它 |

### 9.3 内置模块集合与 `.ixlib` 装载的交互点

当前内置判定已收敛为 `injex-ir` 两集合（前置加固引入）：
- `BUILTIN_MODULES`（`symbiosis`）：装载循环 `main.rs:465` `continue` 豁免，构建侧保留名拒绝。
- `BUILTIN_API_NAMESPACES`（`host`/`inject`/`net`/`mem`）：符号校验 `main.rs:398` 豁免，构建侧保留名拒绝。

import 节落地时，需统一/审视的分支点：

1. **装载循环单一入口**（`main.rs:460-480`）：目前内置模块在最前面 `continue`，用户库走 `load_library`。import 若引入“内置模块也进 registry 共享装载管道”，须在此决定是否仍豁免、还是让内置模块以特殊 package 进表。
2. **符号校验**（`main.rs:398`）：现靠 `is_builtin_api_namespace` 豁免前缀。若内置模块进 `lib_names`，这条豁免是必须保留的第二层保险（已有单测 `real_library_symbols_are_still_checked` 防误伤）。
3. **保留名校验**（`main.rs:763,771`）：构建侧已堵住内置名 / API 前缀，import 节新增内置模块时只需往两集合登记，不新增分支。
4. **parser 路径调用归一化**（`injex-parser/src/lib.rs:1136,2075`）：`host::list` 等拼成字符串名交给 `symbiosis_signature`。import 若改变路径解析，须确认内置 API 名不被改写。

### 9.4 缓存路径与内置模块

- `cache.rs` 全文无 `symbiosis` / `BUILTIN` 引用；`valid_name()`（`cache.rs:72`）只校验标识符字符，不区分内置名。
- `maybe_rebuild_stale_cache`（`main.rs:861`）只在装载循环中被调用，而内置模块在 `main.rs:465` 已被 `continue` 跳过 → 内置名**永不触达**缓存重建路径。
- `build_library_bytes` 的保留名拒绝（`main.rs:763,771`）同时堵住“用内置名构建后写入缓存”的源头。
- 结论：缓存层对内置模块无残留引用，import 节无需改缓存路径；若届时让内置模块可缓存，属新设计决策，须单独评估。

### 9.5 交给模块系统设计节的待决项

1. `.ixlib` `IXLIB_FORMAT_VERSION` 是否随 import 节 bump（建议：只要 `modules` 语义变化就 bump 到 0.2）。
2. `use` 的废弃路径：过渡期保留（当前已定），import 节决定何时弃用、是否给迁移诊断。
3. 内置模块是否进 `LibraryRegistry`：当前豁免不进表；若要统一管道，须定义内置 package 的 `source_files` / `macro_model`（建议 `None`）/ 符号来源。
4. `TokenKind::Import` 码值分配与历史 `.ixlib` 宏 token 流兼容验证。

> 本节核对报告已作为输入并入 `docs/MODULE_SYSTEM_DESIGN.md`（模块系统设计，四点已拍板并实施）。
> 该文档据此固化四个拍板点：import 语法形态、命名空间规则、use→import 迁移路径、`.ixlib` 版本策略。

## 10. std_types 别名（第一版：A 方案，名字层映射、零转换）

### 10.1 规范映射表

别名是**名字层面的映射**：解析时直接落到既有 `Type`，不引入别名专属转换。后续 f64 编译器级实现为 `Type::F64` 增加了 IR 类型与三后端支持，但别名本身仍只是映射，不改变零转换语义。

| 别名 | 映射到现有类型 | 语义说明 |
| --- | --- | --- |
| `int` | `i32` | 32 位有符号整数 |
| `unsigned_int` | `i64` | 名字表示为无符号意图，但仅给足非负范围（64 位）；**无运行时无符号行为** |
| `float` | `f64` | 与 `double` **同义**（第一版）；语言唯一浮点类型 |
| `double` | `f64` | 同上 |
| `char` | `u8` | **定宽 8 位**无符号整数，非 Unicode 码点；按字节语义写死 |

- `float` 与 `double` 是第一版的同义别名（都落 `f64`），二者声明的变量互相赋值无转换。
- `char` 定宽为 `u8`（0..=255），不是任意精度字符类型；字面量/转换沿用 u8 既有规则。

### 10.2 别名机制的边界（写死）

- `unsigned_int` **只是名字层面的语义声明**：别名层不做无符号范围校验，负数赋值不因"unsigned"名字而报错。
  底层 `i64` 是有符号整数，`-5i64` 等负值经一元 `-` 正常取负；本轮顺带修复了一元负号结果类型被硬编码为
  `i32` 的既有缺陷，使 `let a: i64 = -5i64;` 与 `let a: unsigned_int = -5i64;` 一致成立。这是底层负号能力
  修正，不是别名引入的新语义。将来若引入真正的 `u32` 原生类型，再升级映射并重新评估无符号语义。
- 别名不引入隐式转换：`int` 变量与 `i32` 变量双向赋值是**同一类型**（零转换），不是"自动转换"。
- `f64` 已在解释器、native、WASM 三后端支持，`float`/`double` 是活别名：可声明变量、做函数参数/返回值、
  四则运算与比较，并统一按固定 6 位小数打印（`1.5` → `1.500000`）。别名映射正确性由正向运行测试锁定。

### 10.3 挂账（不做）

- `unsigned_float`、`triple` 维持挂账，第一版不引入。
- 真正的 `u32`/`f32` 原生类型（若将来实现）属独立类型系统扩展，届时再重新审视别名映射。

### 10.4 实现与验收

- lexer 追加 5 个关键字 token（码值 60~64，追加不 bump `.ixlib` 版本）：`int`/`unsigned_int`/`float`/`double`/`char`；
  parser `parse_type` 直接映射为 `Type::{I32,I64,F64,F64,U8}`，别名不新增转换规则（f64 后端能力属独立编译器特性）。
- 配套修复（支撑"负数赋值不报错"）：一元 `Neg` 结果类型不再硬编码 `i32`，改为跟随操作数类型——parser
  `infer_type`、IR `lower_expr`、解释器 `Value::I64` 取负、WASM 按结果类型选 `i32.sub`/`i64.sub`
  （LLVM `build_int_neg` 天然按值类型工作，无需改动）。属底层负号能力修正，非别名新语义。
- `crates/injex-cli/tests/std_types_alias_smoke.rs`：5 项——`int↔i32`、`unsigned_int↔i64`、`char↔u8`
  双向赋值无转换；`float`/`double` 映射 F64（浮点声明、赋值、算术与固定 6 位打印正向验证）；`unsigned_int`
  无运行时无符号校验（含负数 `-5i64` 赋值，输出 `-5`）。
- token 编码稳定性测试上界随新增 `Float(u64)=73` 推到 `from_code(74)=None`。

## 11. `const` 顶层静态常量

### 11.1 语义（写死）

- 语法：`const NAME: Type = expr;`，**仅顶层**（函数内 `const` 报解析错误，改用 `let`）。
- 声明**必须初始化**（复用 `let` 的 `expect(=)` 路径，缺 `=` 即报错）。
- 初值为**编译期常量**：复用全局 `const_operand`（整数 / u8 / i64 / 布尔 / 字符串 / 一元负号）；
  本轮补上 `-I64Lit` 支持，使 `const OFFSET: i64 = -5i64;` 可编译期求值。
- 不可赋值：对 `const` 名字赋值在 **IR lowering**（默认 `injex run` / `check` 的 typecheck 路径）
  与 **解释器**（`--no-typecheck` 路径）双重拒绝，错误消息 `常量 'N' 不可赋值`。
- 遮蔽语义：函数内同名 `let` 遮蔽全局常量后，该名字在作用域内恢复可变（IR 按槽位区分、解释器移除 const 标记，二者一致）。
- 实现落点：lexer `KwConst`（码值 65）；parser `VarDecl.is_const`；IR `Global.is_const` +
  `FnLowerer.const_globals`；解释器 `Interpreter.const_globals`。token 追加不 bump `.ixlib` 版本。

### 11.2 验收

`crates/injex-cli/tests/const_smoke.rs`：7 项——读取值、编译期 i64 负数、赋值拒绝（IR 路径）、
赋值拒绝（解释器 `--no-typecheck` 路径）、缺初值拒绝、函数内 const 拒绝、局部 let 遮蔽。

## 12. `std` 内置模块

- `std` 已在 `injex_ir::BUILTIN_MODULES` 登记（与 `symbiosis` 并列）。`import "std";` 语法接受、
  运行时忽略（无 `.ixlib`、不查磁盘），等价于直接使用语言内建能力；当前 `std` 不额外暴露宿主 API。
- 装载侧（`main.rs` 库扫描）与库构建侧保留名校验共用 `BUILTIN_MODULES`，因此造名为 `std` 的 `.ixlib`
  会在构建期被"内置保留名"校验拒绝。新增内置模块只需改这一处集合。
- 验收：`builtin_reserved_name_smoke.rs::std_is_builtin_import_ignored_and_reserved_for_build`
  与 `builtin_use_smoke.rs`（`symbiosis` 既有语义不回归）。

## 13. 库 = 宏包装内建的第一个样板：`maths.ixlib`

`tests/libsrc/maths.ix` 是“库 = 宏包装内建”的第一个样板：它**只导出纯宏**，
不含函数体、不含可执行代码。8 个 `macro_rules!` 定义 `sqrt` / `pow` / `abs` / `floor` /
`ceil` / `sin` / `cos` / `tan`，分别展开为 `math_sqrt($x)`、`math_pow($a, $b)`、
`math_abs($x)`、`math_floor($x)`、`math_ceil($x)`、`math_sin($x)`、`math_cos($x)`、
`math_tan($x)`。

- **不新增 `.ixlib` 格式字段**：沿用本文档第 1～4 节的原始 token 流导出架构，库产物仍只保存
  宏 pattern/template token 与定义位置；没有代码段、没有类型信息。
- **不违反“库无可执行代码”约束**：真正计算在编译器内建完成——解释器用 Rust `f64` 方法、
  native 用 libm、WASM 包经 runtime 的 `injex_math` import；库宏只是把调用写成可跨库复用的名字。
- **消费者侧调用点展开**：`import "maths";` 后写 `maths::sqrt!(9.0)` 等限定名宏调用，
  展开产物进入普通内建函数调用路径，类型检查与三后端 lowering 与直接写内建完全一致。
- **端到端验收**：`tests/maths_lib_use.ix` 覆盖 8 个宏，输出固定 6 位小数的 8 行；
  `crates/injex-cli/tests/maths_lib_smoke.rs` 用真实 CLI `injex build --lib` 打包库，
  再以 `injex run ... --lib-path <dir> --verbose` 验证库装载日志与 stdout，并对比
  native（`-m exe/macho/elf`）与 WASM（`-m pkg` + `injex-runtime`）输出逐字节一致。
- 本样板只改测试夹具与文档，不改编译器 / IR / 后端 / runtime，也不改其他库。

## 14. `.ix` 源码库 import：函数体分发的正式形态

`import "name";` 除装载 `.ixlib` 宏外，现可装载同名的 `.ix` 源码库。这是用户已批准的
**函数体分发正式形态**：库的 `fn` 函数体不再需要塞进 `.ixlib`，而是以普通 Injex 源码
文件存在，由 CLI 在装载层解析并注入消费者 AST。

### 14.1 装载与注入规则

- **查找顺序**：对 `scan_use_modules` 找到的每个 import 名，在 `--lib-path` 目录、
  当前源文件目录按顺序查找 `<name>.ix`。内置模块（`symbiosis` / `std`）继续跳过。
- **AST 注入**：源码库被解析为 `injex_parser::Program`，只取顶层 `Item::Fn`。每个顶层 fn
  以原名注入一份（供库内 `add_twice` 调用 `add` 这类未限定互相调用），再生成一份名为
  `name::<原函数名>` 的包装函数：形参、返回类型与原函数一致，函数体只是调用原函数并
  透传返回值（void 则只写调用语句）。消费者写 `sourcecalc::add(2, 3)`，IR 按普通函数
  调用解析，不引入任何新的语义节点。
- **不冲突消费者本地函数**：装载时用消费者本地符号名 + 已装载源码库占用的顶层 fn 名
  做去重；命中重名的库 fn 会被跳过（verbose 有日志），既不覆盖消费者本地函数，也避免
  解释器/IR 的“函数重复定义”错误。库中其它不重名的 fn 仍可正常导出。
  若被跳过的库 fn 是库内其它 fn 的调用目标，库内未限定调用会落到消费者同名函数上；
  这是第一版重名场景的已知限制，消费者应避免与所用源码库的内部 fn 重名。
- **`.ixlib` 行为不变**：源码库不进 `lib_names`、不进 `LibraryRegistry`、不进 `.ixlib`
  缓存，也不改 `.ixlib` 格式或版本号；限定函数调用不会触发“`.ixlib` 不含可执行代码”
  的符号检查。没有同名 `.ix` 时，`.ixlib` 装载路径与第 1～5 节完全一致。
- **同名优先级**：只有同名 `.ix` 含**顶层 `fn`** 时才作为源码库优先、`.ixlib` 完全跳过；
  verbose 日志会打印源码库名、`.ix` 路径及“同名 .ixlib 已跳过”。纯 `macro_rules!` 的
  `.ix` 没有可注入的函数体，只是 `.ixlib` 的构建源，**不参与源码库优先**，回退到正常
  `.ixlib` 装载路径注册宏（verbose 有“只含宏、无顶层 fn，按 .ixlib 装载”日志）。因此
  纯宏库与 `.ix` 源码库可共存于同一 `--lib-path` 目录，无需拆分。

### 14.2 第一版限制（写死）

- **只导出顶层 `fn`**：`struct` / `class` / `impl` / 顶层 `const` / 自定义标量类型暂不导出，
  源码库里这些定义会被忽略；库函数若依赖这些类型，消费者侧需自行提供同名定义。
- **源码库不进 `.ixlib` 缓存**：每次 `import` 都从磁盘读取并解析 `.ix`，不写全局缓存。
- **二进制分发将来再议**：`.ixlib` 继续只负责宏 token 流（第 1～4 节），若将来确需
  二进制形式的可执行代码分发，作为独立格式变更另行设计，不在本版引入。

### 14.3 端到端验收

`tests/libsrc/sourcecalc.ix` 提供 `add` / `mul` / `add_twice`（库内未限定调用示例）三个
顶层 fn；`crates/injex-cli/tests/ix_source_lib_smoke.rs` 用真实 CLI 以
`--lib-path <repo>/tests/libsrc` 跑 `run` 与 `build`（`-m exe/macho/elf`、`-m pkg`），
断言三后端输出一致为 `5` / `20` / `12`，并在解释器路径验证 verbose 日志含源码库名与
`.ix` 路径。实现只改 CLI 装载层、测试与本文档，不改 parser / IR / interp / codegen /
runtime 语义。

## 15. 标准库批处理方案（本批决策与挂账）

本轮按 A 类标准库的第一批推进，只落宏库，不扩编译器/IR/三后端/runtime，不改 `.ixlib` 格式。

### 15.1 分发形态

- **`.ix` 源码库 import 是函数体分发的正式形态**：有可执行函数体的库写成 `.ix` 源码，
  CLI 在 `import` 时解析为 AST 并注入消费者程序（见第 14 节）。仅当同名 `.ix` 含顶层 `fn`
  时才优先于 `.ixlib`；纯宏库（如本批 5 个）打包为 `.ixlib`，其 `.ix` 构建源不会抢占装载，
  可与 `.ix` 源码库共用同一 `--lib-path` 目录。
- **二进制分发将来再议**：`.ixlib` 继续只承载宏 token 流；可执行代码的二进制分发作为
  独立格式变更另行设计，不在本批引入，也不为它们扩 `.ixlib` 格式或版本号。
- **本批为宏库的 5 个库**：`sort`（`bubble_i32!`）、`simpletable`（`new!/add_row!/cell!/print_row!`）、
  `plans`（`new!/add!/run!`）、`stream`（`map_i32!/filter_i32!/reduce_i32!`）、
  `protocol`（`pack_i32!/pack_pair_i32!/unpack_i32!`）。库源均只含 `macro_rules!`，
  消费者侧调用点展开；示例 `examples/11_first_batch_libs.ix` 与
  `crates/injex-cli/tests/first_batch_libs_smoke.rs` 覆盖三后端一致。
- `stream` 当前没有函数值/闭包可用，故采用固定模板宏：调用方先声明输出 Vec/累加器，
  `$x` 用 `ident` 绑定元素，`$body`/`$cond` 用 `expr` 原样嵌入，不引入高阶函数语义。

### 15.2 filetypes（字符串 API 阻塞已解除，csv 阶段已落地）

- 完整语义定义为：对 **json / yaml / csv / html / properties / ini** 六类格式提供
  **读取、解析、写入**能力；解析器计划由 `.ix` 源码库承载（函数体分发的正式形态）。
- 字符串 API 已作为独立语言特性轮拍板并实施完成：六项语义（纯字节、越界可 catch、非法
  UTF-8 不校验、f64 固定 6 位、拒首尾空白、内建自由函数 + 本文提案名）全部确定。
  **18 个 callee（15 个标量 + 3 个 Vec 返回）已在解释器 / native / wasm+runtime 三端落地
  并通过逐字节对拍**（`crates/injex-cli/tests/string_api_smoke.rs`，夹具
  `tests/string_api_scalar.ix` 与 `tests/string_api.ix`）。
- Vec 返回 ABI 按 `docs/VEC_WASM_ABI_DESIGN.md` 拍板的**方案 A**（固定结果区 + 描述符指针）
  实现；`filetypes` 的语言层阻塞已解除。按 csv → ini/properties → json → yaml/html 的
  顺序分阶段落地，每阶段独立提交并三端验收（任务 #165）。
- **阶段 1 csv 已落地**：`tests/libsrc/csv.ix` 以递归下降实现 `parse/nrows/field_at/write`，
  公开 API 采用扁平行主序 `Vec<string>`，`write(fields, cols)` 按列数还原。
- **阶段 2 ini/properties 已落地**：`tests/libsrc/ini.ix`、`tests/libsrc/properties.ix`
  覆盖重复 key（后者覆盖前者）、空值、值内含 `=`/`:`、注释与 252/74 边界；三端
  smoke 见 `crates/injex-cli/tests/ini_properties_source_lib_smoke.rs`。该阶段同时修复
  wasm 字符串内建结果槽别名（结果复制到轮转池）。
- **阶段 3 json 已落地**：`tests/libsrc/json.ix` 以显式栈迭代解析实现 `parse/lookup/write`，
  二维 token 行 `Vec<Vec<string>>` 复用嵌套 Vec 方案 A 推断；覆盖对象/数组/字符串转义/
  数字/布尔/null/空容器与重复 key 查找，三端逐字节对拍见
  `crates/injex-cli/tests/json_source_lib_smoke.rs`。该阶段修复 wasm `Vec<string>` 的
  `set`/数组字面量未复制源串导致的轮转槽覆盖（见 `KNOWN_ISSUES.md` ISSUE-11）。
- **阶段 4 yaml 已落地**：`tests/libsrc/yaml.ix` 以缩进栈直出扁平 token 行实现
  `parse/lookup/write`，token 结构与 json 同构（`[path, key, value, kind]`，kind 为
  `s/o{/o}/a[/a]`）。覆盖块映射、块序列、序列内联对象、标量（数字/布尔/null/~/引号串）、
  行内空容器 `{}`/`[]`、整行注释与空行；`write` 以 JSON（YAML 1.2 子集）重建。三端逐字节
  对拍见 `crates/injex-cli/tests/yaml_source_lib_smoke.rs`。锚点/引用/合并键本期不支持，
  命中即抛可 catch 的 `InvalidArgument`（见 `KNOWN_ISSUES.md` ISSUE-13）。
- **阶段 5 toml 表头拍板（开工前）**：`[table]` / `[[array of tables]]` 头按用户拍板作为
  **path 前缀事件行**进入扁平主序，不引入嵌套容器行：`[table]` 产出 kind=`ttable`、
  `[[array of tables]]` 产出 kind=`tarray-table`（path 带 `[i]` 下标），二者只设置后续
  键值行的 path 前缀，与 yaml 的栈式方案同构。标量键值行 kind=`s`，value 为 JSON 字面量
  （类型化值解析是本期新增面：整数/浮点/布尔/日期时间/字符串/数组/内联表）。html/xml
  留 filetypes 最后，属性编码方式届时单独拍。
- **阶段 5 toml 已落地**：`tests/libsrc/toml.ix` 以表头事件行直出扁平 token 行实现
  `parse/lookup/write`，`ttable` / `tarray-table` 事件行设置 path 前缀，键值行 kind=`s`
  （value 为 JSON 字面量）。覆盖裸键值、点号键、表头、数组表（同名下标自增）、注释、
  类型化值（整数含 `_` 分隔、浮点、布尔、日期时间当字符串、基本串/字面串、数组、内联表）。
  三端逐字节对拍见 `crates/injex-cli/tests/toml_source_lib_smoke.rs`（功能与类型化值两例）。
  功能用例的 `[[a]]` 同名表出现两次，覆盖数组表下标自增病灶。多行字符串 `"""`/`'''`
  与数组异质类型等 TOML 特性**有意收窄**、本期不覆盖，避免语法膨胀。
- **阶段 6 html/xml 开工前拍板（属性编码 + 语义面，沿用"先拍后写"）**：filetypes 仅剩
  html/xml，一并收官；以下为开工前置拍板，先落文档再写实现。
  - **属性编码**：采用用户建议的 **kind 编码 `s@attr`**，不采用 path 后缀。属性行
    `[path, key, value, kind]`：`path` = 所属元素 path，`key` = JSON 引号包裹的属性名，
    `value` = JSON 字面量属性值，`kind=s@attr`。理由：path 保持纯元素定位器，文本
    （`lookup`）与属性（`attr`）职责分离，与 json/yaml/toml 用 kind 承载行类型判别一致；
    path 后缀会把 `@...` 引入路径语法并与元素前缀匹配冲突。
  - **元素行 kind**：`e{` 开元素、`e}` 闭元素、`e/` 自闭合元素（单事件行，保 write 回环，
    不用 `e{`+`e}` 空对）。key 为 JSON 引号包裹的标签名；同名兄弟元素 path 以 `[i]` 下标区分。
  - **文本**：`kind=s`，path = 当前元素 path，key 为空，value = JSON 字面量。
  - **实体转义**：parse 解码 5 个命名实体 `&amp; &lt; &gt; &quot; &apos;`，write 反向编码；
    数值/十六进制实体**有意收窄**、本期不覆盖。
  - **CDATA / 注释 / 声明**：`kind=s@cdata`（内容原样、不解码实体，write 包 `<![CDATA[…]]>`）、
    `kind=s@comment`、`kind=s@decl`，保留以保 write 回环。
  - **有意收窄**：DOCTYPE 内部子集、命名空间展开、HTML 裸 void 标签（`<br>` 无 `/`）、
    无引号属性值——本期不覆盖，避免语法膨胀。
  - **还债轮输入清单（html/xml 收官后启动，本轮不动）**：ISSUE-14 帧隔离、252 字节槽、
    `Vec<Vec<T>>` 缺口、`js_fail` 降级路径、wasm 内存地图边界复核。
- **阶段 6 html/xml 已落地，filetypes 收官**：`tests/libsrc/html.ix` 以字符扫描直出扁平
  token 行实现 `parse/lookup/attr/write`；属性以 `s@attr` 编进主序、元素 `e{/e}/e/`、
  文本 `s`、CDATA/注释/声明各自 kind，同名兄弟以 `[i]` 下标区分。覆盖嵌套、属性（引号/
  无引号）、自闭合、5 个命名实体解码、DOCTYPE 跳过与 write 回环。三端逐字节对拍见
  `crates/injex-cli/tests/html_source_lib_smoke.rs`（HTML 功能 + XML 子集两例）。
  至此 filetypes 六类格式（csv/ini/properties/json/yaml/toml + html/xml）全部落地。
- **csv 已知形态限制（保留）**：扁平行主序 `Vec<string>` 最初用于规避 `Vec<Vec<T>>`
  方法调用推断缺口（见 §15.2.4）；该缺口已按方案 A 修复。按用户拍板，csv 已发布签名
  保持扁平，避免破坏消费者；json 等后续格式可直接采用自然二维形态。
- 验收口径：`crates/injex-cli/tests/csv_source_lib_smoke.rs` 中，CSV 读写回环三端逐字节
  对拍；252/253 字节与 74/75 段边界三端对拍并断言超限抛 `InvalidArgument`；
  超长字面量的 wasm 差异见 §15.2.3。

#### 15.2.1 字符串 API 需求清单（已拍板，全部实施）

下表列出用 `.ix` 源码库实现上述六类格式的读写解析所必需的编译器级字符串能力。
这些 API 属于语言特性立项，已从标准库批处理中独立出来；拍板结果、最终命名与实施状态见
§15.2.2 与 `docs/STRING_API_DESIGN.md`。

| 能力 | 用途 | 格式依赖 |
| --- | --- | --- |
| 字节长度 / 字符数 | 头长度、截断、边界检查 | json / yaml / csv / ini |
| 按下标取字节 / 取字符 | 逐字符扫描、状态机解析 | 全部六种 |
| 子串 / 切片（按字节或字符区间） | 取键值、取引号内文本、取标签内容 | 全部六种 |
| 查找子串（含起始下标） | 定位 `:` `=` `,` 与闭合引号 | json / yaml / csv / properties / ini |
| 按分隔符切分 | 行/字段/键值对拆分 | csv / properties / ini / yaml |
| 去首尾空白 | 键值规范化、行清理 | yaml / properties / ini / html |
| 字符串 ↔ 数值（i32 / i64 / f64）解析 | 数字字面量读出与写回 | json / yaml / csv / ini |
| 数值 → 字符串格式化 | 序列化输出 | 全部六种 |
| 转义 / 反转义（`\` `"` `\n` `\t` 等） | 引号与特殊字符处理 | json / yaml / csv / html |
| `string` ↔ `Vec<u8>`（UTF-8 编解码） | 字节级协议、非 ASCII 文本、BOM | json / yaml / html |

上表是需求清单；拍板结论、最终 API 名与三端实施状态见 §15.2.2。`filetypes` 与文本/字节级
protocol（见 15.3）已无语言层阻塞，按独立立项排期。

#### 15.2.2 字符串 API 最终命名与实施状态

| # | API（源码名） | 返回 | 状态 |
| --- | --- | --- | --- |
| 1 | `strlen(s)` | `i32` | 已实施，三端对拍通过 |
| 2 | `str_at(s, i)` | `u8` | 已实施，越界抛 `InvalidArgument` |
| 3 | `str_slice(s, a, b)` | `string` | 已实施，按字节 `[a,b)` |
| 4 | `str_find(s, sub)` | `i32` | 已实施，未命中 `-1` |
| 5 | `str_split(s, sep)` | `Vec<string>` | 已实施；空分隔符 / 单段超 252 字节抛 `InvalidArgument` |
| 6 | `str_trim(s)` | `string` | 已实施，仅 ASCII 空白 |
| 7 | `parse_i32(s)` / `parse_i64(s)` / `parse_f64(s)` | `i32` / `i64` / `f64` | 已实施，拒首尾空白，失败抛异常 |
| 8 | `to_string(x)`（i32/i64/u8/f64/bool 五重载） | `string` | 已实施，f64 固定 6 位与 `print` 对齐 |
| 9 | `str_escape(s)` / `str_unescape(s)` | `string` | 已实施，仅现有 5 种转义 |
| 10 | `str_bytes(s)` / `str_from_bytes(b)` | `Vec<u8>` / `string` | 已实施；空 Vec 返回空串，超 252 字节抛 `InvalidArgument` |

10 类共 18 个具体 callee（上表 15 个标量名，加 `str_split` / `str_bytes` /
`str_from_bytes`）已在 `docs/STRING_API_DESIGN.md` 与 `docs/VEC_WASM_ABI_DESIGN.md`
拍板口径下三端一致；标量夹具 `tests/string_api_scalar.ix` 与完整夹具 `tests/string_api.ix`
均纳入 `string_api_smoke.rs` 三后端对拍。

#### 15.2.2.1 caller()：编译期静态直接调用者（已实施）

- **语法**：`caller()` 无参数，返回 `string`。它是内置 callee，沿用字符串内建的注册口径
  （`injex_ir::str_signature`），不是关键字；用户自定义同名函数不能覆盖内建。
- **实现**：调用点静态注入直接调用者名。除入口 `main` 外，每个用户函数在 IR 层多一个
  末尾隐藏 `string` 形参；A→B 调用在实参求值后追加常量 `"A"`，B 内 `caller()` 直接读该
  形参。源码库的 `lib::fn` 包装函数标记为转发，把收到的调用者名继续传给原函数，因此库内
  `caller()` 看到真正的用户调用者。interp 用等价的调用者槽实现，三端语义一致。
- **按需注入**：只有被调函数直接出现 `caller()`，或它是源码库转发包装函数时，调用点才
  注入真实调用者名；其余调用统一注入同一个空串常量。这样函数名不会被无谓地塞进 wasm
  静态字符串池，64 槽上限不被 class/库函数数量挤爆。
- **边界规则**：
  1. 顶层入口 `main`（无调用者）调用 `caller()` 返回空字符串 `""`；显式调用 `main` 也按
     入口语义返回 `""`。
  2. 源码库函数（如 `yaml.ix`）被用户函数调用时，库函数内 `caller()` 返回该用户函数名；
     库内部函数互调仍返回直接调用它的库函数名。
  3. 内置 callee 没有 caller 语义：`caller()` 不会在字符串/数学内建内部求值，也不产生
     错误路径；任何调用点都有确定返回值（最坏 `""`）。
- **同一函数多次出现**：`caller()` 的值由调用方决定，与它在被调函数体内的位置无关；
  A→B→A 递归链中 B 的 `caller()` 返回 `"A"`。
- **三端对拍**：`crates/injex-cli/tests/caller_smoke.rs` 覆盖顶层 `""`、A→B 直接链、
  源码库包装转发、A→B→A 递归，以及 `caller()` 结果参与拼接 / `==` / `strlen`；
  interp / native / wasm 逐字节一致。string 比较在三端补齐：native 用 `strcmp`，wasm 按
  现有 252B 槽逐字节比较，不新增内存区。

#### 15.2.3 Vec 返回 ABI 拍板记录与 filetypes 约束

4d4f914 的 `docs/VEC_WASM_ABI_DESIGN.md` 原标“待拍板”，现已全部拍板：

| # | 决策项 | 最终结论 |
| --- | --- | --- |
| 1 | wasm Vec 返回 ABI | **方案 A：固定结果区 + 返回描述符指针**；宿主写 `{data_ptr,len,cap}`，import 只返回 `i32` 错误标志。 |
| 2 | 结果区超限 | 抛可 catch 的 `InvalidArgument`，不静默截断。 |
| 3 | `str_split` 单段超过 252 字节 | 抛可 catch 的 `InvalidArgument`，不静默截断。 |
| 4 | `str_from_bytes` 空 Vec | 返回空串；超长（>252 字节）抛 `InvalidArgument`。 |
| 5 | `Vec<u8>` 元素布局 | wasm/native 均按 4 字节槽承载 `u8`，低 8 位为字节值，不是 1 字节紧凑数组。 |
| 6 | `Vec<T>.get(i)` 越界 | 抛可 catch 的 `InvalidArgument`，含负数下标；解释器/native/wasm 三端一致。 |

**已知限制**：string 槽内容上限为 252 字节（槽 256B），`str_split` 段数上限为 74 段
（`STR_VEC_STRING` 区 74 个 256B 槽）。该限制来自还债轮第①项；B-bump / B-free-list
动态分配永久不支持，将来若需无上限 string 另立独立轮。`filetypes` 的 `.ix` 源码库解析器必须：

- 采用递归下降，依赖 `str_split` / `str_find` / `str_slice` / `parse_*`；
- 保持完整语义，不降级为 MIME 查表式缩水版；
- 测试覆盖恰好压线的 252/253 字节分段与 74/75 段固定结果区边界，超限走抛错而非绕过。

##### 已知语义差异：wasm 超长字符串字面量

> 还债轮第①项后，wasm 不再静默截断超长字面量；差异从“静默截断”改为“wasm 抛错”。

- **现象**：`string` 字面量超过 252 字节时，解释器与 native 后端仍按长字面量继续运行；
  wasm 后端在含该字面量的函数入口抛 `InvalidArgument`（不可由同函数 `catch` 捕获）。
- **复现**：`string_api_smoke.rs::long_literal_wasm_diff` 用 295/297B 字面量断言
  解释器/native 输出长度、wasm 运行时非零退出且 stderr 含 `InvalidArgument`。
- **运行时构造的字符串**：`str_from_bytes` / `str_split` / 拼接 / 内建结果超过 252B
  时三端统一抛可 catch 的 `InvalidArgument`，不做字面量式差异放行。

#### 15.2.4 Vec\<Vec\<T\>\> 方法推断缺口（json 开工前置拍板）

csv 阶段的扁平行主序是为规避本缺口采用的权宜形态。json 阶段开工前需先拍板本缺口的
修复方案，设计方案见 `docs/NESTED_VEC_DISPATCH_DESIGN.md`。要点：

- **根因**：`crates/injex-parser/src/lib.rs` 的 `infer_type` 不推断 Vec 内置方法返回值；
  `rows.get(0).len()` 归一化到外层 `.len()` 时，接收者 `Call("__vec_get")` 无法取得类型。
- **后端已就绪**：IR 的 `lower_vec_call` 已从 `Vec<Vec<Str>>` 正确算出 `elem_ty=Vec<Str>`，
  wasm/native/解释器均已支持嵌套 Vec，缺口可收敛到 parser 单 crate。
- **状态**：用户已拍板方案 A 并已独立实施。`infer_type` 现可推断 `__vec_get` 的元素类型
  与 `__vec_len` 的 `i32`；`rows.get(0).len()` / `rows.get(0).get(1)` 的 parser 单测与
  三后端 smoke 均通过。csv 已发布扁平签名保持不变，json 阶段可开工。

### 15.3 protocol 分阶段

- 第一阶段（本批）：纯数值序列化。`pack_i32!` / `pack_pair_i32!` 产出带 tag/length 头的
  `Vec<i32>`，`unpack_i32!` 按索引读 payload；只做内存内数值编组，无网络 I/O。
- 第二阶段：网络协议客户端（连接/请求/响应）随 C 类宿主 API 补齐后再做。
- 文本/字节级协议（如 JSON 在线解析、字节序与转义规则）依赖字符串 API，与 filetypes
  同批挂账，不与本批合并。

### 15.4 其它挂账（不排本队列）

- **requests**：当前仅支持 http GET；无 TLS、无自定义 headers、无 POST 等方法。挂账待宿主
  API 扩展，不在本批实现。
- **C2 / C3**：不排本队列，各出独立立项文档后再评审。
- **windowsapi / dll**：与 FFI 立项合并，不单独排期。
- **语言缺函数值/闭包**：新挂账，作为独立语言特性立项，不与当前轮次合并；本批 stream
  采用固定模板宏是权宜形态，不代表闭包已支持。
