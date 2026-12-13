# Injex 设计与架构总览

本文面向新成员，描述 Injex 编译器的整体架构、编译流水线、各 crate 职责，以及贯穿全项目的几个关键设计决策。
语言语法请见 [`LANGUAGE.md`](LANGUAGE.md)，包格式请见 [`INJX_FORMAT.md`](INJX_FORMAT.md)，
已知缺陷请见 [`KNOWN_ISSUES.md`](KNOWN_ISSUES.md)。

Injex 是一门静态类型、表达式导向的语言（`.ix`），语法风格介于 Rust 与 Python 之间。
当前版本为 v0.3。

## 1. 整体流水线

```
.ix 源码
  │
  ▼
Lexer ──► TokenKind / Position ──► Parser
                                    │  AST（Program / Item / Expr / Stmt）
                                    │  · struct 静态校验（重名/递归/未知类型，带行列号）
                                    │  · 方法调用归一化（obj.method → 修饰名 Call）
                                    ▼
                                  IxIR
                                    │  Module / Function / BasicBlock / Instr
                                    │  · impl 有效函数展开（SelfType 具体化）
                                    │  · Vec / Handle 内置方法降级
                                    ▼
                    ┌───────────────┼────────────────┐
                    ▼               ▼                ▼
              Interpreter      LLVM codegen      WASM codegen
              (injex run)      -m elf / -m exe    -m pkg (.injx)
                                                      │
                                                      ▼
                                                injex-runtime
                                                (wasmtime 加载执行)
```

三个执行后端：

| 后端 | 命令 | 状态 |
| --- | --- | --- |
| 解释器 | `injex run file.ix` | 完整支持 v0.3 全部语言特性 |
| LLVM 原生 | `injex build -m elf` / `-m exe` | 基础类型完整；**不支持 struct / Vec 指令** |
| WASM 包 | `injex build -m pkg` + `injex-runtime` | 完整支持 v0.3 全部语言特性 |

解释器与 WASM 包路径共享同一套语义权威层（见第 5 节），行为保证一致；这是 CI 的核心验收方式。

## 2. 八个 crate 的职责

| crate | 职责 |
| --- | --- |
| `injex-lexer` | 词法分析：定义 `TokenKind`、`Position`，行注释、字符串转义、词法错误（带行列号） |
| `injex-parser` | AST 定义（`Program`/`Item`/`Expr`/`Stmt`）、递归下降解析、struct 静态校验、方法调用归一化 |
| `injex-ir` | 定义 `IrType`、`Operand`、`Instr`、`Terminator`、`Module`，AST→IR lowering，struct 布局注册表 |
| `injex-interp` | 树遍历解释器：定义 `Value`，实现表达式求值、struct Copy 语义、Vec 引用语义、类型校验 |
| `injex-std` | **权限单一权威层**：symbiosis API 签名、错误类别、权限映射表与宿主函数实现（见第 5 节） |
| `injex-codegen` | 两个后端：`wasm.rs`（IxIR→wasm32）、LLVM 后端（IxIR→LLVM IR）；`pkg.rs` 打包 `.injx` |
| `injex-runtime` | WASM 宿主：wasmtime + WASI，读 manifest 构造权限、注册 host function、OS 限制校验 |
| `injex-cli` | 命令行入口：`run` / `build` 子命令、参数解析（`--allow`、`--target-os`）、统一错误格式化 |

`injex-std` 被解释器与 runtime 共同依赖，是两者语义一致性的根基。

## 3. 关键设计决策

### 3.1 方法调用归一化

Injex 的方法在 AST 阶段就完成归一化，使后端无需感知 impl 语义：

- parser 校验通过后，将：
  - 关联函数 `Type::func(...)`（无 `self`）与方法调用 `obj.func(...)`（首参 `self`）
  - 改写为普通的 `Call`，内部名为 `mangle_method(type_name, method)` → `__impl_<Type>_<method>`；
  - `self` 作为第一个实参传入。
- Vec / Handle 的内置方法同样归一化为普通调用：
  - `v.len()` → `__vec_len`，`v.get(i)` → `__vec_get`，`v.set(i,x)` → `__vec_set`，`v.push(x)` → `__vec_push`
  - `h.stat()` → `__handle_stat`，`h.read(...)` → `__handle_read`，`h.write(...)` → `__handle_write`
- 结果：IR / 解释器 / WASM codegen 全部复用普通函数路径，**解释器和 `-m pkg` 行为天然一致**。
- 调用解析优先级：impl 方法 / 关联函数优先，其次宿主 API（`host::list` 等）。
- 编译期友好错误：方法不存在、`::` 与 `.` 误用、`self` 规则违规，均带行列号。

### 3.2 值表示（运行时 vs IR）

| 层次 | 类型 | 值形态 |
| --- | --- | --- |
| AST | `Type` | `I32/U8/I64/Bool/Str/Named/SelfType/Vec(Box<Type>)` |
| 解释器 | `Value` | `Int / U8 / I64 / Bool / Str / Struct / Vec / Void` |
| IR | `IrType` | `Void / I32 / I64 / U8 / Bool / Str / Struct(id) / Vec(inner)` |

- **struct 采用 Copy 语义**：赋值、传参、返回值均深拷贝。
  - 解释器：`Struct` 值按字段 `clone`。
  - IR / WASM：struct 值是指向实例内存的指针；`StructCopy` 指令通过 `memory.copy` 复制整块内存实现深拷贝。
- **Vec 采用引用语义**：赋值、传参共享同一底层数据。
  - 解释器：`Value::Vec(Rc<RefCell<Vec<Value>>>)`。
  - IR / WASM：Vec 值是指向 `{ptr, len, cap}` 堆描述符的指针。
- struct 内存布局：每字段 4 字节，`i64` 字段 8 字节对齐（cursor 非 8 倍数时补 4）；`FieldLoad` 按字段类型选 `i32.load` / `i64.load`。
- WASM 堆：64 KiB bump 分配器，无回收；深拷贝时用独立 `tmp_alloc` 保存旧栈指针，避免覆盖源指针。

### 3.3 权限单一权威层

symbiosis 的所有 API 语义集中在 `injex-std`，解释器和 WASM runtime 只做参数/返回值适配：

```
                ┌──────────────────────────────┐
                │        injex-std（权威）      │
                │  · API 签名                   │
                │  · API_PERMISSIONS 映射表      │
                │  · PermissionSet::check()      │
                │  · 宿主函数实现 + 错误类别     │
                └──────────┬───────────┬─────────┘
                           │           │
                 解释器 ───┘           └─── WASM runtime
                 --allow               manifest [permissions]
```

- 三种权限：`process_read` / `inject` / `network`，**默认全部拒绝**。
- 映射表一次定型（`API_PERMISSIONS`）：
  - `process_read`：`host::list`、`host::attach`、`__handle_stat`、`__handle_read`
  - `inject`：`__handle_write`、`inject::library`、`host::spawn`
  - `network`：`net::request`
- 所有宿主 API 在任何系统调用之前先做权限与句柄检查；失败返回带类别的 `PermissionDenied`（消息明确指出缺少哪个 permission 字段），**禁止 panic**。
- 统一错误类别见 `injex_std::Error`：`PermissionDenied / ProcessNotFound / InvalidHandle / NotImplemented / Io / InvalidArgument`。
- `HostContext` 持有权限集合与句柄表，解释器与 runtime 各自持有一个实例。
- 权限来源：
  - 解释器：CLI `--allow process-read|inject|network` → `PermissionSet`。
  - WASM 包：`injex build -m pkg --allow ...` 写入 manifest `[permissions]`，runtime 加载时解析。
- Handle 是**不透明类型**（预置 struct，禁止字面量构造），类型本身即权限凭证，只能由 `host::attach` / `host::spawn` 产生。
- WASM host ABI 采用结构化结果槽（Process / Handle / Vec 的线性内存布局固定），codegen 与 runtime 共享槽地址常量，i64 参数走 wasm i64 类型。

### 3.4 预置类型

`parser::prelude_structs()` 在解析时注入标准环境，用户无需定义：

- `Process { pid: i64, name: string }`
- `Handle { pid: i64, id: i64 }`（`opaque = true`，禁止字面量构造）

## 4. 错误与诊断

统一格式：`文件:行:列: 类别: 描述`，类别为 `词法错误 / 语法错误 / 运行时错误 / IR 错误`。
源码类错误（struct 重名、方法不存在、`::`/`.` 误用等）均携带行列号，由 `Position` 贯穿各层传递。

## 5. 版本与后续

当前版本 v0.3，已完成 struct、impl 方法、Vec/i64 与 symbiosis 结构化 API 重构。
尚未实现：`.ixlib` 库系统、原生后端对 struct/Vec 的支持；已知限制见 [`KNOWN_ISSUES.md`](KNOWN_ISSUES.md)。
