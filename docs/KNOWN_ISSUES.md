# Injex 已知缺陷

本文件登记 Injex 的已知缺陷与限制。每项注明**影响**、**复现方式**与**状态/目标版本**。
已修复项保留记录以便追溯；解释器和 WASM（`-m pkg`）路径在各项上保持行为一致。

| 编号 | 缺陷 | 状态 |
| --- | --- | --- |
| ISSUE-1 | 原生后端不支持 struct/Vec | **已修复**（v0.4） |
| ISSUE-2 | WASM `Vec.push` 不扩容 | **已修复**（v0.4） |
| ISSUE-3 | `print(i64)` 截断低 32 位 | **已修复**（v0.4） |
| ISSUE-4 | 空 Vec 字面量 `[ ]` 无法按 `Vec<i64>` 推断 | **已修复**（v0.4 清债） |
| ISSUE-5 | 原生后端（`-m elf` / `-m exe`）不支持异常 | **已修复**（v0.4 清债） |
| ISSUE-6 | 声明宏不导出、不能跨库共享 | **已修复**（库统一为 `.ix` 源码；包管理格式另挂账） |
| ISSUE-7 | CI macOS 沙箱 runner 进程不可见，`host::list` 成功路径仅本地 Mac 可验 | **开放**（环境限制，非缺陷） |
| ISSUE-8 | 节 3 `use` 真实装载后 `use symbiosis;` 被误当外部库 | **已修复**（v0.5-lib s4 后续修复） |
| ISSUE-9 | `size_of()` 三后端不一致（IR/wasm 8 vs 原生物理 16） | **已修复**（自定义类型第一版，按现存 bug 记） |
| ISSUE-10 | `Vec<Vec<T>>` 链式方法无法推断中间接收者类型 | **已修复**（filetypes 阶段 2 方案 A） |
| ISSUE-11 | wasm `Vec<string>` 的 `set` / 数组字面量未复制源串，值被轮转槽覆盖 | **已修复**（filetypes 阶段 3） |
| ISSUE-12 | json 源码库畸形输入显式抛 `InvalidArgument`，消息是内部 tag 而非语法诊断 | **开放**（与 ISSUE-26 合并排期，统一诊断机制） |
| ISSUE-13 | yaml 源码库不支持锚点/引用/合并键，命中即抛 `InvalidArgument` | **开放**（本期不支持，filetypes 阶段 4） |
| ISSUE-14 | 解释器 `call_user` 只保存/恢复参数，`let` 局部变量共享槽、返回不恢复 | **已修复**（还债轮 1） |
| ISSUE-15 | wasm string 槽内容上限 124B，超长字面量静默截断 | **已修复**（还债轮 2，上限 252B） |
| ISSUE-16 | wasm 异常匹配位图按 struct 数无界增长，高位异常类左移溢出 panic | **已修复**（追加项：位图位移改用异常类序号 + struct 数上限显式失败） |
| ISSUE-17 | 运行时栈反射不支持；`caller()` 只返回编译期静态注入的直接调用者 | **开放**（有意收窄，caller() 轮已登记语义边界） |
| ISSUE-18 | 函数重载仅 `default` 构造函数支持；普通 impl 方法与自由函数重载未支持 | **开放**（有意收窄，class 轮只落 default 重载） |
| ISSUE-19 | `default` 构造函数体只接受函数体顶层的 `self.field = expr;`；嵌套条件赋值未支持 | **开放**（有意收窄，class 轮登记；诊断明确拒绝，不静默忽略） |
| ISSUE-20 | wasm `StructNew` 按字段数×4 分配且全用 `i32.store`，含 `i64` 字段时 wasm 校验失败 | **已修复**（class 轮混合字段对拍暴露，独立 fix commit） |
| ISSUE-21 | wasm `FieldStore` 对 `i64` 字段写入用 `i32.store`，plain struct 字段赋值校验失败 | **已修复**（ISSUE-20 后续直接断言暴露，独立 fix commit） |
| ISSUE-23 | 自创标量 ⑥ 隐式转换声明表未实施；仅显式 `as` 可用 | **已修复**（⑥ 已落地，含 parser/IR 决策点微调，见 `CUSTOM_SCALAR_DECISIONS.md` 第 1c 项细则） |
| ISSUE-24 | fuel 仅 wasm/.injx 后端提供；解释器与原生无 fuel/watchdog | **开放**（后端能力差异，按拍板） |
| ISSUE-25 | `Vec.get/set` 接受 i64 下标，原生后端生成 icmp i64/i32 非法 IR | **已修复**（IR lowering 统一 i32 下标） |
| ISSUE-26 | 诊断修正建议机制缺失，建议类文本散落在错误主文 | **开放**（与 ISSUE-12 合并排期，统一错误码 + span + suggestion） |
| ISSUE-27 | 解释器不支持 i64 算术（add/sub/mul/div/rem/比较/neg） | **已修复**（三端 i64 对拍） |
| ISSUE-28 | ext 系列库仅承诺单后端，非承诺端能力待扩展 | **开放**（有意收窄；WinApi 已落地库内自撤，见 `EXT_LIBRARIES.md`） |
| ISSUE-29 | 函数值/闭包传参未支持，WinApi 回调无法表达 | **已修复**（顶层 `fn` 作为裸 C 函数指针；带捕获闭包另挂 ISSUE-33） |
| ISSUE-30 | C ABI 结构体布局未支持，Win32 结构体无法按值传参 | **已修复**（`#[repr(C)]` 最小版；显式 align 另挂 ISSUE-32） |
| ISSUE-31 | 宽字符/W 系列 API 与编码转换未支持 | **已修复**（`L"..."` 编译期 UTF-16LE + fastwinapi W 系列；A 系列保留） |
| ISSUE-32 | extern 回调生命周期与 trampoline 所有权 | **已修复**（语义由显式 `align(N)` 订正为回调生命周期；`align(N)` 仍不做，见下） |
| ISSUE-33 | 带捕获的闭包传 FFI 未支持 | **已修复**（`user_data` 显式上下文通路，不支持真捕获闭包直接过 ABI） |
| ISSUE-34 | Injex 内部函数值一等公民未支持 | **已修复**（一等函数值 + `Vec<fn>` + `IndirectCall`，纯语言层） |
| ISSUE-35 | 绑定生成器（从 DLL 自动生成 `extern fn` 声明） | **已修复**（最小 C 头 → `.ix` 源码库，见 `BINDGEN.md`） |
| ISSUE-36 | DLL 热卸载 / 资源 DLL（DllMain 子账已拆半关闭） | **开放**（剩余范围，见 `BACKEND.md`） |
| ISSUE-37 | bindgen 扩展（typedef 链 / enum / 函数指针 typedef / 位域诊断） | **已修复**（本批增量关闭，见 `BINDGEN.md`） |
| ISSUE-39 | bindgen 完整 C 预处理器 / C++ 类模板 / 自动语义化命名 / union / 位域 / 变长参数 | **开放**（长线挂账，见 `BINDGEN.md`） |
| ISSUE-38 | 嵌套递归依赖 / 中央仓库网络拉取 / 语义化版本约束求解 / 预编译分发 | **开放**（包管理最小面外，见 `PACKAGE.md`） |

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

## ISSUE-4：空 Vec 字面量 `[]` 无法按 `Vec<i64>` 等类型推断 ✅ 已修复（v0.4 清债）

> 修复：`FnLowerer` 增加 `current_ret`，新增 `lower_expr_expected(&Expr, Option<&IrType>)`；
> `Stmt::Let` / `Stmt::Return` / 调用实参把期望类型传入空 Vec 字面量 lowering，空 `[]` 直接构造
> `IrType::Vec(inner)`。无上下文时报错 `宏展开产物中无法推断空 Vec 的元素类型：...`（含 `宏调用链`），
> 不再静默回退为 `I32`。回归 `tests/macros_vec_infer.ix` 解释器与 WASM 输出一致。

- **影响（修复前）**
  - IR lowering 中空 Vec 字面量 `[]` 默认元素类型固定为 `I32`（`elem_ty.unwrap_or(IrType::I32)`），
    声明为 `let e: Vec<i64> = [];` 时，`coerce_operand` 无法把 `Vec<I32>` 转为 `Vec<I64>`，
    报 `类型不匹配：需要 Vec<i64>，发现 Vec<i32>`。
  - 解释器路径无此限制（空 Vec 大小为零，元素类型校验空集为真），故两路径不一致。
  - 非空 Vec 字面量（如 `[10i64]`）不受影响。
- **复现方式（修复前）**
  1. 编写 `fn main() { let e: Vec<i64> = []; e.push(1i64); }`。
  2. 解释器可运行；`injex build -m pkg` 报 IR 类型不匹配错误。
- **修复版本**：v0.4 清债阶段（提交 `e03b800`）。
  - `cargo test -p injex-ir` 3 passed，含「有上下文推断」「无上下文报错」两个新单测。
  - `tests/macros_vec_infer.ix` 解释器与 WASM 输出同为 `3 / 1 / 4 / 2 / 20 / 1 / 42`；
    CI 另断言无上下文空 Vec 失败且消息含「宏展开」「无法推断」。

---

## ISSUE-5：原生后端（`-m elf` / `-m exe`）不支持异常 ✅ 已修复（v0.4 清债）

> 修复：LLVM 后端以全局错误槽（flag/type/value/name/msg/match_bits）配合 IR 已显式化的
> `IsError`/`CondBr` 分派实现异常传播，即所选「全局状态/跳转」方案的具体落地，不依赖 libc
> `setjmp/longjmp` 栈展开。`main` 未捕获异常时经 `fprintf(stderr, ...)` 上报并返回 1；EXE 目标用
> `__acrt_iob_func(2)` 取 stderr，避免 UCRT 不导出 `stderr` 符号导致的 `LNK2019`。
> 回归：`tests/exceptions_native.ix` 三后端 stdout 一致，`exceptions_uncaught.ix` 退出码/stderr 一致。

- **影响（修复前）**
  - v0.4 阶段 1 的异常语义已在解释器与 WASM（`-m pkg`）后端完整实现并保持一致。
  - LLVM 原生后端遇到异常指令/终止符会返回明确错误：`原生后端暂不支持异常；请使用解释器或 -m pkg`。
  - 含 `throw` / `try` / `catch` 或调用可能抛出宿主异常的 API 的程序，暂不能用 `-m elf/exe` 编译。
- **复现方式（修复前）**
  1. 执行 `injex build tests/exceptions_basic.ix -m elf -o /tmp/exceptions_basic`。
  2. 观察到“原生后端暂不支持异常”的错误；改用 `injex run` 或 `-m pkg` 可正常运行。
- **修复版本**：v0.4 清债阶段（提交 `23610bd`、`2861f19`）。
  - 支持 `SetError`/`IsError`/`ClearError`/`ErrorMatches`/`BindCaught` 与 `Throw`/`Rethrow` 占位返回；
    `CondBr` 把 i32 异常条件归一化为 i1；宿主 API stub 默认拒绝并写 `PermissionDenied` 错误槽。
  - ELF 实机（Debian 12，`gcc -no-pie`）与 EXE 实机（LLVM 19.1.7 + MSVC）均验证异常输出、catch 顺序、
    跨库异常类、权限拒绝与未捕获退出码；CI 新增 `native-backends` / `native-exe` 两处验收。
  - 微基准 `tests/bench/exception_{baseline,hotpath}.ix`：中位数 `0.029s` / `0.030s`，差约 3.4%，低于 5%。

## ISSUE-6：声明宏不导出、不能跨库共享 ✅ 已修复（库统一为 `.ix` 源码）

- **影响**：v0.4 阶段 2 的 `macro_rules!` 仅在当前文件可见，无法跨库共享。
- **已实现**：库统一为 `.ix` 源码库；纯宏库直接注册限定宏，含顶层导出项的库按源码库导出面注入；
  消费者侧调用点展开，双定位保留。`.ixlib` 中间产物已退役，能力被源码库超集覆盖。
- **挂账（包管理格式）**：出现预编译分发 / 隐藏源码 / 多库版本需求时，再启动独立大轮：
  压缩包 + 源码 + 版本信息 + 嵌套依赖；版本解析与依赖解析不在本轮范围。

## ISSUE-8：`use symbiosis;` 在节 3 `use` 真实装载后被误当外部库 ✅ 已修复

- **影响**
  - 节 3 把 `use <名>;` 从“语法接受、运行时忽略”改成真实 `.ixlib` 装载后，内置模块
    `symbiosis`（其宿主 API 由 `injex_ir::symbiosis_signature` 与 `injex_std` 直接提供，
    磁盘上没有 `symbiosis.ixlib`）被误当外部库装载，报“库 'symbiosis' 未找到”。
  - 连带把 CI 的 `native-backends` / `wasm-backend` / `macos` job 第一步（跑 `tests/hello.ix`，
    其中含 `use symbiosis;`）全部判红；`examples/08`、`09`、`10` 同样受影响。
- **复现方式**
  1. `injex run tests/hello.ix` 或 `injex check tests/hello.ix` → 报
     “库 'symbiosis' 未找到；已搜索以下路径：…/symbiosis.ixlib”。
  2. 节 2 commit `5a11a10` 的 CI 该三步全绿；节 3 commit `309c95a` 起转红——确认回归引入点。
- **状态/目标版本**：**已修复**。CLI 装载循环对内置模块 `symbiosis` 做豁免（`is_builtin_module`），
  恢复其“语法接受、运行时忽略”语义；补单测（内置模块判定）与端到端回归
  （`crates/injex-cli/tests/builtin_use_smoke.rs` 直接跑 `tests/hello.ix` 的 run + check）。
  本地 `cargo test --workspace`（78 passed）+ `clippy -D warnings` 全绿。
  另：CI 的 apt/Homebrew LLVM 安装步骤加 3 次重试，消解偶发网络抖动（transpile 的 apt exit 100、
  macos-intel 的 bottle 下载失败）。

## ISSUE-9：`size_of()` 三后端不一致 ✅ 已修复（自定义类型第一版，按现存 bug 记）

- **影响**
  - `struct S { p: string, x: i32 }`：IR / wasm 口径 `string` 字段按 4 字节指针槽算得 `size = 8`，
    原生后端按 64 位物理布局（指针 8 字节）算得 16。若 `size_of()` 直接读取后端物理大小，
    同一程序在解释器 / `-m pkg` / `-m exe` 下会返回不同值，破坏三后端行为一致性。
- **复现方式**
  1. 修复前用 `size_of(S)`（`S` 同上）分别在 `injex run`、`-m pkg`、`-m exe` 下打印，出现 8 / 8 / 16 分歧。
- **状态/目标版本**：**已修复**。在 `injex-ir` 抽出唯一规范布局 `canonical_layout`（声明顺序 + 自然对齐，
  指针槽 4 字节、`i64` 8 字节对齐、末尾对齐到 8），`size_of()` 三后端统一返回规范逻辑大小（本例 8）。
  **决定：逻辑大小 ≠ 原生物理大小**——原生保留自身 8 字节指针槽的 malloc 布局，字段偏移不暴露给用户，
  差异不可观测。回归 `crates/injex-cli/tests/sizeof_smoke.rs` 钉住三路一致。
- **挂账**：FFI / C 互操作章节出现时，逻辑布局须升格为物理布局（布局规范 v2，重审 4 字节指针槽）。
- **本轮边界**：自创标量运算符规则与显式 `as` 只改值语义，不改 `canonical_layout` / `size_of` 逻辑值；
  FFI 与布局 v2 立场保持不变。

## ISSUE-7：CI macOS 沙箱 runner 进程不可见（环境限制，非缺陷，开放）

- **影响**
  - 部分云 CI 的 macOS runner（本次为 namespace ARM64 runner）在容器内运行，PID 1 是受限 init，
    libproc `proc_pidinfo` 无法枚举到普通子进程。
  - 表现：`host::list()` 在非 root 下返回空/受限列表；`attach(1)` 先抛 `ProcessNotFound`
    而非 `PermissionDenied(requires root)`。因此 `list → attach → stat` 的"枚举到子进程"
    成功路径无法在该 runner 上验证。
  - **这是 runner 的进程可见性限制，不是 Injex 缺陷**：权限门控、空列表行为、spawn、
    `PermissionDenied` 语义、SIP 边界，以及 `sudo` 下的 Mach `task_for_pid` /
    `mach_vm_read_overwrite` 读写链路（与进程枚举无关）均可照常验证。
- **复现方式**
  - 在 namespace macOS runner 的 CI job 里执行 `injex run tests/sym_env_probe.ix --allow process-read`，
    输出为进程数 `0` + `PID1_NOTFOUND`；同一脚本在本地真实 Mac 输出进程数 > 0 且
    `PID1_NEEDS_ROOT`。
  - 失败证据（修复前的 CI）：<https://github.com/feng-kc/injex-beta/actions/runs/49098073072>
    （`macos` job → `symbiosis` 步骤，`attach(1)` 抛 `ProcessNotFound: 进程 1 不存在`）。
  - 后续证据：<https://github.com/feng-kc/injex-beta/actions/runs/49102122794>
    （改用长期存活的子进程后，`attach(child)` 仍在 `bsd_info` 阶段抛 `ProcessNotFound`，
    确认 `proc_pidinfo` 被整体拦截，而非子进程退出导致）。
- **当前处理**
  - `macos` job 开头以 `tests/sym_env_probe.ix` 做**有证据的条件跳过**：仅当"进程数 0 且
    PID1_NOTFOUND"同时成立时，跳过"list 枚举成功路径"断言并打 `::warning`；证据写入 CI 日志。
    权限门控 / 空列表行为 / spawn / SIP / sudo Mach 读写链路全部照常执行。
  - 沙箱中 `attach` 无法到达 `require_root` 分支，非 root 的 `requires root` 断言改用
    `spawn` 句柄的 `h.read`：macOS 后端先检查 root 再调用 `task_for_pid`，语义等价且不依赖
    进程枚举。真实 Mac 仍走原 `list→attach` 路径，不跳过任何断言。
  - `macos-intel`（GitHub-hosted，PID 1 为 launchd）不启用探测，始终全量断言。
- **关闭条件**
  - 若将来改用自托管 Mac mini runner（真实 macOS、非容器、PID 1 为 launchd），
    探测将不再判定为沙箱、自动恢复全量断言；届时可关闭本 issue 并移除条件跳过逻辑。
  - 关闭前保留条件跳过，不得无条件忽略 `list` 成功路径断言。

---

## f64 支持边界与打印约定（编译器级已实现）

- `f64`（含 `float`/`double` 别名）已支持：普通小数与指数字面量、局部变量、全局 `const` 初值、
  函数参数/返回值、加减乘除与比较、三后端 `print`。f64 与整数不做隐式转换，混合运算明确报错。
- **固定 6 位打印约定**：解释器 `format!("{:.6}", v)`、native `printf("%.6f")`、WASM 手写定点
  格式化（符号 → `f64.abs` → 乘 1e6 后 `f64.nearest` → `i64.trunc` → 整数/6 位小数），三端逐字节一致。
- 暂不支持 `Vec<f64>` 与 struct 的 f64 字段： parser / IR 给出明确诊断，避免扩大布局改造范围。
- `math_*` 内建与 `macro/math.ixlib` 宏样板已提供（`libs/macro/math.ix` 只导出宏，计算在编译器内建完成）；
  转译器对 C/Python 源语言浮点的支持仍属 TODO（Injex 本语言 f64 已支持，二者不要混淆）。

---

## ISSUE-10：`Vec<Vec<T>>` 链式方法无法推断中间接收者类型 ✅ 已修复（filetypes 阶段 2 方案 A）

> 修复：parser `infer_type` 新增 `__vec_get` 返回元素类型、`__vec_len` 返回 `i32` 的推断，
> 并补齐归一化前 Vec 方法的返回值推断；`rows.get(0).len()` 与 `rows.get(0).get(1)` 不再报
> “无法确定方法调用 'len' 的接收者类型”。三后端 smoke 见
> `crates/injex-cli/tests/nested_vec_chain_smoke.rs`。

- **影响（修复前）**：`Vec<Vec<T>>` 只能用带类型标注的局部行变量或直接调用 `__vec_get`
  绕过，无法写自然的链式表达式；json 的二维形态因此被阻塞。
- **复现方式（修复前）**：
  ```
  fn main() {
      let rows: Vec<Vec<string> > = [["a", "bb"]];
      print(rows.get(0).len());
  }
  ```
  解析期报“无法确定方法调用 'len' 的接收者类型”。
- **修复范围**：仅 parser `infer_type` 单点；IR/wasm/native/解释器原本已支持嵌套 Vec 布局。
  csv 公开签名按用户拍板保持扁平行主序，json 可用二维形态。
- **状态**：已修复，独立提交并三端验收通过。

---

## ISSUE-11：wasm `Vec<string>` 的 `set` / 数组字面量未复制源串，值被轮转槽覆盖 ✅ 已修复（filetypes 阶段 3）

> 修复：`injex-codegen/src/wasm.rs` 的 `VecSet` 与 `VecNew`（元素类型 `Str`）在写入时，
> 与已有的 `VecPush` / 函数返回路径一致，把源串槽内容复制到字符串值堆的独立槽，
> 而不是直接存源指针。字符串值堆 `STR_HEAP` 迁到高地址空闲带（400004 起）并把
> `MEMORY_PAGES` 从 5 增到 16，避免长程序（如 json 解析）耗尽旧的 147 槽单调堆后
> 覆盖 `STR_RESULT_SLOT` / 内建结果池。三端 smoke 见
> `crates/injex-cli/tests/json_source_lib_smoke.rs`。

- **影响（修复前）**：wasm 后端里，`Vec<string>` 的 `set` 和数组字面量 `[a, b]` 直接存
  源串槽指针。而这些源串常来自 32 槽 CONCAT / 内建结果轮转池；当后续字符串操作轮转
  超过 32 次，槽内容被覆盖，`get` 出的值变成无关字符（如数字 `30` 变成 `"j"`）。
  解释器和 native 用拥有所有权的字符串，不受影响，故只在 wasm 后端出现分歧。
- **复现方式（修复前）**：
  ```
  fn main() {
      let v: Vec<string> = ["", ""];
      v.set(1, to_string(5));
      let i: i32 = 0;
      while i < 40 { let s: string = to_string(i); i = i + 1; }
      print(parse_i32(v.get(1)));   // wasm 曾输出被覆盖的槽值而非 5
  }
  ```
- **修复范围**：仅 wasm codegen 的字符串写入路径与堆布局常量；IR/解释器/native 本就正确。
  语义不变，纯属修正 wasm 后端遗漏的值语义复制。
- **影响面闭环**：修复后对 string / csv / ini / properties 四阶段三端对拍全部复跑确认通过
  （连同 json、vec、nested_vec 等既有三端测试），确认写入路径改动未波及既有源码库；
  全工作区 `cargo test --workspace` 与 `cargo clippy --workspace --all-targets -- -D warnings` 均绿。
- **状态**：已修复，json 三端验收与全工作区回归通过。
- **内存地图**：本次 `STR_HEAP` 迁址与 `MEMORY_PAGES` 5→16 已登记到
  [`WASM_MEMORY_LAYOUT.md`](WASM_MEMORY_LAYOUT.md)，后续内存分配以该地图为准。

---

## ISSUE-12：json 源码库畸形输入抛 `InvalidArgument`（诊断质量已知限制）

> 状态：**开放 / 仅诊断质量限制**，非崩溃、非静默错误。三端行为一致，可 `catch`。

- **触发条件**：`json::parse` / `json::write` 遇到语法不符的输入（如 `{ "a": }`、
  字符串未闭合、非法 `\uXXXX`、对象中缺冒号、数组/对象未闭合、尾部有多余字符等）。
- **当前行为**：`tests/libsrc/json.ix` 的 `js_fail(tag)` 已改为**显式抛**
  `throw InvalidArgument { message: tag };`，不再用 `parse_i32(tag)` 对非数字 tag 的隐式
  降级技巧。因此畸形输入会抛 `InvalidArgument`，调用方可 `catch e: InvalidArgument` 捕获。
  三端（解释器 / native / wasm+runtime）实测一致：夹具 `1 2` 触发 `js_fail("parse-eof")`，
  三端均输出 `caught parse-eof`（异常消息即 tag 本身）。
  - 还债轮第 4 项已移除 `parse_i32` 降级路径，改为显式 `throw`，与"显式失败"原则对齐。
    注：库内另有 `parse_f64` 在数字字面量非法时抛 `InvalidArgument`（如 `{ "a": }`），
    该路径本就是显式调用内建的结果，不属于 `js_fail` 降级技巧。
- **限制（未达标部分）**：异常消息是内部 tag（如 `parse-eof`、`expect-mismatch`、
  `string-eof`、`object-loop`），不是面向用户的 JSON 语法诊断（缺少出错位置、期望 token
  说明）。这是显式栈迭代解析器为规避解释器递归局部槽冲突而采取的信息压缩。
- **影响**：功能上可 catch、不崩溃、不静默吞错；仅有诊断质量债务。正常输入不受影响。
- **后续方向**：与 ISSUE-26 合并排期，纳入统一诊断机制（错误码 + span + suggestion）。
  解析器状态若携带行列位置，可把 tag 换成带位置的 JSON 语法错误；不再单独立项，避免语法膨胀，
  本轮（还债轮）不实施。

---

## ISSUE-13：yaml 源码库不支持锚点/引用/合并键（本期不支持）

> 状态：**开放 / 本期明确不支持**，命中即抛可 catch 的 `InvalidArgument`，非崩溃、非静默错误。
> 三端行为一致（`crates/injex-cli/tests/yaml_source_lib_smoke.rs::yaml_anchor_rejected_three_backends`）。

- **触发条件**：`yaml::parse` 遇到 YAML 锚点定义 `&name`、别名引用 `*name` 或合并键 `<<:`，
  出现在行首、序列元素 `- &a` / `- *a`、映射值 `k: &a` / `k: *a` 或合并键位置。
- **当前行为**：`tests/libsrc/yaml.ix` 的 `ym_check_anchor(s)` 检测上述形态后调用
  `ym_fail("anchor-unsupported")`，后者用 `parse_i32(tag)` 抛 `InvalidArgument`。调用方可
  `catch e: InvalidArgument` 捕获。三端（解释器 / native / wasm+runtime）实测一致：
  `amp` / `star` / `merge` / `seq_amp` 四类输入均输出 `caught-invalid-argument`，
  正常输入不受影响。
- **限制（未达标部分）**：本期不支持锚点/引用/合并键语法，应用若依赖这些 YAML 特性需
  自行预处理或改用等价展开写法。异常消息是内部 tag（`anchor-unsupported`），不是面向
  用户的语法诊断（同 ISSUE-12 的降级路径）。
- **影响**：功能上可 catch、不崩溃、不静默吞错；正常 YAML 子集（块映射、块序列、标量、
  空容器、注释）不受影响。
- **后续方向**：待需要支持锚点/引用时，按用户拍板的"避免语法膨胀"原则另行立项；
  本期（filetypes 阶段 4）不实施。

---

## ISSUE-14：解释器 `call_user` 局部 `let` 变量共享槽、返回不恢复 ✅ 已修复（还债轮 1）

> 状态：**已修复**。三端行为一致；源码库不再需要函数级唯一前缀约定。

- **根因（已消除）**：`crates/injex-interp/src/lib.rs::call_user` 旧实现只保存/恢复**参数名**，
  函数体内的 `let` 局部变量直接写入 `self.globals` 共享槽，返回不恢复，导致被调函数覆盖
  调用方同名局部变量。
- **修复**：`call_user` 改为在调用前快照整个 `self.globals` 与 `self.const_globals`，写入参数，
  执行函数体后完整恢复两个作用域。与 wasm 后端“全局变量在每个函数入口初始化为独立副本”
  语义一致（`wasm.rs::encode_function`）。Vec 为 Rc 引用语义，快照只复制槽位映射，
  `push`/`set` 仍共享底层数据，故被调函数对传入 Vec 的修改对调用方可见（json/yaml 源码库依赖此语义）。
  `print` 输出（`self.output`）与宿主副作用（`self.host`）不在快照内，正常保留。
- **回删规避**：`tests/libsrc/yaml.ix` 已回删全部函数级唯一前缀，恢复自然命名（`i`/`n`/`t`/
  `row` 等），证明帧隔离修复独立于命名约定。
- **回归验证**：
  - 解释器新增 3 个针对性单测并在旧实现下确认全部失败、修复后全部通过：
    `callee_local_does_not_clobber_caller`（被调局部覆盖调用方）、
    `recursion_keeps_each_frames_locals`（递归各帧局部隔离）、
    `nested_calls_isolate_same_name_locals`（嵌套调用同名局部隔离）。
  - `yaml` / `json` / `toml` / `html` 四个 `source_lib_smoke` 三端对拍全绿；`cargo test --workspace`
    与 `cargo clippy --workspace --all-targets -- -D warnings` 全绿。
- **对 closure/function-value 轮的意义**：真正的帧隔离已就位，闭包捕获变量可绑定到各自调用帧，
  本项不再是该轮前置阻塞。

---

## ISSUE-15：wasm string 槽上限 124B ✅ 已修复（还债轮 2）

> 状态：**已修复**。上限提升到 **252B**（槽 256B），不再是 124B 静默截断。
> B-bump / B-free-list 动态分配方案永久不支持，若将来需要无上限 string 另立独立轮。

- **修复前**：`MAX_STR_SLOT` 四个落点各自硬编码 124；wasm 静态字面量与拼接结果静默截断，
  解释器/native 对超长值不设统一上限；`Vec<string>` 固定结果区 148 段。
- **修复**：
  - 在 `injex-std` 收敛 `MAX_STR_SLOT = 252` 与 `MAX_STR_VEC_SEGMENTS = 74`，
    codegen(wasm/native)、runtime、interp 全部引用该单一常量。
  - wasm 槽 128→256B；CONCAT 迁到 16388；内建池 60256~68448；struct/Vec 区上移约 4KB；
    `STR_VEC_STRING` 148→74 槽；`STR_HEAP_END` 顶到 16 页末尾 1048576。
  - `STR_HEAP` 每次 bump 前检查 `SP + 256 <= STR_HEAP_END`，否则抛可 catch 的 `InvalidArgument`。
  - 用户可见字符串结果（内建 / host API）超过 252B 抛可 catch 的 `InvalidArgument`，不截断。
  - 内存地图与实测水位（峰值 417 槽 / 106,752B，余 2116 槽）写入
    `docs/WASM_MEMORY_LAYOUT.md`。
- **回归证据**：
  - `string_api_smoke.rs::string_slot_256_bounds_three_backends`：125B、250B 三端通过，
    253B 三端均捕获 `InvalidArgument`。
  - `csv/json/ini_properties` 边界夹具改为 252/253B 与 74/75 段并三端对拍。
  - `string_api_smoke.rs::long_literal_wasm_diff`：295/297B 字面量解释器/native 通过，
    wasm 在函数入口抛 `InvalidArgument`，差异已登记。
- **保留限制**：252B 仍是固定上限；无上限字符串要求动态分配，本轮按拍板不实施。

---

## ISSUE-16：wasm 异常匹配位图按 struct 数无界增长，高位异常类左移溢出 panic ✅ 已修复（追加项 / class 轮前置）

> 状态：**已修复**。位图位移改用异常类序号（根因修复），struct 数 > 64 编译期显式失败；
> `ERR_MATCH_BITS` 地图区块未动。该缺陷**先于**还债轮第①项即存在，不是 string 槽扩容引入的回归。
> 三端回归：`crates/injex-cli/tests/exception_match_bits_smoke.rs`（3 passed）。

- **静态地图复核结论**：按 `docs/WASM_MEMORY_LAYOUT.md` §3 逐区核对 codegen 全部地址常量，
  **30 个静态区两两不重叠**（相邻间隙均 ≥0），`STR_HEAP_END == 16*65536` 断言成立；
  还债轮第①项的 map 重排本身没有引入静态重叠。嵌入 Vec 堆的 host 结果槽（180000/195000/196000）
  属 §5.3 既有的有意重叠，非新增。
- **发现的潜在越界（变量长度区）**：`ERR_MATCH_BITS` 在地图中登记为 64 项（300032~300544，
  每项 8 字节 u64），但 `crates/injex-ir/src/lib.rs::lower_program` 用
  `vec![0; structs.len()]` 按**全部 struct 数**分配，而非按异常类数；codegen 按每项 8 字节写入。
  - struct 总数达到 122 时，位图写指针到 `300032 + 122*8 = 301008`，越过 `VEC_OOB_MSG_SLOT`（301000）
    起点的固定异常槽带。由于 data section 写入顺序是先位图、后固定异常槽，实际被固定槽覆盖而不致
    运行期错读，但仍属地图登记边界与代码写入量的不一致。
  - 更严重的是 `crates/injex-ir/src/lib.rs:786` 的 `bits |= 1u64 << idx` 用 **struct 全局下标**做位移，
    异常类数量虽被限制 ≤64，但**下标**未限制：prelude 注入 10 个 struct（8 异常类 + Process/Handle），
    用户再声明 54 个 struct 后接一个 `class Boom : Error`，Boom 下标为 64，`1u64 << 64` 触发
    `attempt to shift left with overflow` panic（解释器/编译期均 panic，wasm 包因构建失败而不存在）。
    阈值实测：53 个用户 struct 时正常，54 个即 panic。
- **影响**：普通程序（文件解析五库、字符串 API、fixture）远低于阈值，不受影响；仅在大量 struct
  声明 + 高位异常类组合下触发，属编译期 panic，非 catch 异常。
- **复现（panic 分支）**：
  ```
  // 54 个 struct P1..P54，随后：
  class Boom : Error { code: i32 }
  fn main() { try { throw Boom { code: 7, message: "x" }; }
              catch e: Boom { print(e.code); } }
  ```
  `injex run` 在 IR lowering 处 panic；`build -m pkg` 同样 panic。
- **修复（追加项，class 轮前置）**：
  1. **根因修复——位图位移改用异常类序号**：`lower_program` 新增 `exception_ordinals`（按 struct
     索引，异常类给 0..N-1 紧凑序号，非异常类为 usize::MAX），写入 `Module`；位图构建改
     `bits |= 1u64 << ordinal(ancestor)`；native / wasm 的 `ErrorMatches` 改用
     `exception_ordinals[catch_struct_id]` 做位移，不再用 struct 全局下标。struct id 与序号不同的
     异常类（如 UnsupportedPlatform id 9 / 序号 7）三端 catch 一致。
  2. **显式失败替代静默越界写**：`lower_program` 在 `structs.len() > 64` 时返回 `LowerError`
     （消息含 `InvalidArgument: struct 数量 N 超过 64`），`run`（默认类型检查）与 `build -m pkg/exe`
     三端均在编译期拒绝，不再 panic，也不静默越界写。`ERR_MATCH_BITS` 地图区块（300032~300544）
     未动，`ERR_TYPE` 仍写 struct id（runtime host 异常的 `EXC_*` 常量依赖该口径）。
  3. **三端回归**：`crates/injex-cli/tests/exception_match_bits_smoke.rs` 三条——
     `struct_count_64_passes_three_backends`（10 prelude + 53 struct + Boom = 64，三端输出
     `caught-boom 7 / done`）、`struct_count_65_fails_explicitly_three_backends`（=65，三端均含
     `InvalidArgument` 且无 panic）、`exception_ordinal_differs_from_struct_id_three_backends`
     （id≠序号的异常类 + 宿主错误槽 catch，三端一致）。全量 `cargo test --workspace` 与
     `cargo clippy --workspace --all-targets -- -D warnings` 均绿。
- **状态**：已修复，独立提交；本项不再是 class/closure 轮前置阻塞。

---

## ISSUE-17：运行时栈反射不支持，`caller()` 仅静态直接调用者（有意收窄）

- **影响**：语言不提供运行时调用栈反射。`caller()` 是编译期静态注入的内建：调用点把
  直接调用者名写入隐藏 `string` 形参，被调函数读取该值；它不扫描调用栈，也不返回完整
  调用链。
- **边界**：
  - 顶层入口 `caller()` 返回 `""`；显式调用 `main` 也按入口语义返回 `""`。
  - A→B→A 递归链中 B 内 `caller()` 返回 `"A"`，而不是更早的调用者。
  - 源码库的 `lib::fn` 包装函数转发调用者名，库函数内 `caller()` 返回真正的用户调用者；
    库内部互调返回直接调用它的库函数名。
  - 内置 callee 不调 `caller()`，无错误路径；返回值最坏为 `""`。
- **复现/验收**：`crates/injex-cli/tests/caller_smoke.rs` 五类用例三端逐字节对拍。
- **状态**：开放（有意收窄）；如未来需要任意栈帧信息，须另立运行时栈反射特性，不复用
  `caller()` 语义。

---

## ISSUE-18：函数重载仅 `default` 构造函数支持（有意收窄）

- **影响**：本轮只实现 `impl X` 内多个 `fn default` 的参数类型重载；`default(X, args...)`
  按实参静态类型精确匹配，零/多匹配报带候选签名的编译错误。普通 impl 方法重载、自由函数
  重载、返回类型重载均不支持。
- **证据/边界**：重载决议发生在 parser `normalize_calls`，内部名 `__impl_X_default$n`；
  诊断显示源名 `default` 与参数签名，不暴露内部名。无隐式转换、无整数提升。
- **状态**：开放（有意收窄）。若要扩展重载，须另立特性并保证三端修饰名不冲突。

---

## ISSUE-19：`default` 构造函数体只接受顶层字段赋值（有意收窄）

- **影响**：`fn default(...)` 的函数体只接受**顶层** `self.field = expr;`；嵌套在
  `if` / `while` / `try` 内的字段赋值编译期拒绝并提示。构造体中读取 `self`、调用 `self`
  方法、构造自身类型（`X { ... }` / `default(X, ...)`）同样拒绝。
- **理由**：脱糖把顶层字段赋值直接搬入 `return X { ... };`，无需引入隐式零值初始化；
  嵌套赋值若静默忽略会破坏“字段必须显式赋值”红线，因此宁可明确拒绝。
- **状态**：开放（有意收窄）。如需条件赋值，须另设“局部槽 + 显式初值”方案并重新拍板。

---

## ISSUE-20：wasm `StructNew` 对 `i64` 字段用 `i32.store` ✅ 已修复（class 轮独立 fix）

- **复现**：`struct Mix { a: i32, c: i64 }` + 字面量构造，仅 `-m pkg` 运行时报
  `WebAssembly translation error: type mismatch: expected i32, found i64`；解释器与 native
  正常。用普通 struct（无 class/default）同样复现，证明是既有缺陷而非 class 糖引入。
- **根因**：`crates/injex-codegen/src/wasm.rs` 的 `StructNew` 按 `字段数 * 4` 分配实例块，
  且无视字段 IR 类型一律 `i32.store`；`StructCopy` 则使用 IR 规范 `StructInfo.size`。
- **修复**：`StructNew` 改用 `ix.structs[struct_id].size` 分配，并按字段 `IrType::I64`
  选择 `i64.store`（memarg 对齐 3），其余保持 `i32.store`。
- **验收**：`class_methods_smoke.rs` 的 `mixed_fields_class_layout_matches_three_backends`
  含 `i32 / string / i64 / Vec<string>` 与 `size_of()`，三端逐字节对拍通过。
- **状态**：已修复，独立提交。

---

## ISSUE-21：wasm `FieldStore` 对 `i64` 字段用 `i32.store` ✅ 已修复（ISSUE-20 后续直接断言）

- **复现**：`struct Wide { a: i32, b: i64, c: string }` + `w.b = 9i64;`，仅 `-m pkg` 报
  `type mismatch: expected i32, found i64`；plain struct（无 class/default）同样复现。
- **根因**：`Instr::FieldStore` 原不携带字段类型，wasm codegen 无条件 `i32.store`；
  IR lowering 处已知 `fty` 但未向下传递。
- **修复**：`FieldStore` 增加 `ty: IrType`，lowering 从字段描述写入；wasm codegen 按
  `IrType::I64` 选择 `i64.store`（memarg 对齐 3），其余保持 `i32.store`；native codegen 忽略该字段。
- **验收**：`sizeof_smoke.rs::plain_struct_with_i64_field_sizeof_and_field_io_match_three_backends`
  对 plain struct 的 `size_of()` + i64 字段读/写做三端直接断言，不再只靠 class 混合用例间接覆盖。
- **状态**：已修复，独立提交。

---

## ISSUE-22：继承不支持 `super` / 被覆盖父实现不可达（有意收窄）

- **影响**：用户类单继承后，子类同名方法覆盖父类方法；本轮不提供 `super.method(self)`、
  `Parent::method(self)` 或其他形式调用被覆盖的父实现。覆盖后父实现在该调用点不可达。
- **边界**：方法查找是编译期静态解析（接收者声明类型 → 父链逐层向上），无 vtable、
  无运行时分派、无多继承；`default` 构造函数不参与覆盖，也不继承。
- **理由**：本轮只推广既有 `: Error` 父链机制，不引入运行时类型信息或双分派；
  完整口径见 `INHERITANCE_DESIGN.md` §2/§6。用户级继承类型间仍禁止隐式上下转型。
- **状态**：开放（有意收窄）。如需调用父实现，须另立特性并重新拍板。

---

## ISSUE-23：自创标量 ⑥ 隐式转换声明表未实施 ✅ 已修复

- **影响**：自创标量之间可按声明的直接边隐式升位；标量与内建整型之间仍不允许隐式混合，
  跨 signed/unsigned 边界必须显式 `as`，内建类型之间的红线不变。
- **复现方式**：声明 `type U12 = scalar(bits: 12, signed: false, implicit_to: [U16]);` 后，
  `default(P, 4095u12)` 可命中 `default(U16)` 并生成 IR `CastOp::ScalarToScalar`；
  `let a: U12 = 1u12; print(a + 1);` 仍编译错；`implicit_to: [U12]` / 重复目标 / 跨符号 / 非更宽目标编译错。
- **状态/目标版本**：**已修复**。规则见 `docs/CUSTOM_SCALAR_DECISIONS.md` 第 1c 项细则：
  声明式 `implicit_to`、同符号窄→宽、不链式、歧义候选清单、三端对拍口径。
  实现微调：parser 产出带 `implicit: true` 的 AST Cast 供解释器与 IR 同源执行，IR 校验直接边并登记
  `ScalarToScalar` 与 32/64 物理类型，三后端不自行推断；dispatch 简化为精确匹配 > 直接边两层。
  验收见 `custom_scalar_implicit_cast_smoke.rs` 与 IR 单测 `implicit_scalar_edge_lowers_cross_boundary_cast`。

## ISSUE-24：fuel 仅 wasm/.injx 后端提供（后端能力差异）

- **影响**：`.injx` 包由 wasmtime fuel 在 `INJEX_FUEL` 预算耗尽时以 `Trap::OutOfFuel` 终止；
  解释器与原生 exe/elf/macho 没有 fuel 计数或 watchdog，死循环会一直运行。
- **复现方式**：`INJEX_FUEL=1000 injex-runtime loop.injx` 输出 `Uncaught OutOfFuel` 并退出码 1；
  `injex run loop.ix` 与原生产物不会因 fuel 终止。
- **状态/目标版本**：开放（按拍板的能力差异）。解释器 fuel 与原生 watchdog 的触发条件仍为
  "CLI 提供 exe 运行入口时"。wasmtime 51.0.1 使用 `Store::set_fuel`；`OutOfFuel` 当前不是可 catch 的
  Injex 异常，深递归栈溢出也不在 fuel 覆盖范围。

---

## ISSUE-25：`Vec.get/set` 的 i64 下标导致原生后端非法 IR ✅ 已修复

- **影响**：`let xs: Vec<i64> = [7i64]; xs.get(0i64)` 在解释器里能读出 `7`，但原生后端把 `i64` 下标直接与
  `i32` 的 `len` 比较，LLVM 模块校验报 `Both operands to ICmp instruction are not of the same type`
  （`icmp sge i64 0, i32 %vec_len`）。
- **复现方式**：`injex build test.ix -m exe`，其中 `test.ix` 使用 `0i64` 作为 `Vec.get` 下标。
- **状态/目标版本**：**已修复**。IR lowering 的 `coerce_vec_index` 覆盖 `__vec_get` / `__vec_set` 两条下标路径
  （语言无独立迭代下标路径）；`i64` / `u8` 等非 `i32` 下标在 `run` 类型检查与 `build` IR lowering 阶段统一报
  `Vec 下标必须是 i32，发现 i64；元素类型与下标类型无关`（`u8` 同理），诊断不含 `LLVM 模块校验失败`，
  也不再夹带手工修正建议（建议类输出归入 ISSUE-26）。
  三端正常 `i32` 下标行为不变：裸整数字面量默认 `i32`、`len()` 返回 `i32`、修正版全 `i32` 求和程序输出 `10`；
  越界仍抛可 catch 的 `InvalidArgument`。

---

## ISSUE-26：诊断修正建议机制缺失（与 ISSUE-12 合并排期）

> 状态：**开放 / 诊断机制债务**。与 ISSUE-12 合并排期，不单独立项实施。

- **影响**：当前诊断把错误事实和修正建议拼成一段纯文本，缺少结构化字段；调用方无法稳定按错误码匹配，
  也无法按 span 做编辑器跳转或区分“事实主文”与“可选建议”。同类建议散落在各处：
  - 重载候选列表（`default` 构造重载零匹配 / 多匹配时的候选签名）；
  - 覆盖签名差异提示（方法覆盖与 `default` 继承校验）；
  - 父类构造不参与匹配提示；
  - Vec 下标修正建议（ISSUE-25 后已从 IR 文案移除，归入本项排期）。
- **当前行为**：IR 错误已收敛为只保留事实与语义说明（如
  `Vec 下标必须是 i32，发现 i64；元素类型与下标类型无关`）；其他建议类文本仍以主文形式出现，
  不提供结构化 suggestion。
- **复现方式**：触发上述任一诊断，观察 stderr 中事实与建议混排，且没有错误码 / span / suggestion 结构。
- **后续方向**：与 ISSUE-12 合并排期，统一诊断机制至少包含错误码（稳定可匹配）、span（行 / 列 / 文件）
  与 suggestion（可选修正建议，与事实主文分离）。实施时逐项收编重载候选列表、覆盖签名差异提示、
  父类构造不参与匹配提示与下标修正建议；在此之前新诊断只写事实，不新增手工建议文案。

---

## ISSUE-27：解释器不支持 i64 算术 ✅ 已修复

- **影响**：`let a: i64 = 10i64; let b: i64 = 3i64; print(a + b);` 在解释器报
  `'+' 不支持 i64 与 i64`，`- * / %` 与 `< > <= >=` 同样缺 I64 分支；IR 还把 i64 算术结果错标为 `I32`，
  wasm 整数路径硬编码 `i32.*` 指令，导致三端无法同源。
- **复现方式**：`injex run` 含 i64 算术的程序；原生/WASM 构建也会因 IR 结果类型错标而失败或打印错误。
- **状态/目标版本**：**已修复**。解释器 `apply_binop` / `int_op` / 比较 / 一元 neg 补齐 I64 分支；
  IR `lower_binop` 为 i64 运算登记 `IrType::I64`（比较为 `Bool`），wasm 按 `operand_ty` 分派 `i64.*`；
  native 发射层宽度无关，无需改动。i64 与 i32 混合仍明确拒绝（事实诊断，不含手工建议）。
- **验收**：`crates/injex-cli/tests/i64_smoke.rs` 三端逐字节对拍覆盖四则、取模、比较、neg、
  超过 2^32 的打印与全 i64 求和程序输出 `10`；混合负例断言 `i64 不做隐式转换`。

---

## ISSUE-28：ext 系列库仅承诺单后端（有意收窄）

- **影响**：`ext/windows/winapi` 只承诺 Windows native exe 实际调用 Win32；解释器、WASM 与非 Windows native
  走警告 + 撤载常量路径，不提供等价平台 API。
- **复现方式**：`print(ffi_winapi_available());` 在 Windows native exe 输出 `true`，
  其余端输出 `false` 并在 stderr 输出 `injex: 警告: ...`。
- **状态/目标版本**：**开放（有意收窄）**。首个 ext 库已按 `docs/EXT_LIBRARIES.md` 的单后端承诺与库内自撤纪律落地；
  `winapi_smoke.rs` 对拍的是撤载行为，不是 Windows 调用本身。
- **后续挂账**：通用 `extern` / 动态加载 / call conv；`Bool`/`Str` 直接作为 Win32 ABI 类型；
  ext 库自带函数体（`.ixlib` 格式 v2）；macOS/Linux 对标平台 API 库。

## ISSUE-29：函数值/闭包传参未支持（窗口第二期入场券）

- **影响**：无法把 Injex 函数作为值传给外部 API，`lpfnWndProc` 回调不可表达。
- **状态/目标版本**：**已修复**。顶层 `fn` 可作为裸 C 函数指针传给 `extern fn` 的 `fn(...) -> T` 形参或
  `#[repr(C)]` 字段，签名不匹配给 IR 中文诊断；`winapi_callback_smoke.rs` 验证 WndProc 回调通路。带捕获闭包另挂 ISSUE-33。

## ISSUE-30：C ABI 结构体布局未支持（窗口第二期入场券）

- **影响**：`WNDCLASS` 等 Win32 结构体无法按值传给外部 API；当前 struct 是 Injex 规范槽位，不等于 C 物理布局。
- **状态/目标版本**：**已修复**。最小实现为 `#[repr(C)]`：声明顺序、自然对齐、尾部补齐，采用 MSVC x64 C 规则；
  未标注 `repr(C)` 的 struct 禁止传 extern。IR 单测覆盖尾部 padding 2 例与嵌套 struct 2 例。显式 `align(N)` 另挂 ISSUE-32。

## ISSUE-31：宽字符/W 系列 API 与编码转换未支持

- **影响**：`MessageBoxW` 等宽字符 API 与 UTF-8/UTF-16 编码转换不可表达。
- **状态/目标版本**：**已修复**。方案为 `L"..."` 编译期 UTF-16LE 字面量 + 代理对校验；`fastwinapi` 提供
  `utf8_to_utf16le` / `utf16le_to_utf8` 与 W 系列 API。A 系列保留，WinApi 推荐 W 系列。

## ISSUE-32：extern 回调生命周期与 trampoline 所有权 ✅ 已修复

- **影响**：extern 回调指针的存活期与宿主线程/trampoline 所有权需要定死规则，避免悬垂回调。
- **状态/目标版本**：**已修复**。规则：顶层无捕获 `fn` 的静态函数地址，trampoline 存活期 = 宿主模块存活期；
  IR 阶段编译期检查 extern 回调形参必须是顶层 `fn`，否则报中文诊断。详见 `FFI.md` 第 6.1 节。
  （注：早期登记为“显式 `align(N)` 属性未支持”，本轮按三账语义订正为回调生命周期边界；显式 `align(N)` 仍不做，保持挂账。）

## ISSUE-33：带捕获的闭包传 FFI 未支持 ✅ 已修复

- **影响**：带捕获的闭包无法转为裸 C 函数指针。
- **状态/目标版本**：**已修复（最小面）**。拍板不支持真捕获闭包直接过 C ABI；改用无捕获顶层 `fn` +
  显式 `user_data` 上下文指针通路，复用函数值与 `IndirectCall`。详见 `FFI.md` 第 6.2 节。

## ISSUE-34：Injex 内部函数值一等公民未支持 ✅ 已修复

- **影响**：函数值不能作为普通 `let`/返回值/内部函数参数互传、存表。
- **状态/目标版本**：**已修复（纯语言层）**。支持 `fn(...) -> T` 类型标注、`Vec<fn>`、按索引取出与
  `IndirectCall`；不进入 DLL 导出表，不改变 C ABI 签名。详见 `FFI.md` 第 6.3 节。

## ISSUE-35：绑定生成器（从 C 头生成 `extern fn` 声明）✅ 已修复

- **影响**：从头文件生成 `extern fn` / `#[repr(C)] struct` / `const` 声明的绑定工具未支持。
- **状态/目标版本**：**已修复（最小面）**。`injex bindgen header.h -o lib.ix` 解析手写最小 C 头
  （extern 函数声明、基本类型、`#define` 整数常量、可映射 struct），命名直通 C 原名，输出 `.ix` 源码库；
  条件编译 / 函数式宏 / C++ / 复杂声明逐条中文诊断。详见 `BINDGEN.md`。

## ISSUE-36：DLL 热卸载 / 资源 DLL ✅ 已拆账（DllMain 子账关闭）

- **影响**：动态库仅支持最小 `#[export] pub fn` + `--dll` 产物；热卸载/重载、资源 DLL 未支持。
- **状态/目标版本**：**开放（剩余范围）**。DllMain 子账已关闭：`#[export] pub fn DllMain(i64,u32,i64)->i32`
  可替换库内默认返回 TRUE 入口，签名校验 + 依赖面仅 `KERNEL32.dll`，见 `BACKEND.md` 第 5 节与
  `examples/32_inject.ix`。热卸载/重载、资源 DLL 继续挂账。

## ISSUE-37：bindgen 扩展（typedef 链 / enum / 函数指针 typedef / 位域诊断）✅ 已修复

- **影响**：最小面之外的高价值 C 构造（typedef 链、enum 整数常量、函数指针 typedef）未支持。
- **状态/目标版本**：**已修复（本批增量关闭）**。typedef 链展开、enum → `.ix const`、
  函数指针 typedef → `type Name = fn(...) -> T;`（语言层补别名支持）、位域中文诊断「位域请手写声明」。
  详见 `BINDGEN.md` 第 5 节。

## ISSUE-39：bindgen 完整 C 预处理器 / C++ / 自动语义化命名 / 复杂声明

- **影响**：条件编译、函数式宏展开、C++ 类/模板/命名空间、函数指针字段、union、位域、
  变长参数、自动语义化命名均不支持，逐条中文诊断。
- **状态/目标版本**：**开放**（长线挂账）。已支持项见 `BINDGEN.md`。

## ISSUE-38：嵌套递归依赖 / 中央仓库 / 语义化版本约束求解 / 预编译分发

- **影响**：包管理最小面只做一层依赖、本地包目录 + 路径依赖、精确版本锁定、`.ix` 源码库分发。
- **状态/目标版本**：**开放**（挂账⑤关闭后的新边界，详见 `PACKAGE.md`）。

## 备注

- ISSUE-1 ~ ISSUE-5、ISSUE-9 均已修复；ISSUE-6 的节 1 决策（方案 a）已确认并关闭，宏导出实现与完整 `.ixlib` 库系统仍待实施。
- ISSUE-23 已修复：⑥ 隐式转换表落地（含 parser/IR 决策点微调）；ISSUE-24 仍为有意收窄，fuel 仅 wasm 后端提供。
- ISSUE-25 已修复：Vec `get/set` 两条下标路径均在 IR 前置检查；非法下标不再生成非法 LLVM IR，修正版全 `i32` 求和三端输出 `10`。
- ISSUE-26 开放：诊断修正建议机制缺失，与 ISSUE-12 合并排期；新诊断只写事实，建议类输出由未来的错误码 + span + suggestion 机制统一收编。
- ISSUE-27 已修复：解释器 i64 算术与 IR/wasm 分派补齐，全 i64 求和三端输出 `10`。
- 修复均有解释器、WASM（`-m pkg`）与原生（`-m elf/exe`）三路径一致性验收；CI 已为五项修复新增步骤。
- 本阶段验收后端含 ELF 与 EXE；`-m macho` 与 macOS symbiosis 已在 macOS 阶段实现，
  详见 `docs/BUILD_MACOS.md` 与 `docs/SYMBIOSIS.md`。
- macOS 的 `inject::library` 因 SIP 限制不实现且无计划支持，返回 `UnsupportedPlatform`；此为平台能力边界，
  不计入缺陷清单。其余宿主 API 已真实实现；`task_for_pid` 要求 root，非 root attach 返回
  `PermissionDenied`（含 `requires root`），这是系统安全边界，不计入缺陷。
- ISSUE-7（CI macOS 沙箱 runner 进程不可见）是**运行环境限制，不是 Injex 缺陷**；
  `list` 成功路径在真实 Mac 上仍全量验证，云沙箱 runner 上按证据条件跳过并保留其余断言。
- `.ixlib` 库系统等尚未实现的能力见 [`PROGRESS.md`](PROGRESS.md) 的后续阶段。
