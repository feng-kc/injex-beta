# Injex 模块系统设计文档（四点已拍板）

> 状态：**设计已拍板，按三段顺序实施**——夹具迁移 commit → parser import 落地 + use 禁用 commit
> → 文档 commit。拍板四点：① `import "std"`（字符串形态）② 默认限定（`std::foo()` 不变）
> ③ `Import=59` + 上界推到 `from_code(60)=None`、`Use=13` 保留为僵尸槽位、use 当轮即报错零过渡
> ④ `.ixlib` 版本冻结 `0.1`、追加新码值不 bump（仅已有码值语义变化才 bump）。
> 输入：`docs/LIB_DESIGN.md` 第 9 节「.ixlib 完善前置核对报告」（格式盘点、迁移面、交互点、缓存结论）。
> 关联落地：模块系统前置加固三 commit（`53820f7` / `53ceb05` / `7339f4b`）已把内置模块保留名与
> 共享常量收敛到 `injex-ir` 的 `BUILTIN_MODULES` / `BUILTIN_API_NAMESPACES`，本文档以此为零改动的基线。

## 0. 基线事实（来自第 9 节核对，逐条已验证）

| 事实 | 证据 |
| --- | --- |
| `.ixlib` 格式版本 `IXLIB_FORMAT_VERSION = "0.1"`，容器 ZIP：manifest + macros.bin + sources.toml | `ixlib.rs:26` |
| 符号表在 `[exports]`：`modules = []`（恒空）/ `macros` / `symbols`（全限定 `库名::符号`）/ `permissions`；`LibraryPackage.exports` 为 `Vec<String>` | `ixlib.rs:118-159` |
| `.ixlib` 无任何 symbiosis / 内置模块痕迹 | 第 9 节 grep 全空 |
| `TokenKind::Use` 编码 = 13，`from_code(13)` 对称；稳定性测试钉住 `Eof=1` / `Dot=58` / `from_code(0)=None` / `from_code(59)=None` | `lexer/lib.rs:239,307`；`ixlib.rs:582-604` |
| `parse_use()` 读一个 `Ident` + 分号，产出 `UseDecl{module,pos}` | `parser/lib.rs:743-748` |
| `scan_use_modules` 扫 `TokenKind::Use`（depth==0），返回 `Vec<String>` | `parser/lib.rs:1592-1605` |
| 装载循环单一分支点：`for name in scan_use_modules(...)`，内置模块在最前 `continue` | `cli/main.rs:460-480` |
| 库注册表按**全限定名**建符号表，冲突检测/local-wins 均以全限定 key 为准 | `library.rs:306-370` |
| 缓存层（`cache.rs`）无内置名引用；`maybe_rebuild_stale_cache` 不被内置名触达 | 第 9 节 9.4 |
| 内置命名空间：`BUILTIN_MODULES={symbiosis}`、`BUILTIN_API_NAMESPACES={host,inject,net,mem}`；`mem::` 是既有内置命名空间（`tests/_sym_granted.ix`、`examples/09` 实跑通过），非新增豁免面 | `ir/lib.rs:1634,1649` |

### 0.1 双层名字机制：源码名 ≠ IR 名（import 符号解析须考虑）

内置 API 存在**源码名 → IR 内部名**的改写层，import 的符号解析必须区分这两个名字空间：

| 层 | 名字 | 例子 | 消费方 |
| --- | --- | --- | --- |
| 源码/token 层 | 用户书写的路径名 | `mem::read`、`host::list`、`inject::library`、`net::request` | `scan_use_modules`、`check_library_symbols`、`scan` 类工具，扫到的是这层 |
| IR/签名层 | parser 归一化后的内部名 | `__handle_read`、`__handle_write`、`__handle_stat`、`host::list`、`host::attach`、`host::spawn` | `symbiosis_signature`（`ir/lib.rs:1655+`）、后端代码生成、runtime |

- `mem::read(h, off, len)` 在 parser 的 Handle 内置方法归一化阶段改写为 `__handle_read(h, off, len)`（`parser/lib.rs:1993-2001`），故 IR 签名表无 `mem::` 条目，但源码 token 仍是 `mem::`。
- `host::list` / `host::attach` / `host::spawn` / `inject::library` / `net::request` 保持源码名直达 IR 签名表。
- **对 import 的约束**：
  1. `check_library_symbols`（源码 token 层）的豁免名单必须用**源码名**前缀（`BUILTIN_API_NAMESPACES` 已满足）；不能用 `__handle_*` 去匹配用户写的 `mem::`。
  2. import 若做符号解析/可见性判定，须明确操作的是源码名还是 IR 名；跨库导出表（`.ixlib` 的 `symbols`）存的是**源码全限定名** `库名::符号`，与 IR 名无关，不应被双层机制污染。
  3. 内置模块不进 `.ixlib`、不进导出表，其符号解析始终走 `symbiosis_signature` 内部名通道；import 落地后这条通道保持不变，两种名字机制并存且互不串扰。
  4. 诊断文案面向用户，一律显示**源码名**（`mem::read`），不暴露 `__handle_read`。

## 1. 拍板点一：import 语法形态

两种候选：

| 维度 | A. `import "std";`（字符串字面量） | B. `import std;`（裸标识符） |
| --- | --- | --- |
| 词法改动 | 复用 `TokenKind::Str(6)`，**零新增 token 码值**；稳定性测试不动 | 新增 `TokenKind::Import`（建议码值 59，上界推移到 60） |
| parser 改动 | `parse_import` 用 `expect_str()` 取模块名 | `parse_import` 仿 `parse_use` 用 `expect_ident()` |
| 与 `scan_use_modules` 的兼容 | 扫描器需识别 `Import` 关键字后读 `Str` token | 与现有 `Use 13 + Ident` 形状完全一致，扫描器可共用同一分支 |
| 与现有库名体系的契合 | 库名当前限定为 ASCII 标识符（`build_library_bytes`：`is_ascii_alphanumeric() \|\| '_'`），字符串会放宽到任意文本，需补校验 | 与库名规则完全一致，无歧义 |
| 与 `use` 迁移的关系 | 形状与 `use X;` 不同，两条解析分支并存到 use 删除 | 形状与 `use X;` 仅关键字不同，迁移成本最低 |
| 未来扩展 | 天然支持带路径/带版本的模块串（如 `import "std/io"`) | 只能单段标识符，路径扩展需再设计 |
| 风险 | 字符串需处理转义/空串/路径穿越校验；`macros.bin` token 编码里 `Str(6)` 已有，无格式风险 | 新 token 码值 59 需同步 `from_code` 与稳定性测试上界 |

**推荐：A（`import "std";`）**。理由：本阶段目标是把模块名从"必须与文件命名耦合"中解耦，字符串形态为将来的标准库路径、版本化模块留出口；且零新增 token 码值，`macros.bin` 历史包完全不受影响，比 B 的格式面更小。代价是 `scan_use_modules` 要加一个读 `Str` 的分支，属局部改动。

若优先"迁移成本最低、与现有库名零偏差"，选 B；请拍板。

## 2. 拍板点二：命名空间规则

现状：库导出符号为全限定名 `库名::符号`，local-wins 以全限定 key 遮蔽，跨库同名由 `LibraryRegistry::add` 报 `SymbolConflict`（双定位错误）。消费者写 `mylib::foo()` 才能调用库符号；裸 `foo()` 只解析本地。

| 维度 | A. 默认限定（保持现状） | B. 裸符号 + 冲突报错 |
| --- | --- | --- |
| 语义 | `import std;` 后仍须写 `std::foo()`；裸 `foo()` 永远是本地符号 | `import std;` 后可直接写 `foo()`；两库都导出 `foo` 时报冲突 |
| 与现有符号表 | 零改动：`symbols` 已是全限定 key | 需新增"裸名 → 拥有者"反查表，并记录 import 来源以判定可见性 |
| 与 local-wins | 现状直接沿用 | 需重新定义优先级：本地 > 显式 import > 冲突报错；遮蔽是否告警要重新定 |
| 与冲突检测 | 现状按全限定名检测，天然不冲突 | 冲突从"加载期"推迟到"引用期"，错误时机与文案全变 |
| 与内置 API | `host::list()` 等保持路径调用，边界清晰 | 裸名会与内置 API、宏、struct 名大量相撞，需额外的保留名集合（已有 `BUILTIN_API_NAMESPACES` 是基础） |
| 与宏展开 | 宏调用 `库名::宏!()` 限定名不变 | 裸宏名需与本地宏、其它库宏冲突检测，展开器入口要改 |
| 风险 | 几乎无 | 符号解析面、优先级、冲突时机三处连锁改动，回归面大 |

**推荐：A（默认限定）**。理由：库符号、宏、local-wins、冲突检测、双定位全部建立在全限定名之上（第 9 节 9.3），改成裸符号会同时动到装载、校验、宏展开、诊断四条链，与"模块系统第一版"定位不符。B 的价值在书写简洁，可作为后续可选 sugar（如 `import std::*;` 显式引入裸名）单独设计。

若明确要"import 即引入裸符号"的开发体验，选 B；请拍板。

## 3. 拍板点三：use → import 迁移路径

本节含两个子决策：(3a) `TokenKind::Use` 槽位处置；(3b) `use symbiosis;` 废弃时机。

### 3a. `TokenKind::Use`（码值 13）槽位处置

| 方案 | 做法 | 评价 |
| --- | --- | --- |
| A. 保留码值 13 给 `Use`，新增 `Import=59` | `use` 仍能词法/解析，但在装载或语义层报"已废弃"；`from_code(13)` 保持对称 | **推荐**：不破坏任何历史 `.ixlib` 的 `macros.bin` token 编码（里面若含 `use` token 仍可解码），稳定性测试只需扩上界到 60，`Use=13` 断言原样保留 |
| B. 把码值 13 重定义为 `Import`，删除 `Use` | 语义变了但编码不变 | 省一个码值，但 `from_code(13)` 语义漂移；历史宏 token 流里的 13 会被解成 import，需评估是否有存量包含 `use` token（当前无，但属于隐性兼容债） |
| C. 新增 `Import=59`，`Use=13` 彻底删除（含 `from_code(13)=None`） | 最干净 | 破坏稳定性测试与历史编码兼容，不可取 |

**拍板结论 A（已确认）**：`Import` 分配码值 **59**（当前上界），`from_code(59)` 由 `None` 改为 `TokenKind::Import`，稳定性测试上界推移到 `from_code(60)=None`；`TokenKind::Use=13` 及其编解码断言原样保留。

> **僵尸槽位**：`TokenKind::Use`（码值 13）在 use 语法禁用后不再参与任何源码解析，仅为历史
> `.ixlib` 的 `macros.bin` token 流兼容而保留编解码对称（`from_code(13)=Use`）。文档明确标注其为
> **僵尸槽位**，将来做 token 编码统一清理时再一并移除；本阶段不得复用其码值，也不得改其语义。

### 3b. `use symbiosis;` 废弃时机

**拍板结论（已确认）**：**import 落地当轮即报错，一步到位，不留警告过渡期**。据此设计：

- import 落地版本的 parser 对 `use` 关键字直接产出确定性诊断：
  `injex: 错误: use 已废弃，请改用 import "symbiosis";`（字符串形态按拍板点一）。
- 该报错在**语法/语义阶段**给出，不进入装载循环；既有 `is_builtin_module` 豁免（`main.rs:465`）与 `builtin_use_smoke.rs` / `main.rs:962` 回归锁届时随 use 一并退役或改写为 import 版。
- 过渡期为零：不留"use 仍可用但告警"的版本。
- **执行顺序（拍板时调整）**：为避免中间态 CI 全红，先独立 commit **机械迁移**全部存量 `.ix` 夹具 / examples / 内联测试源码（清单见第 9 节 9.2：`tests/hello.ix`、`tests/libsrc/mylib.ix`、各 `*_smoke.rs` 内联源码、`examples/08/09/10`）到 import；此 commit 后全量 CI 仍绿（use 尚未禁用、import 尚未落地——需二者并存兼容一个中间提交）。随后 commit 才改 parser 禁用 use + 落地 import，全量验证。
- 保留名与共享常量（`BUILTIN_MODULES` / `BUILTIN_API_NAMESPACES`）**不随 use 退役**：import 语句仍需它们做内置模块识别与 API 前缀豁免，这是前置加固的长期价值。

> **执行顺序修正说明**：原方案"迁移与禁用同轮"会让夹具改完后、parser 未落地前的窗口期 CI 转红。
> 拍板后调整为三段：`夹具迁移 commit（use 与 import 双语法并存）→ parser 落地 import + 禁用 use commit
> → 文档 commit`。第一段实现 lexer `Import=59` + `parse_import`，但**同时保留 use 可用**，确保迁移后 CI 全绿。

## 4. 拍板点四：.ixlib 版本策略

第 9 节核对结论（用户已认可、此处固化）：**import 落地不需要 bump `IXLIB_FORMAT_VERSION`，保持 `0.1`**。

依据：
- `.ixlib` 格式层只描述物理容器与符号/宏表，不携带 `use`/`import` 语法信息；语法变化在 lexer/parser/CLI 装载侧，格式字节不变。
- 拍板点一选 A：模块名复用 `TokenKind::Str(6)`（已有码值，语义不变）；仅**追加**关键字 token `Import=59`，
  既有码值 1~58 的语义全部不变，`macros.bin` 历史 token 流编码完全兼容，故不触发 bump。
- `[exports].modules = []` 当前恒空；import 落地若只是"换关键字 + 引入裸名/限定名规则"，不往 `.ixlib` 写新字段，则 manifest 结构不变。
- 因此旧读者读新包、新读者读旧包均兼容，无版本分裂。

**拍板结论（已确认）**：import 轮次**不 bump、版本冻结在 `0.1`**。

**何时才需要 bump（写进门禁）**：仅当出现以下之一——
1. `[exports].modules` 从 `[]` 变为承载真实模块元数据；
2. **已有码值的语义发生变化**（如把码值 13 从 `Use` 重定义为 `Import`、或改变某个既有 token 的编码含义）；
   **追加新码值（如 `Import=59`）不 bump**——历史包不含该码值，`from_code`/`macros.bin` 向后兼容；
3. `LibraryPackage` 增加/删除字段导致 manifest 结构变化。
届时才 bump 到 `0.2` 并在 `read_library` 加版本兼容分支。

> 口径说明（拍板时写死）：第 2 条以"语义变化"而非"码值增删"为准，避免与拍板点三的
> `Import=59` 追加产生矛盾——追加码值属纯扩展，旧读者遇到未知码值本就按 `from_code` 返回 `None`
> 处理，不构成格式分裂。僵尸槽位 `Use=13` 的语义在本阶段**保持不变**，故不触发 bump。

## 5. 实施结果（三段 commit，已完成）

1. `4e692ab`（第一段）：lexer 加 `Import=59` + `from_code(59)` + 关键字映射 + 稳定性测试上界推到
   `from_code(60)=None`；parser 加 `ImportDecl` / `parse_import`（读 Str）/ `Item::Import`，
   `scan_use_modules` 兼容 use 与 import；按第 9 节 9.2 清单把全部 `.ix` 夹具 / examples / 内联测试源码
   机械迁移到 `import "<名>"`；此段 **use 仍可用**，双语法并存，全量 CI 绿。
2. `1011d1d`（第二段）：parser 对 `use` 直接报确定性废弃错误（指向 import 字符串形态，零过渡）；
   删除 `parse_use` / `UseDecl` / `Item::Use` 与扫描器的 use 分支；`TokenKind::Use=13` 保留为僵尸槽位
   （仅 lexer 编解码 + 稳定性测试 + parser 禁用分支）；回归锁改为 import 版，并新增 use 拒绝的单元与 E2E 测试。
3. 本段（第三段）：本文档与 `LIB_DESIGN.md` 第 9 节链接行提交。

全量验证：`cargo test --workspace` 113 passed / 0 failed；`cargo clippy --workspace --all-targets -- -D warnings` 零告警。
CI 三路自动触发（macos-intel 仍按约定挂账最终发版阶段）。

## 6. 拍板结论（四点全部确认）

- [x] 一：`import "std";`（方案 A，字符串形态，为路径/版本化留出口）
- [x] 二：默认限定（`std::foo()` 不变，方案 A）
- [x] 三：`TokenKind::Use=13` 保留为僵尸槽位 + `Import=59` + 上界 `from_code(60)=None`；use 当轮即报错、零过渡；执行顺序调整为三段（迁移 → 禁用 → 文档）
- [x] 四：`.ixlib` 版本冻结 `0.1` 不 bump；追加新码值不 bump、仅已有码值语义变化才 bump（三条门禁已写死）
