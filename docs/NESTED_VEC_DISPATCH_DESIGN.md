# `Vec<Vec<T>>` 方法推断缺口：修复设计方案（json 阶段开工前置拍板）

> 状态：**用户已拍板方案 A，并已独立实施验证**。csv 已发布扁平签名保持不变；json 阶段可开工。
> 证据来源：对 `crates/injex-parser`、`injex-ir`、`injex-codegen`、`injex-interp` 的只读调研。

## 1. 问题陈述

csv 阶段消费者写：

```ix
let rows: Vec<Vec<string> > = csv::parse(src);
print(rows.get(0).len());   // 解析期报错
```

报 `无法确定方法调用 'len' 的接收者类型`。扁平 `Vec<string>` 则正常。该缺口使 filetypes 的
json（天然嵌套 object/array）无法用自然的二维形态表达，csv 因此采用扁平行主序权宜
（已登记为“csv 已知形态限制”，见 `LIB_DESIGN.md` §15.2）。

## 2. 根因（代码事实）

方法调用链路与缺口位置：

| 阶段 | 位置 | 行为 |
| --- | --- | --- |
| 解析 | `parser/lib.rs:1150-1230` `parse_unary` 后缀循环 | 链式调用生成嵌套 `MethodCall`：`len(object=get(object=Var(rows)))`。 |
| 类型校验 | `parser/lib.rs:1891-1944` `infer_type` | `Var` 从 env 命中类型；**struct 方法**返回类型能推断；**Vec 内置方法返回值不推断**。 |
| 归一化 | `parser/lib.rs:2043-2453` `norm_expr` | 报错误点 `:2214`；Vec 方法白名单 `:2217-2241`（`len/get/push/set → __vec_*`）。 |
| IR | `ir/lib.rs:1916-1961` `lower_vec_call` | 已从 `Vec<Vec<Str>>` 算出 `elem_ty=Vec<Str>` 并登记结果类型（`:1923-1924,1942`）。 |

逐帧推演 `rows.get(0).len()`：

1. 外层 `.len()` 归一化前先递归归一化接收者 `rows.get(0)`（`:2208`）。
2. 内层 `.get(0)`：`infer_type(Var rows)` 命中 env `Vec<Vec<Str>>`，走 Vec 白名单，改写为
   `ExprKind::Call { name: "__vec_get", args: [Var(rows), IntLit(0)] }`（`:2235-2238`）。
3. 回到外层 `.len()`：对接收者 `Call("__vec_get")` 调 `infer_type`（`:2212`）。
4. `infer_type` 的 `ExprKind::Call` 分支（`:1924-1933`）先查 `collect_methods` 的 mangled 名
   —— `__vec_get` 不在其中；再试 `name.split_once("::")` —— 无 `::`；返回 `None`。
5. `ok_or_else` 触发 `:2214` 报错。

**结论**：缺口在 parser 单文件；IR/codegen/interp/transpile 后端**已完整支持**嵌套 Vec，
无需改动。

## 3. 候选方案

| 方案 | 做法 | 落点 | 工作量 | 风险 |
| --- | --- | --- | --- | --- |
| **A（推荐）** | 让 `infer_type` 认识 `__vec_*` 返回值：`__vec_get` 取 receiver 的 `Type::Vec(inner)` 返回 `inner`；`__vec_len` 返回 `i32`；`push/set` 无返回则不参与链式 | `parser/lib.rs` 的 `infer_type` 单点；可选抽公共 helper 与白名单共用 | 小（1 函数 + 测试） | 低；需回归 `throw`/运算符脱糖/`__fmt__` 三处 `infer_type` 调用点 |
| B | 新增表达式级类型标注语法，给链式接收者显式标注 | lexer + parser + ir + interp + transpile + `LANGUAGE.md`，5+ crate | 中到大 | 高；不改根因，未标注链式仍失败，还引入新语法 |
| C | 解析时把链式调用展开为合成临时变量 | `parser/lib.rs` 的 `norm_expr`/`norm_block`，需处理 fresh-name 卫生、求值顺序、所有表达式上下文 | 中到大 | 中高；AST 无块表达式/表达式级 let，改造面大，且未修根因 |

现有 `simpletable.ix:9-12` 与 `csv.ix:3` 已用“带类型标注的局部行变量 / `__vec_get` 直接调用”
绕过缺口——证明“现有 `let` 标注已可满足”，故 B 的新语法无必要；C 不改根因。

## 4. 推荐方案 A 的详细落点

1. **`crates/injex-parser/src/lib.rs` `infer_type`（:1891-1944）**
   - 在 `ExprKind::Call` 分支增加 `__vec_get` / `__vec_len` 识别：
     - `__vec_get(args[0])` → `infer_type(&args[0])` 若为 `Type::Vec(inner)` 返回 `*inner`；
     - `__vec_len` → `Some(Type::I32)`；
     - 其余 `__vec_*`（push/set 无 AST Void 类型）返回 `None`（也不会被链式消费）。
   - 可选：在 `ExprKind::MethodCall` 分支（:1919-1923）同样补 Vec 分支，使归一化前的 AST 也自洽。
   - 可选但推荐：抽出 `vec_builtin_return_type`，让 `infer_type` 与 `norm_expr:2217-2241`
     共用，避免白名单逻辑两处漂移。
2. **测试**
   - parser 单测：新增“嵌套 Vec 链式 `.get(0).len()` 归一化成功、类型登记为 i32”。
   - CLI 三后端 smoke：新增 fixture `tests/nested_vec_chain.ix`，断言 `rows.get(0).len()`、
     `rows.get(0).get(1)` 在解释器/`-m pkg`/`-m elf|exe` 输出一致。
   - 诊断回归：保留“无接收者类型时报 `:2214` 原消息”的失败用例，防止误放宽。
3. **文档回写（拍板并执行后）**
   - `LIB_DESIGN.md` §15.2.4 状态改为“已修复”，§15.2 的 csv 形态限制可标注“可切换二维形态”。
   - `KNOWN_ISSUES.md` 新增已修复条目；`tests/libsrc/simpletable.ix:9-12`、`tests/libsrc/csv.ix`
     的“当前缺口/扁平化规避”注释更新。

## 5. 风险评估与回归面

- `infer_type` 另有三处调用：`validate_throw_types`（:1980）、运算符脱糖（:2125/2176）、
  print `__fmt__`（:2313）。新增 `__vec_*` 分支只返回具体 `Type::Vec/I32`，不影响
  `is_custom_type`（仅匹配 `Type::Named`），`throw` 检查属语义修正但需回归。
- `validate_program`（:1461-1798）不做接收者推断，无需改动。
- 无 AST/IR/后端结构变更，不涉及 ABI，不触碰 wasm 结果区与 string 槽布局。

## 6. 拍板记录（已完成）

- [x] 采用**方案 A**（parser `infer_type` 单点修复），拒绝 B/C。
- [x] 方案 A 落地后，json 阶段可用自然二维形态 `Vec<Vec<...>>`；
      csv 已发布签名保持扁平，避免破坏消费者。
- [x] 该缺口作为独立修复先提交（parser + 测试 + 文档），再开 json 阶段。

> 三项均已拍板并实施验证；json 阶段的前置阻塞已解除。

## 7. 还债轮复核（A-256 string 槽扩容之后）

> 记录于还债轮第 3 项：确认方案 A 的修复与 item 1 的 wasm 内存地图重排无冲突。

- **冲突面评估**：方案 A 仅改 parser `infer_type` 的返回类型推断，不生成新的 wasm 数据段、
  不触碰 string 槽 / `CONCAT` / `IOV_BASE` / struct/Vec 地址区，因此与 A-256 内存地图重排无交集。
- **实测复核**（`CARGO_TARGET_DIR=E:\injex-build\workspace-target`）：
  - `cargo test -p injex-cli --test nested_vec_chain_smoke`：1 passed，解释器 / `-m pkg` /
    native 三端输出逐字节一致（`2\nbb\nccc\n`）。
  - parser 单测 `nested_vec_chain_methods_infer_element_types` 仍通过。
- **结论**：ISSUE-10 保持“已修复”，无需改图、无需新增代码；本项以文档记录收官。
