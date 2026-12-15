# Injex 开发进度

本文件按里程碑记录进度。未经用户确认，不跳阶段、不擅自更改架构决策。

## 自定义类型 + 运算符重载（第一版）状态小结（截至 2026-12-14）

- **范围**：按确认骨架严格执行——`struct` 声明（命名字段 + 类型标注）、`impl` 方法 / `self`、
  白名单方法形式运算符重载、仅显式转换、规范布局 + `size_of()` 三后端一致。
  范围外：泛型 / trait / 隐式转换 / 镜像 fallback / 自由函数运算符 / `#[repr]` / 字段偏移暴露 / 所有权。
- **先对比后确认**：编码前产出 a（IR 自由函数脱糖 vs 原生 method 节点）、b（槽位向量 vs 哈希表）
  两份方案；用户确认 **a1 自由函数脱糖 + b1 槽位向量**，并复用现有 `struct`、不引入 `type`。
- **实现**：
  - `injex-parser`：白名单 `add/sub/mul/div/eq/lt/gt/neg/index` 在归一化阶段脱糖为
    `mangle_method` 自由函数调用；仅左侧 dispatch，`1 + p` 报“请写 p + 1”，不暴露内部名。
  - `injex-ir`：抽出 `canonical_layout`（指针槽 4 字节、`i64` 8 字节对齐、末尾对齐到 8），
    字段偏移与 `size_of` 共享唯一规范；新增 `size_of(Type)` 语法并贯通三后端。
  - `injex-interp`：`Value::Struct` 从 `HashMap` 改为按声明顺序的槽位向量，字段名经 struct 定义映射索引。
- **现存 bug 修复**：`size_of` 修复前 IR/wasm 得 8、原生物理得 16（`struct S { p: string, x: i32 }`）；
  现统一返回规范逻辑大小 8。**决定：逻辑大小 ≠ 原生物理大小**（字段偏移不暴露，差异不可观测）。
- **挂账**：FFI / C 互操作章节出现时，逻辑布局须升格为物理布局（布局规范 v2，重审 4 字节指针槽）；
  `class` 若引入引用语义可能与 `struct` 分化，本节不处理（当前二者完全等价，文档已标注同义词）。
- **验收**：`custom_types_smoke.rs`（9 运算符正例三后端 + 9 条错误文案 + 白名单外不映射 + 嵌套槽位）、
  `sizeof_smoke.rs`（三后端 `size_of` 一致）；全量 `cargo test --workspace` 与 clippy `-D warnings` 全绿。

### 优化数据：HashMap → 槽位向量的字段访问收益（截至 2026-12-15）

- **夹具**：`tests/bench/struct_fields.ix`——8 字段 struct，循环 100 万次，每次 8 次字段读 + 1 次字段写，
  字段访问为热点；只用 v0.3 既有语法，故可在改造前后两版跑同一份源码。
- **A/B 方法**：临时 worktree 检出改造前 `9805b01`（`Value::Struct(String, HashMap<String, Value>)`）与
  当前槽位版（`Vec<Value>` + 字段名→索引）各自编译 CLI，同一机器、debug 构建、各跑 3 次取中位。
- **结果**（Windows x86_64，执行耗时）：

| 值表示 | 3 次耗时 | 中位 | 相对 |
| --- | --- | ---: | ---: |
| HashMap（改造前） | 12.077 / 12.085 / 12.038s | 12.077s | 基线 |
| 槽位向量（当前） | 8.604 / 8.478 / 8.593s | 8.593s | **1.41×**（耗时 ↓28.9%） |

- 两版输出一致（`500035500000`）；收益来自消除字段访问的字符串哈希与 `HashMap` 查找，改为
  声明顺序索引 + 槽位下标。数据供后续优化章节引用。

## 库系统节 1 状态小结（截至 2026-12-13）

- **范围**：仅 ISSUE-6 的宏导出决策（节 1），不实现任何 `.ixlib` 功能。
- **决策（用户已确认）**：方案 a——宏随 `.ixlib` 导出，消费者 `use` 后调用点展开，分两期。
  **强制架构约束**：宏只能消费者侧展开，严禁库侧预展开、严禁为产物存类型（ISSUE-4）。
  限定名 `库名::宏名` 从第一期支持；首期仅五类片段、`$()*` 重复、嵌套调用，不做递归/嵌套重复模板。
- **已知代价**：库宏变更使所有消费者缓存失效；库系统节 5 须设计“库宏 hash”纳入缓存键。
- **产物**：`docs/LIB_DESIGN.md` 决策定稿；`tests/lib_macro_export.ix` 为最小可执行验收锚点（不可运行占位）。
  `KNOWN_ISSUES.md` ISSUE-6 同步为“决策已定、实现待节 2-6”。
- **下一步**：逐个出 Prompt 实施库系统节 2（`.ixlib` 格式）→ 节 3/4（use 装载、宏表注册与展开）→ 节 5（缓存）。
  每节独立 commit `v0.5-lib: sN ...`，全量测试 + clippy 全绿后再 push。

## 库系统节 5 状态小结（截至 2026-12-14）

- **范围**：全局 `.ixlib` 缓存写入与失效；不改节 3 的装载优先级（`--lib-path` > 当前目录 > 缓存）。
- **策略**：编码前产出内容 hash vs mtime 对比，采纳内容 hash（FNV-1a 64）；mtime 的同秒修改漏判不可接受。
- **实现**：
  - `injex-codegen/src/cache.rs`：`CacheRecord`（`source_hash` / `built_at` / `injex_version` /
    `ixlib_format_version` / `source_path`）+ `inspect` 新鲜度判定（全程不抛错）+ `write_cache` 原子写
    （临时文件 + `rename`，record 为提交点）。目录版本取 `.ixlib` 格式版本 `0.1`。
  - `injex-codegen/src/library.rs`：缓存候选只纳入通过新鲜度校验的目录，损坏 / 过期静默跳过；
    新增 `has_pre_cache_candidate` 供 CLI 判断是否允许重建。
  - `injex-cli/src/main.rs`：`build --lib` 同步写缓存（失败只告警）；`use` 装载前若无更高优先级候选
    且缓存失效，则从记录源路径重建覆盖，仍走原装载顺序。
- **验收**：`crates/injex-cli/tests/lib_cache_smoke.rs` 四项端到端（复用免重建 / 源码变更重建 /
  损坏自愈 / `--lib-path` 压过缓存）；codegen 单测覆盖编译器升级失效与临时文件无残留。
  `cargo test --workspace` 全绿，`cargo clippy --workspace --all-targets -- -D warnings` 零告警。
- **挂账不变**：macos-intel CI 留待最终发版阶段验证，与本节正交。

## 解释器默认静态类型检查状态小结（截至 2026-12-14）

- **范围**：仅 `injex run`；`build` / `check` 语义不变。
- **实现**：`injex-cli/src/main.rs` 新增 `static_typecheck()`，在 parse 之后、解释执行之前复用
  `ir::lower_program`，只取诊断、丢弃 IR 产物，错误归类为 `类型检查错误` 并保留宏调用链；
  新增全局 `--no-typecheck` 跳过该步，恢复旧解释器的动态行为。
- **验收**：`crates/injex-cli/tests/typecheck_smoke.rs` 用“把 string 赋给 i32 变量”钉住默认报错与
  逃生口正常输出。全量 `cargo test --workspace` 96 passed、clippy `-D warnings` 零告警。
- **开销**：静态检查是一次性启动成本；在 `tests/hello.ix` 上 20 次运行对照约 +4ms/次。
- **基准**：新增 `tests/bench/throughput.ix`（1000 万次整数累加）。Windows x86_64 debug CLI 实测：
  `-m exe` 编译 0.254s、执行 0.039s（约 2.56 亿次/秒）；`-m pkg` 编译 0.064s、执行 0.070s
  （约 1.43 亿次/秒）；解释器 11.95s（约 84 万次/秒）。三种模式输出均为 `10000000`。

## 库系统节 3 状态小结（截至 2026-12-13）

- **范围**：`use` 装载与库符号表（方案 c）；不实现 IR 跨库符号链接（节 4 剩余）与缓存写入（节 5）。
- **实现**：
  - `injex-codegen/src/library.rs`：`load_library` / `LibraryRegistry` / `LibraryLoadError` /
    `LoadOptions`。搜索优先级 `--lib-path` > 当前源文件目录 > `~/.injex/cache/<name>-*/`；
    全局缓存只读、缺失/为空静默跳过；未找到错误列出全部搜索路径。
  - 版本不兼容错误带双方版本号（库版本 vs `IXLIB_FORMAT_VERSION`）；符号冲突：本地优先遮蔽库符号
    不报错、两库同名导出报 `SymbolConflict`（节 4 链接语义预演，单测钉住）。
  - `injex-parser`：`scan_use_modules`（parse 前扫顶层 use）+ `parse_program_with_macros`
    （库宏以限定名注入 defs、本地宏覆盖），保证展开在消费者侧调用点、类型由上下文推断。
  - `injex-cli`：全局 `--lib-path`（多次）/ `-v,--verbose`；verbose 日志打印到 **stderr**
    （库名 + 版本 + 来源路径），不污染 `run` 的 stdout。
- **验收夹具**：`tests/lib_macro_export.ix` 解除占位；`crates/injex-cli/tests/lib_export_smoke.rs`
  用节 2 的 `build_library` 构造 `mylib.ixlib`（不手改二进制），真实 CLI 端到端断言 stdout `1\n42`
  + stderr verbose 日志。`cargo test --workspace` 自动覆盖。
- **文档**：`LIB_DESIGN.md` 追加节 3 落地对照；`KNOWN_ISSUES.md` ISSUE-6 同步。
- **下一步**：节 4（IR 跨库符号链接与“调用点 + 库内规则位置”双定位）→ 节 5（全局缓存写入与失效）。

## 库系统节 2 状态小结（截至 2026-12-13）

- **范围**：仅 `.ixlib` 文件格式（物理容器与序列化），不装载 `use`、不预展开宏、不实现链接与缓存。
- **实现**：`crates/injex-codegen/src/ixlib.rs` 提供 `build_library` / `read_library` / `write_library`：
  - ZIP 容器 = `manifest.toml`（宏模型 / 限定名导出表 / 宏表 hash / 权限）+ `macros.bin`（原始 token 流，
    codec 1 小端，`TokenKind::code()` 稳定编码 1..=58）+ `sources.toml`（`FileId -> 源路径`）。
  - `injex-lexer` 新增 `TokenKind::code/from_code` 稳定数值编码。
  - 强制约束：限定名前缀校验、`none` 与宏表非空互斥、hash 不一致拒绝加载、宏产物零类型信息。
- **文档**：`INJX_FORMAT.md` 新增 Foreign libraries 章节；`LIB_DESIGN.md` 第 3 节追加 F1-F10 节 2 落地对照；
  `KNOWN_ISSUES.md` ISSUE-6 同步。
- **验收**：`ixlib` 模块 8 个单测（含往返 token 流/位置/hash、hash 篡改拒绝、限定名与宏模型校验）全绿。
- **下一步**：节 3（`use` 装载与库符号表）→ 节 4（消费者侧宏表注册与调用点展开，启用验收锚点）→ 节 5（缓存）。

## macOS 阶段节 2 状态小结（截至 2026-12-13）

- **范围**：真实系统调用（root 路径已获用户确认）。不引入 Apple Silicon 专属优化、不做
  codesign / 公证、不实现 macOS `inject::library`、不开始 `.ixlib` / ISSUE-6 / ISSUE-7。
- **分层**：`injex-std` 新增 `backend/platform/{linux,windows,macos,unsupported}.rs`；
  系统调用只落在这里，`lib.rs` 保持「权限 → 句柄 → 委派」，`h.stat()` 的 `/proc` 硬编码
  从解释器 / runtime 迁出。IR 与解释器无平台条件。
- **macOS 实现**：libproc 枚举与 `proc_pidinfo` 状态；`posix_spawn`；`task_for_pid` +
  `mach_vm_read_overwrite` 读；`mach_vm_region` → `mach_vm_protect` → `mach_vm_write` →
  恢复保护写；非 root attach 返回 `PermissionDenied`（`requires root`）；
  `inject::library` 保持 SIP `UnsupportedPlatform`。
- **CI**：移除一次性 `macos-probe` job；两个 macOS job 新增权限拒绝 / 非 root root-required /
  SIP 边界 / root 全链路 / Mach 真实读取验收，并保留 Mach-O 与三后端护栏。
- **文档**：新增 `docs/SYMBIOSIS.md`，更新 README 矩阵与 macOS 构建、语言、概览、已知问题文档。
- **验证与推送**：本地 `cargo test --workspace`、`cargo clippy --workspace -- -D warnings`、
  YAML 解析、`git diff --check` 通过；CI 结果待推送后确认（链接在提交后补记）。

## macOS 阶段节 2 前置：task_for_pid 可行性实测（截至 2026-12-13）

- 探针：`tests/macos/task_for_pid_probe.c`；CI job `macos-probe` 在 `macos-latest`（arm64）与
  `macos-15-intel`（x86_64）各跑一次，分别以普通用户和 `sudo` 执行。
  CI 记录： https://github.com/feng-kc/injex-beta/actions/runs/49084311106
- **普通用户（两架构一致）**：`PLAIN` / `SUSPENDED` / `TRACED` 三种 spawn 方式的 `task_for_pid`
  均返回 `kr=5 ((os/kern) failure)`。即使子进程用 `PT_TRACE_ME` 建立 trace 关系，也拿不到 task port，
  故非 root 读取自 spawn 子进程内存**不可行**。
- **sudo（两架构一致）**：`PLAIN` 与 `SUSPENDED` 的 `task_for_pid kr=0`、`mach_vm_region kr=0`、
  `mach_vm_read_overwrite kr=0, bytes=16`，即 root 路径可完整读取子进程内存；`TRACED` 的
  `task_for_pid kr=0` 但后续 region 查询未继续（子进程停在 exec 的 SIGTRAP）。
- **结论与影响**：节 2 原始验收口径「非提权读自己 spawn 的子进程」与 GitHub macOS runner 实际环境不符；
  可行域是 root（runner 提供免密 sudo）+ 非 hardened 目标。未提权的任意进程 attach 应返回
  `PermissionDenied`（message 含 "requires root"）。用户已选择 `root 路径实施（推荐）`；
  一次性 `macos-probe` job 在结论落地后移除，结论保留于本节和 `docs/SYMBIOSIS.md`。

## macOS 阶段节 1 状态小结（截至 2026-12-13）

- **范围**：CI 层 macOS 验证 + `-m macho` 产物可运行 + symbiosis 友好错误路径；节 2 的真实系统调用
  尚未实施，需先给 `task_for_pid` 可行性结论并获确认。
- **代码**：`CodegenTarget::MachO` / `BuildMode::MachO`；triple 与 CPU 由 `std::env::consts::ARCH`
  决定；`build.rs` 在 macOS 链接 `libLLVM.dylib`；新增内置异常 `UnsupportedPlatform`（追加在 prelude
  末尾，runtime ID 9，既有异常 ID 不变），macOS 未实现 API 不再静默返回空值。
- **CI / 发布**：`ci.yml` 新增 `macos`（ARM64）与 `macos-intel`（x86_64，用 `macos-15-intel`；原 `macos-13`
  已于 2025-12-04 退役）job；`release.yml` 保留 linux，
  补 windows 与两个 macOS 平台附件。
- **本地验证**：`cargo check --workspace` / `cargo clippy --workspace -- -D warnings` / YAML 解析 /
  `git diff --check` 通过；`UnsupportedPlatform` 的 IR ID 与 runtime ID 一致（解释器与 WASM 均输出
  `id-check`）。本机未安装 macOS target 且非 macOS 主机，Mach-O 链接与两个 macOS job 只能在 push 后由
  CI 验证，验收报告需附 CI 链接。
- **文档**：README 平台矩阵、`docs/BUILD_MACOS.md`、`CHANGELOG.md`、`LANGUAGE.md`、`OVERVIEW.md`、
  `KNOWN_ISSUES.md` 已更新。明确不做：`inject::library` 的 macOS 实现、Apple Silicon 专属优化、
  codesign / 公证、`.ixlib` / ISSUE-6 / ISSUE-7。

## v0.4 清债阶段状态小结（截至 2026-12-13）

- **范围**：仅清偿 ISSUE-4（宏 Vec 类型推断）与 ISSUE-5（原生后端异常）；验收后端只含 ELF 与 EXE，
  `-m macho` 留待后续 macOS 阶段。不涉及 `.ixlib`、ISSUE-6 或新语法/API。
- **提交**：`e03b800`（issue-4）、`23610bd`（issue-5 主体）、`2861f19`（issue-5 的 MSVC stderr 链接修复）。
  两个议题各自独立提交；尚未推送。
- **ISSUE-4 验收**
  - 改动：`crates/injex-ir/src/lib.rs`、`tests/macros_vec_infer.ix`、`.github/workflows/ci.yml`。
  - 命令与结果：`cargo test -p injex-ir` 3 passed（含两个新单测）；`injex run tests/macros_vec_infer.ix`
    与 `injex build tests/macros_vec_infer.ix -m pkg -o /tmp/m.injx && injex-runtime /tmp/m.injx`
    输出同为 `3 / 1 / 4 / 2 / 20 / 1 / 42`。
  - 无上下文空 Vec 必须失败且消息含「宏展开」「无法推断」「宏调用链: 5:19」，不 panic；CI 已断言。
- **ISSUE-5 验收**
  - 改动：`crates/injex-codegen/src/lib.rs`、`.github/workflows/ci.yml`、`tests/exceptions_native.ix`、
    `tests/bench/exception_baseline.ix`、`tests/bench/exception_hotpath.ix`。
  - 实现说明：IR 已用错误槽 + `IsError`/`CondBr` 显式化异常传播，后端以 LLVM 全局槽与条件分支落地所选的
    全局状态/跳转方案，不使用 libc `setjmp/longjmp` 栈展开。
  - ELF（Linux Debian 12 x86_64，`gcc -no-pie`）：`exceptions_basic` / `exceptions_crosslib` 退出 0、stdout
    与解释器/WASM 一致；`exceptions_uncaught` 退出 1、stderr `Uncaught Fatal: uncaught-boom`；
    `sym_denied` 权限消息一致；`exceptions_native.ix` 三后端 stdout 一致。
  - EXE（本机 Windows + LLVM 19.1.7 + MSVC）：`exceptions_native.ix` 与解释器逐行一致（仅 CRT 文本模式
    CRLF/LF 差异，CI 已按行归一化比较）；`exceptions_uncaught.ix` 退出 1、stderr 一致。期间修复 UCRT
    不导出 `stderr` 导致的 `LNK2019`（EXE 改调 `__acrt_iob_func(2)`）。
  - 微基准：`exception_baseline.ix` 中位数 `0.029s`，`exception_hotpath.ix` 中位数 `0.030s`，差约 3.4%，
    低于 5% 回归阈值；两者输出均为 `4000000`。
- **全量验证**：`cargo test --workspace`、`cargo clippy --workspace -- -D warnings`、`git diff --check`
  与 CI YAML 解析均通过（jobs 含 `native-exe`）。
- **仍开放**：ISSUE-6 宏导出/跨库共享与 `.ixlib` 库系统；`-m macho`（后续 macOS 阶段）。

## v0.5 当前状态小结（截至 2026-12-13）

- **版本**：v0.5「L1 转译器 + `injex check`」实现完成（待提交/CI）。
- **`injex check`（已完成并验证）**：只做词法、语法、静态语义校验，不执行、不生成产物。
  - [x] `Command::Check` + `check_file()`，复用 `Lexer` + `IxParser.parse_program()`。
  - [x] 验证：`check tests/hello.ix` 通过（exit 0）；`check tests/exception_err_throw_i32.ix` 报
    `语法错误: throw 需要 Error 或其子类，发现 i32`（exit 1）。
- **`injex-transpile`（v0.5 阶段 X，已完成）**：
  - [x] 新 crate `injex-transpile`；统一 `TransNode`/`Position`/`BinaryOp`/`Param` 中间表示；
    `lib.rs` 提供 `transpile_source` / `transpile_file` / `transpile_dir`。
  - [x] C 前端：手写词法 + 递归下降，覆盖函数/变量/if/while/for（`i++`）/return/printf/#define/类型映射；
    浮点字面量、float/double、指针、不支持的格式符等输出 TODO，不硬错误、不静默丢弃。
  - [x] Python 前端：缩进块解析，覆盖 def/return/if-elif-else/while/for range/print/f-string/list/类型推断；
    重复赋值用 `Assign` 不重复 `let`；class/import/try/lambda 等输出 TODO。
  - [x] `emit` 降级为 4 空格缩进 `.ix`；`print(...)` 空格连接多参数（对齐 Python `print`）。
  - [x] `report.rs` 生成 `report.md`：逐文件成功/TODO/放弃统计 + TODO 明细（行号 + 原代码）。
  - [x] CLI `injex transpile <file> -o <out.ix> [--lang]` 与目录批量 `--lang c|python`；统一错误格式。
  - [x] 测试：C、Python 各 4 个 fixture（3 正常 + 1 TODO）；转译后 `injex check` 全通过、
    `injex run` 输出与 `tests/transpile/expected/*.txt` 完全一致；报告 TODO 统计正确（C 合计 TODO=2，
    Python 合计 TODO=3）。
  - [x] CI 新增独立 `transpile` job：构建 CLI、批量转译、逐文件 check/run/diff、报告 grep 断言。
  - [x] 文档：新增唯一权威映射表 `TRANSPILE.md` 与根目录 `README.md`，更新 `OVERVIEW.md`。
- **明确不做**：L2/L3 语法、struct/类映射、C++/Java/JS、转译后自动编译运行；`.ixlib` 未开始。
- **验证**：`cargo check --workspace` 通过；C/Python fixture 端到端 check/run/diff 全部通过；报告统计断言通过。

## v0.4 当前状态小结（截至 2026-12-13）

- **版本**：v0.4 阶段 3「权限类化 + 模块自定义权限/异常类」实现完成（待提交/CI）；已推送基线 `9e7e32c`。
- **阶段 0（已验证）**：已知缺陷清偿 + `class` 关键字。三项指定缺陷全部修复：
  - [x] A1 `print(i64)` 不截断：IR/LLVM `printf("%lld")`/WASM 逐位输出，回归 `tests/print_i64.ix`。
  - [x] A2 WASM `Vec.push` 扩容：倍增分配 + `memory.copy` + 更新 `{ptr,len,cap}`，回归 `tests/vec_grow.ix`。
  - [x] A3 原生后端 struct/Vec：x86_64 独立字段布局 + `malloc`/`memcpy` + 16 字节 Vec 描述符；
    回归 `struct_basic` / `struct_methods` / `vec_basic` / `vec_grow` / `class_interop` 五个 ELF 用例。
  - `class X { ... }` 与 `struct X { ... }` 完全等价，当前不引入引用语义差异。
- **阶段 1（本轮完成）**：异常类 + `throw/catch`。
  - [x] prelude 预置 `Error` 与 6 个内置异常类，用户不可重定义；`class E : Error` 单继承，
    `message` 平铺，保持 Copy struct 语义与 `impl` 可用。
  - [x] `throw` / `try` / `catch`：静态类型校验、throw 后不可达警告、按书写顺序匹配、`Error` 兜底、
    捕获值副本；嵌套 try 未匹配异常逐级回退。
  - [x] WASM 错误槽 + 异常函数状态机发射器；runtime/CLI 未捕获异常统一输出
    `Uncaught <类型名>: <message>` 并以退出码 1 结束。
  - [x] 宿主 API 错误映射为内置异常，权限检查仍先于系统调用；`sym_denied.ix` 迁为异常断言。
  - [x] 回归：`exceptions_basic`（解释器和 WASM stdout 一致）、`exceptions_uncaught`（stderr/退出码一致）、
    两个异常编译期错误 fixture；既有 struct/class/Vec/symbiosis 用例无回归。
- **阶段 2（本轮完成）**：声明宏。
  - [x] `macro_rules!` 顶层定义、宏名唯一、五类片段（`expr/ident/literal/ty/stmt`）、
    `$($x),*` 重复、嵌套宏调用、按书写顺序匹配。
  - [x] 展开发生在 AST 生成后、继承/校验/归一化之前；宏定义不进入最终 AST，
    IR/解释器/WASM/codegen 逻辑零改动。
  - [x] 递归深度上限 64；未定义宏/无匹配规则/超限/展开后类型错误均带 `宏调用链` 编译期诊断。
  - [x] 回归：`macros_basic` 解释器与 WASM 输出一致；四个宏错误 fixture 覆盖诊断路径。
- **阶段 3（本轮实现）**：权限类化 + 模块自定义权限/异常类。
  - [x] `PermissionClass` / `PermissionSet` 改为类身份 + 授权集合；`grant` / `grant_extra` 是唯一写入口，
    旧三布尔权限通过 `from_flags` / `allows` 兼容，行为不变。
  - [x] CLI `--allow` 兼容旧名并支持 `<库名>.<权限名>`；manifest 写出并解析 `[permissions].extra`；
    runtime 未授权/拼错/未导出的 `extra` 均拒绝运行并指出限定名。
  - [x] 顶层 `permission NetProxy { }` 语法；重名与内置名重定义编译期拒绝；不支持继承、组合、参数。
  - [x] 库 manifest `[permissions].defined` + `[exports].permissions` 子集校验；runtime 从
    `.injx` 包内 `lib/*/manifest.toml` 填充权限注册表。
  - [x] 跨库异常类以静态链接模拟验证：`class ProxyError : Error` 库侧抛出、使用者按具体类或 `Error`
    捕获；解释器与 WASM 输出一致，异常不参与权限。
  - [x] 安全自查：新增 `SECURITY.md` 记录全部授权入口与“无隐式授权”结论；ISSUE-6 的 `.ixlib`
    宏方案 a/b 已挂为库系统开场决策项，本阶段未开始 `.ixlib`。
- **验证**：`cargo test --workspace` 通过；`cargo clippy --workspace -- -D warnings` 零 warning；
  CI YAML 语法校验通过；阶段 0 的 Linux 实机 ELF 验证保持有效记录。
- **仍开放**：ISSUE-6 宏导出/跨库共享与完整 `.ixlib` 库系统（编译/`use`/链接/缓存）尚未开始；
  ISSUE-4、ISSUE-5 已在清债阶段修复（见上方「v0.4 清债阶段状态小结」）。
- **文档**：架构/能力矩阵 [`OVERVIEW.md`](OVERVIEW.md)、语法 [`LANGUAGE.md`](LANGUAGE.md)、
  包格式与内存 ABI [`INJX_FORMAT.md`](INJX_FORMAT.md)、安全模型 [`SECURITY.md`](SECURITY.md)、
  缺陷状态 [`KNOWN_ISSUES.md`](KNOWN_ISSUES.md)。

## v0.3 历史状态小结（截至 2026-12-13）

- v0.3 已交付 struct / u8、impl 方法与 self、Vec\<T\> / i64、symbiosis 结构化 API；
  解释器与 WASM（`-m pkg`）双路径一致，权限默认全部拒绝。
- 提交 `856ccdd` 的 4 个 CI job（build / native-backends / symbiosis / wasm-backend）全部 success；
  期间修复了 struct 名冲突、Linux `Vec<Process>` 类型校验与 symbiosis 验收 5 的 `--allow` 缺失三项问题。

## 阶段 0：项目骨架（已完成）

- [x] 建立 workspace 结构（7 个 crate）
- [x] `injex-cli` 使用 clap 实现 `injex build <file> -m <elf|exe|pkg>` 与 `injex run <file>`
- [x] `-m elf/exe/pkg` 返回 "not implemented" 占位
- [x] `injex run` 返回占位提示（解释器在阶段 1 实现）
- [x] `injex-runtime` 二进制占位
- [x] 文档骨架：`LANGUAGE.md`、`INJX_FORMAT.md`
- [x] `cargo build` 成功并展示 `injex --help` 实际输出
- 环境备注：Windows 上使用 MSVC 工具链（`stable-x86_64-pc-windows-msvc`），需 VS Build Tools（C++ 生成工具）。GNU 工具链因 rust-std 安装异常已弃用。

## 阶段 1：词法 + 语法 + 树遍历解释器（已完成）

- [x] `injex-lexer`：Token 类型、行列位置、行注释、字符串转义、词法错误
- [x] `injex-parser`：AST 定义、递归下降解析、运算符优先级、语法错误带行列号
- [x] `injex-interp`：新建独立 crate，树遍历解释器，支持 v0.1 全部要素
  - 变量、函数、参数与返回值、`if/else`、`while`、`print`、全部运算符
  - `use symbiosis;` 语法层接受、运行时忽略（按确认方案）
  - 赋值 `=` 作为低优先级表达式实现，使 `while` 循环可用
- [x] CLI `injex run` 接入解释器；`injex build` 仍为占位
- [x] 统一错误格式 `文件:行:列: 类别: 描述`（词法/语法/运行时）
- [x] 端到端测试：`injex run tests/hello.ix` 输出 `big` 与 `45`（预期一致）
- [x] `cargo build`、`cargo test`（8 个单元测试全部通过）、`cargo clippy --all-targets`（零 warning）

## 阶段 2：IR + LLVM 原生后端（已完成，含 Linux ELF 实机验证）

- [x] `injex-ir`：IxIR SSA 风格 IR（虚拟寄存器 + 基本块 + 显式分支），AST→IR lowering
  - 局部变量用 Alloca/Load/Store；`if/else`、`while` 降级为多基本块 + CondBr/Br
  - `print(...)` 降级为类型分派的辅助函数调用
- [x] `injex-codegen`：IR→LLVM IR（inkwell 0.11 / LLVM 19）
  - LLVM 模块校验通过；生成打印辅助函数（基于 libc printf）
  - `main` 特殊处理为 `i32 ()` 返回 0，进程退出码正确
  - `-m exe`：LLVM 生成 obj → clang 链接为 PE，端到端通过
- [x] CLI `injex build <file> -m elf|exe [-o OUT]` 接入完整流程
- [x] `cargo build`、`cargo test`（9 个单元测试通过）、`cargo clippy --all-targets`（零 warning）
- [x] 端到端：`injex build tests/hello.ix -m exe -o tests/hello_built.exe` 后运行输出 `big`/`45`，退出码 0

### 环境备注（方案 A：LLVM 手动链接）
- winget 的 LLVM 19 不含 `llvm-config.exe`（Windows 预编译包通病），llvm-sys 无法自动发现
- 采用 `llvm19-1-no-llvm-linking` feature + `build.rs` 手动链接 `LLVM-C.lib`（DLL 导入库）
- `src/stubs.rs` 为空实现若干 `LLVM_InitializeAll/Native*` 符号（DLL 未导出，codegen 不调用，仅满足链接）
- 链接需 LLVM bin 在 PATH（供 clang 与 LLVM-C.dll）
- `-m elf`：Windows 上能生成合法 ELF 目标文件，但因缺 Linux CRT/sysroot 无法在本机链接，给出清晰指引（目标文件已保留，可传 Linux 链接）
- **Linux ELF 实机验证已完成**（2026-12-12）：挂机宝 Debian 12 x86_64（SSH 211.101.234.22:23814）
  - Windows 生成的 `hello_elf.o`（ELF 64-bit LSB relocatable, x86-64）上传后，Linux 上 `gcc -no-pie` 链接成功
  - 运行输出 `big` / `45`，退出码 0，与解释器/WASM/exe 后端完全一致
  - 据此改进 `link_executable`：Elf 目标在 Linux 主机上自动选 clang→gcc→cc 并加 `-no-pie`；Windows 主机上明确提示无法链接 ELF
  - 回归验证：`cargo build/test/clippy --workspace` 全通过，`-m exe` 仍输出 `big`/`45`

## 阶段 3：WASM 后端 + `.injx` 包（已完成）

- [x] `injex-codegen/src/wasm.rs`：IxIR → wasm32-wasi 二进制
  - 虚拟寄存器/局部变量槽映射为 WASM local；函数签名按参数个数与返回类型生成
  - 基本块模式识别重建结构化控制流：`if`（菱形 CondBr）、`while`（回边 Br）
  - `print` 经 WASI `fd_write` 实现：整数循环逐位转换（支持负数与 i32::MIN），字符串从数据段读长度，bool 输出 `true`/`false`
  - wasm-encoder 0.263 适配：`TypeSection::ty().function()`、`MemArg{target,ordering}`、section 顺序（Code 在 Data 前）、导出 `memory`（WASI 必需）
- [x] `injex-codegen/src/pkg.rs`：`.injx` = ZIP(`manifest.toml` + `code/main.wasm`)，符合 INJX_FORMAT.md（[injex]/[package]/[permissions] 段，权限默认全 false），手写 TOML 免依赖
- [x] `injex-runtime`：wasmtime 51 + WASI preview1，读包→提取→实例化→调用 `entry`（默认 `main`）
- [x] CLI `injex build <file> -m pkg [-o OUT]` 接入；入口优先 `main`，否则首个函数
- [x] `cargo build`、`cargo test`（全 workspace 通过）、`cargo clippy --workspace`（零 warning）
- [x] 端到端：`injex build tests/hello.ix -m pkg` → `injex-runtime hello.injx` 输出 `big`/`45`，与解释器一致
- [x] 端到端：while 循环/算术/逻辑非/字符串/负数打印，`injex run` 与 `.injx` 运行时输出逐行一致

## 阶段 4：标准库 symbiosis 模块（已完成，CI 全绿）

- [x] `injex-std`：API 签名冻结
  - `host::list() -> string`、`host::attach(pid) -> i32`、`mem::read(handle,addr,len) -> string`
  - 统一错误类别 `Error::PermissionDenied`（消息指明缺失哪个 permission 字段），禁止裸 panic
  - 占位 API `mem::write` / `inject::library` / `net::request`：权限检查通过但返回 `NotImplemented`
  - 权限映射表一次定型：`process_read`→list/attach/read，`inject`→write/library，`network`→request
  - `mem::read(addr=0)` 约定读取目标进程 `/proc/<pid>/stat`（便于无地址信息测试）
- [x] 语法层支持 `a::b()` 路径调用（lexer `::` + parser 拼接名称）
- [x] 解释器 `Interpreter::with_permissions(program, PermissionSet)`；CLI `run --allow <perm>`（process-read/inject/network）
- [x] IR lowering 识别 symbiosis 签名表；WASM 后端把 6 个 host 函数作为 import（统一 (a,b,c,d)->i32 ABI，字符串结果写 HOST_STR_SLOT）
- [x] runtime 注册 6 个 host 函数，权限来自 manifest `[permissions]`，错误经 wasmtime trap 传递（含 PermissionDenied 消息）
- [x] CLI `build -m pkg --allow <perm>` 把权限写入 manifest.toml
- [x] `.cargo/config.toml` 跨平台：Windows 产物走 D 盘，CI 用 `CARGO_TARGET_DIR=target` 覆盖
- [x] GitHub Actions CI（`.github/workflows/ci.yml`，ubuntu-24.04）：build/test/clippy + 原生 ELF 端到端 + WASM 端到端 + symbiosis 四项验收
  - 期间修复：apt.llvm.org 无 26.04 仓库→固定 24.04；llvm.sh 的 LD_LIBRARY_PATH 空段→覆盖；Windows target-dir 误入 Linux→CI 覆盖；WASM host 调用补参溢出破坏栈→精确补 4 个
  - **全部 4 个 job success**：build / native-backends / wasm-backend / symbiosis
  - 验收 1：process_read=false 时解释器与 WASM 均报 PermissionDenied（含 process_read 字段）
  - 验收 2：process_read=true 时 list→attach(1)→read 输出真实进程列表、句柄与 PID1 stat 的 hex
  - 验收 3：解释器与 WASM 行为一致（结构性比对，进程列表因运行时不同不逐字节比较）
- [x] 仓库已推送至 https://github.com/feng-kc/injex-beta （main 分支）

## 阶段 9：v0.3 阶段三 — Vec/i64 + symbiosis 结构化重构（已完成）

- [x] i64：字面量 `0i64`、上下文推断、IR I64、WASM i64 指令（含内存索引 8 字节元素）
- [x] Vec\<T\>：字面量 `[...]`、len/get/push/set、引用语义；WASM 堆描述符 `{ptr,len,cap}` + bump 分配器
- [x] 预置 struct `Process`/`Handle`；Handle 不透明（字面量编译期拒绝）
- [x] symbiosis 结构化 API（breaking）：`host::list()->Vec<Process>`、`host::attach(i64)->Handle`、
  `h.stat/read/write`、`host::spawn`、`inject::library(Handle,path)`；旧 API 无兼容层
- [x] WASM host ABI 重写：结构化结果槽（Process/Handle/Vec 布局）+ i64 参数类型
- [x] `tests/symbiosis_typed.ix`、`vec_basic.ix`、`handle_err_literal.ix`；sym_denied/granted 迁移
- [x] 解释器与 WASM 输出一致；`cargo test` 27 通过、clippy 零 warning
- [x] 提交 `cbb6910` 并推送
- [x] CI 失败修复（提交 `d9f0c9b` / `856ccdd`）：详见顶部「v0.3 当前状态小结」

## 阶段 8：v0.3 阶段二 — impl 方法与 self（已完成）

- [x] lexer/parser：`impl` 关键字、ImplBlock AST、无类型 `self` 参数、`.method(...)` 表达式
- [x] 语义校验：impl 绑定已定义 struct、方法重名、self 规则、方法存在性、`::` 与 `.` 误用（带行列号）
- [x] 调用归一化：方法/关联函数改写为修饰名普通 `Call`，self 作为首参；优先级：impl 方法 > 宿主 API
- [x] IR / 解释器：impl 方法注册为普通函数（修饰名 + SelfType 解析）；其余层零改动
- [x] 测试：`tests/struct_methods.ix` 解释器与 WASM 输出一致（5/5/6/7/14）；3 个错误 fixture；CI 验收
- [x] `cargo build --workspace`、单测、`cargo clippy -- -D warnings` 全通过
- [ ] 提交与推送；后续阶段（Vec\<T\> / 与 symbiosis 对接）

## 阶段 7：v0.3 阶段一 — struct 定义与构造（已完成）

- [x] lexer：`struct` / `u8` 关键字、`Nu8` 字面量、`.` 字段访问符号
- [x] parser：StructDef / StructLiteral / FieldAccess AST；编译期校验（重名/重复字段/未知类型/递归）带行列号
- [x] IR：IrType::U8 / IrType::Struct + StructNew / FieldLoad / FieldStore / StructCopy / Cast 指令；struct 布局注册表
- [x] 解释器：Value::U8 / Value::Struct；Copy 语义（深拷贝）；字段读写与 u8 显式转换
- [x] WASM codegen：线性内存 bump 分配器（64 KiB），FieldAccess 为 load offset，memory.copy 深拷贝
- [x] LLVM 原生后端：u8 支持；struct 指令给出清晰错误（引导 -m pkg）
- [x] 测试：`tests/struct_basic.ix` 解释器与 `-m pkg` 输出完全一致；3 个编译期错误 fixture；CI 验收
- [x] `cargo build --workspace`、24 个单测、`cargo clippy -- -D warnings` 全通过
- [ ] 提交与推送；后续阶段（方法 / Vec / 与 symbiosis 对接）

## 阶段 6：symbiosis 真实实现（已完成）

- [x] 四个占位 API 全部实现：`host::spawn`（启动进程返回句柄）、`inject::library`（Windows LoadLibraryW 注入）、
  `mem::write`（Linux /proc、Windows WriteProcessMemory）、`net::request`（HTTP GET + chunked 解码）
- [x] 跨 6 层更新签名：std / IR / interp / wasm codegen / runtime / 示例；权限门控保持默认拒绝
- [x] 本机验证：无权限全部 PermissionDenied；`--allow inject` 真实启动 PowerShell 并尝试注入（缺 DLL 时正确报错）；
  `net::request` 在解释器与 WASM 双路径均返回干净响应体
- [x] `cargo test --workspace`（19 个测试）与 `cargo clippy --workspace -- -D warnings` 全通过
- [x] 提交 `037fd3b` 并推送；Windows 二进制与文档/示例压缩包已更新到 beta release
- [ ] Linux 二进制正在 CI 重建（workflow 48975478414，commit 037fd3b），完成后自动上传

## 阶段 5：打磨（已完成）

- [x] `.injx` 包 OS 限制：`TargetOs` 类型（injex-std）集中解析/显示/匹配，manifest 增加 `[target] os` 段；
  CLI `build -m pkg --target-os <any|windows|linux|macos>`；runtime 实例化前校验，不匹配报错拒绝运行
- [x] `host::spawn(path)` 占位 API（inject 权限门控），供 Windows PowerShell 示例表达调用意图
- [x] `examples/` 10 个示例脚本（含 Windows 启动并注入 PowerShell 演示）；全部经解释器验证
- [x] CI 增加 OS 限制正向/反向验收步骤
- [x] beta release 已上传：`v0.2.0-beta.1`（prerelease），附语法文档 + 示例压缩包
- [x] 本机全量 `cargo test` 通过（18 个单元测试）；端到端验证 pkg OS 限制与示例运行
- [x] 本机 `cargo clippy --workspace -- -D warnings` 零 warning；示例 05/07 改为扁平 if 以兼容 WASM 后端

## 后续阶段（未开始）

### `.ixlib` 库系统（下一阶段）

- [x] 节 1：ISSUE-6 宏导出决策（方案 a，消费者侧展开）——已确认并关闭，见顶部状态小结与 `LIB_DESIGN.md`
- [x] 节 4：`injex build --lib` 产出 `.ixlib`（`tests/libsrc/mylib.ix` 为库源真相来源；宏原始 token 流，不预展开；
  `--mode` 仅在非 `--lib` 时必填）
- [x] 节 4：错误双定位（`SourcePos` 文件维度 + 全局表重映射；展开期“库内规则位置” + IR 期“宏调用链 + 库内规则位置”）
- [x] 节 4：跨库符号链接（方案 A）——`库名::符号` 解析校验、真实函数调用明确报“不含可执行代码”、同名冲突报错含
  双方库名/路径/位置 + `lib::name` 消歧、local-wins 只进 verbose 日志、限制名前缀防篡改复核
- [x] CI 回归修复（ISSUE-8）：节 3 `use` 真实装载误把内置 `symbiosis` 当外部库（tests/hello.ix 连带
  native-backends/wasm-backend/macos 判红）；CLI 豁免内置模块 + 单测/端到端回归；apt/Homebrew LLVM 安装加 3 次重试
- [x] 节 3：`use` 真实装载语义（`--lib-path` > 当前目录 > 只读全局缓存）+ 库宏注入 + 端到端夹具解除占位
- [x] 全局缓存 `~/.injex/cache/<name>-<version>/` 的写入与失效（节 5；内容 hash + 原子写 + 容错自愈）
- [ ] 严格逐参数 / 返回值的 `[exports]` 签名校验
- [ ] Injex ABI 校验 + 权限联合校验（库 manifest `[exports]` 签名）
- [x] 节 2：`.ixlib` 格式层（`injex-codegen::ixlib`）与 `docs/INJX_FORMAT.md` Foreign libraries 章节——已实现；`build --lib` CLI 待节 3/4
- [ ] 明确：`.ixlib` 是编译产物容器，内部 wasm 可由第三方语言生成
