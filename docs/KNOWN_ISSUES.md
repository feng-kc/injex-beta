# Injex 已知缺陷

本文件登记 v0.3 中已知但尚未修复的缺陷。每项注明**影响**、**复现方式**与**目标修复版本**。
这些是明确的限制，不是 bug 清单中的意外行为；解释器和 WASM（`-m pkg`）路径在这些限制上行为一致。

---

## ISSUE-1：原生后端（`-m elf` / `-m exe`）不支持 struct / Vec

- **影响**
  - 使用 LLVM 原生后端编译含 struct 定义、struct 字面量、字段访问、impl 方法或 `Vec<T>` 的程序会失败。
  - codegen 遇到相关指令时返回清晰错误：
    `原生后端（ELF/EXE）暂不支持 struct/Vec；请使用 injex build -m pkg（WASM 后端）`
  - 基础类型（`i32` / `u8` / `i64` / `bool` / `string`）的原生编译不受影响。
  - 用户只能对含 struct/Vec 的程序使用解释器（`injex run`）或 WASM 包（`-m pkg`）。
- **复现方式**
  1. 编写使用 struct 的程序（如 `tests/struct_basic.ix` 或 `tests/struct_methods.ix`）。
  2. 执行 `injex build tests/struct_basic.ix -m exe -o out.exe`。
  3. 观察到上述错误信息，编译中止；改用 `-m pkg` 可正常生成并运行。
- **目标修复版本**
  - v0.4：原生后端补齐 struct 内存布局与 Copy 语义（对齐规则、按值深拷贝），以及 Vec 的堆描述符支持，
    使其与解释器 / WASM 行为一致。

---

## ISSUE-2：WASM 后端 `Vec.push` 不扩容

- **影响**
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
- **目标修复版本**
  - v0.4：`VecPush` 在 `len == cap` 时按倍增策略重新分配数据区、拷贝旧元素并更新描述符的 `ptr`/`cap`，
    与解释器语义对齐；补双路径一致性验收。

---

## ISSUE-3：`print(i64)` 截断到低 32 位

- **影响**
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
- **目标修复版本**
  - v0.4：`print` 辅助函数（LLVM printf 路径与 WASI 路径）增加 i64 分支，直接按 64 位输出；
    移除 `CastOp::I64ToI32` 在 print 路径的插入，补大整数打印的双路径验收。

---

## 备注

- 上述三项均已确认在 v0.3 当前代码中存在，非回归问题。
- 修复时应保留解释器与 WASM（`-m pkg`）双路径一致性，并在 CI 中新增对应验收步骤。
- 其他尚未实现但不属于缺陷的能力（如 `.ixlib` 库系统、原生后端 struct/Vec 之外的语言特性）
  见 [`PROGRESS.md`](PROGRESS.md) 的后续阶段。
