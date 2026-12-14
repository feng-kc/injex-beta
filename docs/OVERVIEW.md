# Injex 设计与架构总览

本文面向新成员，描述 Injex 编译器的整体架构、编译流水线、各 crate 职责，以及贯穿全项目的几个关键设计决策。
语言语法请见 [`LANGUAGE.md`](LANGUAGE.md)，包格式请见 [`INJX_FORMAT.md`](INJX_FORMAT.md)，
已知缺陷请见 [`KNOWN_ISSUES.md`](KNOWN_ISSUES.md)。

Injex 是一门静态类型、表达式导向的语言（`.ix`），语法风格介于 Rust 与 Python 之间。
当前版本为 v0.5。

除 `.ix` 源码外，v0.5 起可将受限 C / Python 子集转译为 Injex 源码；映射表见
[`TRANSPILE.md`](TRANSPILE.md)。

## 1. 整体流水线

```
.ix 源码
  │
  ▼
Lexer ──► TokenKind / Position ──► Parser
                                    │  AST（Program / Item / Expr / Stmt）
                                    │  · struct / class 静态校验（重名/递归/未知类型，带行列号）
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
| 解释器 | `injex run file.ix`（默认先静态类型检查；`--no-typecheck` 跳过） | 完整支持 v0.4 全部语言特性 |
| LLVM 原生 | `injex build -m elf` / `-m exe` / `-m macho` | 基础类型、struct（含 `class`）、impl 方法与 Vec 均支持；struct/Vec 使用 `malloc` 堆；target 架构由 `std::env::consts::ARCH` 决定 |
| WASM 包 | `injex build -m pkg` + `injex-runtime` | 完整支持 v0.4 全部语言特性 |

解释器、WASM 包与 LLVM 原生路径共享同一套 IR 语义（见第 5 节），行为保证一致；这是 CI 的核心验收方式。
解释执行前默认调用 IR lowering 做一次性静态检查（丢弃产物），因此类型错误会在执行前以
`类型检查错误` 报出；`--no-typecheck` 是保留解释器动态行为的逃生口，仅用于兼容旧程序。

## 2. 九个 crate 的职责

| crate | 职责 |
| --- | --- |
| `injex-lexer` | 词法分析：定义 `TokenKind`、`Position`，行注释、字符串转义、词法错误（带行列号） |
| `injex-parser` | AST 定义（`Program`/`Item`/`Expr`/`Stmt`）、递归下降解析、struct/class 静态校验、方法调用归一化 |
| `injex-ir` | 定义 `IrType`、`Operand`、`Instr`、`Terminator`、`Module`，AST→IR lowering，struct 布局注册表 |
| `injex-interp` | 树遍历解释器：定义 `Value`，实现表达式求值、struct Copy 语义、Vec 引用语义、类型校验 |
| `injex-std` | **权限单一权威层**：symbiosis API 签名、错误类别、权限映射表与宿主函数实现（见第 5 节） |
| `injex-codegen` | 两个后端：`wasm.rs`（IxIR→wasm32）、LLVM 后端（IxIR→LLVM IR）；`pkg.rs` 打包 `.injx` |
| `injex-runtime` | WASM 宿主：wasmtime + WASI，读 manifest 构造权限、注册 host function、OS 限制校验 |
| `injex-transpile` | v0.5：受限 C / Python L1 子集 → 统一 `TransNode` → `.ix` 文本；TODO 收集与 `report.md` |
| `injex-cli` | 命令行入口：`run` / `build` / `check` / `transpile` 子命令、参数解析（`--allow`、`--target-os`、`--lang`）、统一错误格式化 |

`injex-std` 被解释器与 runtime 共同依赖，是两者语义一致性的根基。
`injex-transpile` 不依赖 injex lexer/parser，独立产出供 `injex check` / `injex run` 消费的 `.ix` 文本。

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

- `class X { ... }` 与 `struct X { ... }` 完全等价，均解析为 `StructDef`；`impl X` 对两者一致。
  `class` 仅作为未来引用语义的推荐写法，当前没有实现任何引用语义差异。
- **struct 采用 Copy 语义**：赋值、传参、返回值均深拷贝。
  - 解释器：`Struct` 值按字段 `clone`。
  - IR / WASM：struct 值是指向实例内存的指针；`StructCopy` 指令通过 `memory.copy` 复制整块内存实现深拷贝。
  - LLVM 原生：struct 值是指向 `malloc` 堆块的指针；`StructCopy` 用 `memcpy`，字段偏移按 x86_64 ABI 重算（指针/i64 8 字节对齐）。
- **Vec 采用引用语义**：赋值、传参共享同一底层数据。
  - 解释器：`Value::Vec(Rc<RefCell<Vec<Value>>>)`。
  - IR / WASM：Vec 值是指向 `{ptr, len, cap}` 堆描述符的指针（wasm32 为 12 字节）。
  - LLVM 原生：描述符为 `{ptr:i64, len:i32, cap:i32}`（16 字节），数据与描述符均由 `malloc` 分配；`push` 分配新数据区、`memcpy` 旧元素并更新描述符。
- struct 内存布局：IR 每字段 4 字节、`i64` 字段 8 字节对齐；WASM 直接复用 IR 偏移，原生后端按 64 位指针重新计算偏移。
- WASM 堆：64 KiB bump 分配器，无回收；深拷贝时用独立 `tmp_alloc` 保存旧栈指针，避免覆盖源指针。

### 3.3 权限单一权威层

symbiosis 的所有 API 语义集中在 `injex-std`，解释器和 WASM runtime 只做参数/返回值适配：

```
                ┌──────────────────────────────┐
                │        injex-std（权威）      │
                │  · API 签名                   │
                │  · API_PERMISSIONS 映射表      │
                │  · PermissionSet::check()      │
                │  · 权限/句柄门控（lib.rs）    │
                │  · backend/platform/<os>.rs   │
                │  · 宿主函数实现 + 错误类别     │
                └──────────┬───────────┬─────────┘
                           │           │
                 解释器 ───┘           └─── WASM runtime
                 --allow               manifest [permissions]
```

平台条件只出现在 `backend/platform/`；解释器 / IR / runtime 不感知具体 OS。
macOS 的 `task_for_pid` 权限模型见 [`SYMBIOSIS.md`](SYMBIOSIS.md)。

- 三种内置权限类：`process_read` / `inject` / `network`，以及库自定义权限 `<库名>.<权限名>`，**默认全部拒绝**。
- `PermissionSet` 是内置类集合与 `extra` 集合的并集；`grant` / `grant_extra` 是唯一授权写入口。
- 映射表一次定型（`API_PERMISSIONS`）：
  - `process_read`：`host::list`、`host::attach`、`__handle_stat`、`__handle_read`
  - `inject`：`__handle_write`、`inject::library`、`host::spawn`
  - `network`：`net::request`
- 所有宿主 API 在任何系统调用之前先做权限与句柄检查；失败返回带类别的 `PermissionDenied`（消息明确指出缺少内置字段或 `<库名>.<权限名>`），**禁止 panic**。
- 统一错误类别见 `injex_std::Error`：`PermissionDenied / ProcessNotFound / InvalidHandle / NotImplemented / Io / InvalidArgument`。
- `HostContext` 持有权限集合与句柄表，解释器与 runtime 各自持有一个实例。
- 权限来源：
  - 解释器：CLI `--allow process-read|inject|network`（兼容 `process_read`）或 `--allow <库名>.<权限名>` → `PermissionSet`。
  - WASM 包：`injex build -m pkg --allow ...` 写入 manifest `[permissions]`（含 `extra`），runtime 加载时解析。
  - 库自定义权限必须由库 manifest `[permissions].defined` 定义，并在 `[exports].permissions` 中导出；
    runtime 从 `.injx` 包内 `lib/*/manifest.toml` 读取并校验，未导出一律拒绝。
- Handle 是**不透明类型**（预置 struct，禁止字面量构造），类型本身即权限凭证，只能由 `host::attach` / `host::spawn` 产生。
- WASM host ABI 采用结构化结果槽（Process / Handle / Vec 的线性内存布局固定），codegen 与 runtime 共享槽地址常量，i64 参数走 wasm i64 类型。

### 3.4 异常后端方案决策（v0.4 阶段 1）

两种候选方案对比后，选择**显式错误槽通道**：

| 方案 | 优点 | 不足 |
| --- | --- | --- |
| WASM `try_table` + tag | 原生 WASM 结构化异常；wasm-encoder 0.263 / wasmtime 51 已支持 | tag 是静态的，无法直接表达 Injex 的“按顺序匹配 Error 子类”；仍需 `catch_all` + 运行时类型分派；跨版本运行时兼容与 trap 映射成本高 |
| 显式错误槽通道（采用） | 复用现有 `i32` 返回状态；宿主 API 已是 `i32` 状态字；解释器/原生/WASM 可共享同一套类型匹配语义；不依赖 WASM EH 提案 | 需在调用后插入错误检查；异常不能跨 WASM 边界（规范已明确不做） |

采用方案的具体约定：

- 线性内存固定错误槽：`flag:i32`、`type_id:i32`、`value_ptr:i32`、`name_ptr:i32`、`message_ptr:i32`。
  `flag=0` 表示无待处理异常；非零表示正在传播。
- `throw` 写入错误槽并从当前函数返回；每次可能抛出的调用后检查 `flag`，若在 `try` 内则跳到该 try 的 catch 分派链，否则继续向上返回。
- catch 按书写顺序比较 `type_id` 及其父链；`Error` 兜底；命中后复制异常值绑定到 `e`，清除 `flag`。
- 宿主 API 错误在 WASM 边界写入错误槽并返回状态字，不再 trap；权限检查顺序与语义不变。
- 未捕获异常由 runtime / CLI 读取错误槽，输出 `Uncaught <类型名>: <message>` 并以非零码退出。
- 实现状态：解释器、WASM 与 LLVM 原生（`-m elf`/`-m exe`）均已落地；原生后端用 LLVM 全局错误槽 +
  IR 已有的 `IsError`/`CondBr` 分派实现，不依赖 libc `setjmp/longjmp` 栈展开。

### 3.5 预置类型

`parser::prelude_structs()` 在解析时注入标准环境，用户无需定义：

- 异常基类与内置子类：`Error { message: string }`、`PermissionDenied`、`ProcessNotFound`、
  `InvalidHandle`、`NotImplemented`、`Io`、`InvalidArgument`（均继承 `Error`，不可重定义）。
- `Process { pid: i64, name: string }`
- `Handle { pid: i64, id: i64 }`（`opaque = true`，禁止字面量构造）

### 3.6 L1 转译器（v0.5）

`injex transpile` 将受限 C / Python 子集转为 Injex 源码，映射规则唯一权威见 [`TRANSPILE.md`](TRANSPILE.md)。

- 两个语言前端各自独立词法/语法分析，但都降为统一的 `TransNode` 中间表示，再由 `emit` 生成 `.ix` 文本。
- 转译器**不依赖** injex lexer/parser 产物；产物由 `injex check` 做词法/语法/静态校验，确保可直接通过。
- **不可转译语法绝不静默丢弃**：一律输出 `// TODO(transpile): [L行号] 原代码 — 原因` 注释，并计入逐文件统计与 `report.md`。
  - C：浮点字面量、`float`/`double` 声明、指针、不支持的 `printf` 格式符等。
  - Python：`class`、`import`、`try`、`lambda`、缩进不一致等。
- 类型/语句映射要点：C `int`/`long`→`i32`/`i64`、`char*`→`string`、`printf`→`print`；Python `int`→`i32`、
  `list`→`Vec<i32>`、`range()`→`while`、f-string 与 `print` 多参数→`print(...)`。
- `print(...)` 以空格连接多参数输出一行，与 Python `print` 一致；C `printf` 的紧凑格式依赖空格对齐语义（见 `TRANSPILE.md`）。
- CLI：`injex transpile <file> -o <out.ix> [--lang c|python]`（单文件，语言可省略时按扩展名推断）；
  `injex transpile <dir> -o <outdir> --lang c`（目录批量，生成 `report.md`）。
- 明确不做：L2/L3 语法、struct/类映射、C++/Java/JS、转译后自动编译运行。

## 4. 错误与诊断

统一格式：`文件:行:列: 类别: 描述`，类别为 `词法错误 / 语法错误 / 运行时错误 / IR 错误`。
源码类错误（struct 重名、方法不存在、`::`/`.` 误用等）均携带行列号，由 `Position` 贯穿各层传递。

## 5. 版本与后续

当前版本 v0.5。v0.4 已完成 struct、impl 方法、Vec/i64、symbiosis 结构化 API 重构，以及 `print(i64)`、
WASM `Vec.push` 扩容和原生后端 struct/Vec 三项缺陷修复；`class` 作为 `struct` 等价关键字加入。
异常类与 `throw/catch` 已完成，解释器、WASM 与原生（ELF/EXE）三路径一致（v0.4 清债阶段）。
纯编译期声明宏已完成：parser 产出 AST 后展开、校验前完成，后端零改动。
v0.5 新增 `injex check`（只词法/语法/静态校验，不执行）与 L1 受限 C / Python 转译器 `injex transpile`。

macOS 阶段已完成 `-m macho`、CI 双架构验证与 symbiosis 真实系统调用（内存读写需 root；
`inject::library` 因 SIP 不实现）。尚未实现：`.ixlib` 库系统、宏导出/跨库共享；L2/L3 转译语法不在范围内。
已知限制见 [`KNOWN_ISSUES.md`](KNOWN_ISSUES.md)。
