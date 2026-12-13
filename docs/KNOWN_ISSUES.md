# Injex 已知缺陷

本文件登记 Injex 的已知缺陷与限制。每项注明**影响**、**复现方式**与**状态/目标版本**。
已修复项保留记录以便追溯；解释器和 WASM（`-m pkg`）路径在各项上保持行为一致。

| 编号 | 缺陷 | 状态 |
| --- | --- | --- |
| ISSUE-1 | 原生后端不支持 struct/Vec | **已修复**（v0.4） |
| ISSUE-2 | WASM `Vec.push` 不扩容 | **已修复**（v0.4） |
| ISSUE-3 | `print(i64)` 截断低 32 位 | **已修复**（v0.4） |
| ISSUE-4 | 空 Vec 字面量 `[ ]` 无法按 `Vec<i64>` 推断 | **开放**（v0.4） |
| ISSUE-5 | 原生后端（`-m elf` / `-m exe`）不支持异常 | **开放**（v0.4 阶段 1） |
| ISSUE-6 | 声明宏不导出、不能跨库共享 | **开放**（v0.4 阶段 2） |

---

## ISSUE-1：原生后端（`-m elf` / `-m exe`）不支持 struct / Vec ✅ 已修复（v0.4）

> 修复：原生后端按 x86_64 ABI 重新计算 struct 字段偏移（指针/i64 8 字节对齐），实例与 Vec 数据区
> 用 `malloc` 分配，字段读写编译为 `i8*` 字节偏移 + `load/store`，Copy 语义用 `memcpy`。
> Vec 描述符采用 `{ptr:i64, len:i32, cap:i32}`；`push` 分配新数据区、`memcpy` 旧元素并更新描述符。
> 回归：`struct_basic` / `struct_methods` / `vec_basic` / `vec_grow` / `class_interop` 五个用例在
> Linux ELF 实机链接运行，与解释器/WASM 输出一致。

- **影响（修复前）**
  - 使用 LLVM 原生后端编译含 struct 定义、struct 字面量、字段访问、impl 方法或 `Vec<T>` 的程序会失败。
  - codegen 遇到相关指令时返回清晰错误：
    `原生后端（ELF/EXE）暂不支持 struct/Vec；请使用 injex build -m pkg（WASM 后端）`。
  - 用户只能对含 struct/Vec 的程序使用解释器（`injex run`）或 WASM 包（`-m pkg`）。
- **复现方式（修复前）**
  1. 编写使用 struct 的程序（如 `tests/struct_basic.ix` 或 `tests/struct_methods.ix`）。
  2. 执行 `injex build tests/struct_basic.ix -m elf -o out`。
  3. 观察到上述错误信息，编译中止；改用 `-m pkg` 可正常生成并运行。
- **修复版本**：v0.4。

---

## ISSUE-2：WASM 后端 `Vec.push` 不扩容 ✅ 已修复（v0.4）

> 修复：`VecPush` 在 `len >= cap` 时按倍增策略扩容——从 VEC_SP bump 分配新数据区、
> 用 `memory.copy` 拷贝旧元素、更新描述符 `ptr`/`cap`，再写入新元素并自增 `len`。
> 回归测试 `tests/vec_grow.ix` 验证解释器与 WASM 输出一致（含 i32/i64 元素、cap=2 与 cap=0 场景）。

- **影响（修复前）**
  - `Vec` 在 WASM 后端用 `{ptr, len, cap}` 堆描述符表示，`cap` 在 `VecNew` 时固定为初始元素个数。
  - `v.push(x)` 只写入现有数据区并递增 `len`，**不会重新分配更大的数据区**。
  - 当 push 次数使 `len` 超过 `cap` 时，会越界写入相邻堆内存，可能导致数据损坏或 trap（行为未定义），
    而不是抛出明确的容量错误。
  - 解释器路径不受此限制（底层为动态 `Vec`），因此同一程序在解释器与 WASM 上可能出现差异。
- **复现方式**
  1. 编写构造短 Vec 并多次 push 的程序，例如：
     ```
     fn main() {
         let v: Vec<i32> = [1, 2];   // cap = 2
         v.push(3);
         v.push(4);                   // len 超过 cap，越界
         print(v.len());
     }
     ```
  2. 解释器 `injex run` 输出合理结果（如 `4`）。
  3. `injex build ... -m pkg` 后用 `injex-runtime` 运行，可能输出错误值或 trap。
- **修复版本**：v0.4。

---

## ISSUE-3：`print(i64)` 截断到低 32 位 ✅ 已修复（v0.4）

> 修复：IR `lower_print` 不再插入 `CastOp::I64ToI32`，i64 直接分派到新辅助函数 `ix_print_i64`；
> LLVM 后端用 `printf("%lld")`，WASM 后端新增 `print_i64`（i64 逐位转换，正确处理 i64::MIN）。
> 回归测试 `tests/print_i64.ix` 验证 `2^32+1`、`i64::MAX` 等大值在解释器与 WASM 均完整输出。

- **影响（修复前）**
  - IR lowering 阶段对所有传给 `print` 的 `i64` 值插入 `CastOp::I64ToI32`（截断到低 32 位），
    因为 `print` 的辅助函数当前只支持 32 位整数输出。
  - 绝对值大于 `2^31-1` 的 `i64` 值会被错误打印（只保留低 32 位），可能表现为负数或错误正数。
  - 解释器与 WASM 后端均受此限制（两者都执行该 IR 转换），但与实际 i64 语义不符。
  - 典型受影响场景：直接打印大 PID、大时间戳或大整数常量。
- **复现方式**
  1. 编写程序打印超过 32 位的 i64 值：
     ```
     fn main() {
         let x: i64 = 4294967297i64;   // 2^32 + 1
         print(x);
     }
     ```
  2. 解释器与 WASM 均输出 `1`（低 32 位），而非 `4294967297`。
- **修复版本**：v0.4。

---

## ISSUE-4：空 Vec 字面量 `[]` 无法按 `Vec<i64>` 等类型推断（开放）

- **影响**
  - IR lowering 中空 Vec 字面量 `[]` 默认元素类型固定为 `I32`（`elem_ty.unwrap_or(IrType::I32)`），
    声明为 `let e: Vec<i64> = [];` 时，`coerce_operand` 无法把 `Vec<I32>` 转为 `Vec<I64>`，
    报 `类型不匹配：需要 Vec<i64>，发现 Vec<i32>`。
  - 解释器路径无此限制（空 Vec 大小为零，元素类型校验空集为真），故两路径不一致。
  - 非空 Vec 字面量（如 `[10i64]`）不受影响。
- **复现方式**
  1. 编写 `fn main() { let e: Vec<i64> = []; e.push(1i64); }`。
  2. 解释器可运行；`injex build -m pkg` 报 IR 类型不匹配错误。
- **目标修复版本**
  - v0.4：`lower_vec_literal` 在空字面量时读取上下文期望类型（由 `let` 声明/参数类型传入），
    或让 `coerce_operand` 支持空 `Vec` 的元素类型重标注。

---

## ISSUE-5：原生后端（`-m elf` / `-m exe`）不支持异常（开放）

- **影响**
  - v0.4 阶段 1 的异常语义已在解释器与 WASM（`-m pkg`）后端完整实现并保持一致。
  - LLVM 原生后端遇到异常指令/终止符会返回明确错误：`原生后端暂不支持异常；请使用解释器或 -m pkg`。
  - 含 `throw` / `try` / `catch` 或调用可能抛出宿主异常的 API 的程序，暂不能用 `-m elf/exe` 编译。
- **复现方式**
  1. 执行 `injex build tests/exceptions_basic.ix -m elf -o /tmp/exceptions_basic`。
  2. 观察到“原生后端暂不支持异常”的错误；改用 `injex run` 或 `-m pkg` 可正常运行。
- **目标修复版本**
  - 后续阶段为 LLVM 后端实现与错误槽等价的低层异常通道（或等价的状态机/跳转方案），
    再恢复三路径一致性；本阶段验收只要求解释器与 WASM 一致。

## ISSUE-6：声明宏不导出、不能跨库共享（开放）

- **影响**
  - v0.4 阶段 2 的 `macro_rules!` 仅在当前源码文件内可见，宏定义不会进入最终 AST。
  - `.ixlib` 场景下无法导入/导出宏；也不支持递归生成 `macro_rules!`。
- **复现方式**
  1. 在库文件中定义宏，在另一个文件中调用，会得到“未定义宏”。
- **目标修复版本**
  - 与 `.ixlib` 库系统一并设计宏导出与命名空间；当前阶段仅保留文档占位。
- **`.ixlib` 开场决策项（尚未开始，未选择）**
  - 开始 `.ixlib` 时的第一个讨论项必须是“宏是否允许进库”，先给方案对比再动手：
    - a. 宏随库导出，`use` 时展开；
    - b. 宏仅限单文件，不进库。
  - 在用户确认前不实现任一方案，也不开始 `.ixlib`。

## 备注

- ISSUE-1、ISSUE-2、ISSUE-3 已在 v0.4 修复；ISSUE-4、ISSUE-5、ISSUE-6 仍开放。
- 修复时保留解释器、WASM（`-m pkg`）与原生（`-m elf/exe`）三路径一致性；CI 已为三项修复新增验收步骤。
- `.ixlib` 库系统等尚未实现的能力见 [`PROGRESS.md`](PROGRESS.md) 的后续阶段。
