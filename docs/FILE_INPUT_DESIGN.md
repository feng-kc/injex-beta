# Injex `file/input` 语义设计文档（wasm 边界 · 方案对比 · 已归档：defer）

> 状态：**已拍板 defer，本文当前版本归档**。用户于拍板中选定第 7 节方向一（defer），
> 本轮不引入 file/input，也不改任何 parser / IR / 后端 / runtime 代码。
> 将来解除 defer 时另起实施任务，按第 6 节清单推进；届时本文作为决策依据保留，
> 实施设计另起新文档。第 7.1 节记录 defer 决策与三个前置条件。
> 输入：对现有代码的全量只读核对（第 0 节逐条带 `路径:行号` 证据）。
> 关联：权限单一权威层（`SECURITY.md`、`OVERVIEW.md` §权限）、symbiosis 宿主 API（`SYMBIOSIS.md`）、
> 模块系统双层名字机制（`MODULE_SYSTEM_DESIGN.md` §0.1）、内置模块 `BUILTIN_MODULES`（`LIB_DESIGN.md` §12）。

## 0. 基线事实（逐条已验证，设计必须遵守）

| # | 事实 | 证据 |
| --- | --- | --- |
| 1 | 语言当前**不存在**任何 file / input / 读文件 / 读 stdin 的内置函数或 symbiosis API。IR `Call` 分派只认 `print` / `__vec_*` / `u8_to_i32`·`i32_to_u8` / `symbiosis_signature` 命中项，其余报"调用未定义的函数" | `crates/injex-ir/src/lib.rs:1406-1442` |
| 2 | 词法关键字表无 `input`/`file`/`read`/`open`/`stdin`；`BUILTIN_MODULES = ["symbiosis", "std"]`，`std` 当前**无额外 API** | `crates/injex-lexer/src/lib.rs:706-723`；`crates/injex-ir/src/lib.rs:1655`、`:1652` |
| 3 | 唯一的 "read" 是 `h.read()` / `mem::read()`，读的是**目标进程内存**（`/proc/<pid>/mem` / Mach `vm_read`），不是文件系统 | `crates/injex-parser/src/lib.rs:2032-2039`；`docs/SYMBIOSIS.md:24,36-43` |
| 4 | 8 个 symbiosis API 全表：`host::list` / `host::attach` / `host::spawn` / `__handle_read` / `__handle_write` / `__handle_stat` / `inject::library` / `net::request`——无一涉及文件或 stdin | `crates/injex-ir/src/lib.rs:1684-1711`；`crates/injex-std/src/lib.rs:241-250` |
| 5 | wasm 后端用 `wasm-encoder` + `InstructionSink` 写 section；import 段共 **1 个 WASI `fd_write`（stdout）+ 8 个 `symbiosis` 宿主导入**，类型段/索引常量已成型（`INJEX_FUNC_BASE = 9`） | `crates/injex-codegen/src/wasm.rs:12-16,25-49,113-154` |
| 6 | **全仓只有 `fd_write` 一处 WASI 导入，没有任何 `fd_read`、`path_open` 等导入**。`print` 走 `fd_write` + iovec（`IOV_BASE=24576`） | `crates/injex-codegen/src/wasm.rs:1184-1202`；模块头注释 `:1-8` |
| 7 | runtime 侧 WASI 上下文字段 `inherit_stdio()` **已继承宿主 stdin**，但 wasm 模块没有导入路径可达它——stdin 在宿主可用≠模块可读 | `crates/injex-runtime/src/main.rs:97-126` |
| 8 | symbiosis 结果通过线性内存**固定槽**回传（codegen/runtime 共享隐式 ABI：`HOST_READ_VEC=196000`、`HOST_STR_SLOT=40960`、`STR_SLOT=128`，错误槽区 `300000+`，`MEMORY_PAGES=5`） | `crates/injex-codegen/src/wasm.rs:41-85` |
| 9 | 原生 exe/elf 后端的 symbiosis **全部是 stub、默认拒绝**（"原生后端没有宿主实现，默认全部拒绝——写 PermissionDenied 错误槽并返回零值"）。原生后端当前的设计定位就是**无宿主实现** | `crates/injex-codegen/src/lib.rs:314-369`；`docs/SECURITY.md:15-16` |
| 10 | CLI `run` 只走解释器；`-m pkg` 产 `.injx`（ZIP = `manifest.toml` + `code/main.wasm`），由 `injex-runtime`（wasmtime）执行；**无任何网页 / HTML / JS 嵌入逻辑** | `crates/injex-cli/src/main.rs:653-707,929-944`；`crates/injex-codegen/src/pkg.rs:1-20` |
| 11 | **三后端行为一致是 CI 硬约束**（`native-backends` / `wasm-backend` / `macos` 三路端到端）；异常不能跨 WASM 边界，错误须走错误槽 / 可 catch 异常 | `docs/OVERVIEW.md:47,151-152`；`docs/KNOWN_ISSUES.md:4`；`.github/workflows/ci.yml:64,640` |
| 12 | docs 下**没有**任何 file/input/stdin 决策；**全仓 `defer` 关键字 0 命中**，既非语言特性也非已有文档术语 | docs/ 与 crates/ 全量 grep |
| 13 | 新增一个宿主 API 的既有经验面是**约 6 层同步**：`injex-std` → `injex-ir`（签名 + 命名空间）→ `injex-interp` → `injex-codegen/wasm.rs` → `injex-codegen/lib.rs`（原生 stub）→ `injex-runtime`（host 注册） | `docs/PROGRESS.md:397`；`crates/injex-codegen/src/wasm.rs:25-69,113-154` |
| 14 | 内置 API 走**源码名 → IR 名**双层机制（`mem::read` → `__handle_read`）；诊断一律显示源码名。新增 file/input API 若走此通道须同样登记 | `docs/MODULE_SYSTEM_DESIGN.md:26-41`；`crates/injex-ir/src/lib.rs:1670` |

## 1. 问题定义与候选方向

用户诉求：把 `file`（文件读写）与 `input`（标准输入）能力引入 Injex。核心矛盾是——**wasm 后端（`.injx` 包 / 网页分发场景）运行在沙箱中，天然没有文件系统访问**。据此有两个候选方向：

- **方案 A：`file/input` 只在 exe / interpreter 后端提供**，wasm 后端明确"不支持"并给清晰错误。
- **方案 B：`defer`**——本轮完全不引入 `file/input`，整体推迟到未来统一设计后再做。

> 术语说明：本文的 `defer` 指"整个 file/input 特性的推迟"，不是 wasm 专属的局部延迟；
> 当前语言与文档均无 `defer` 关键字，故不会与语法层混淆（事实 12）。

## 2. 方案 A：`file/input` only exe / interpreter

### 2.1 语义

- 解释器（`injex run`）：用 Rust 侧 `std::fs` / `std::io::stdin` 实现，权限检查先于实际 I/O。
- 原生 exe/elf（`injex build -m elf/exe`）：需生成宿主读写调用，**打破当前"原生后端无宿主实现"的设计定位**（事实 9）——这是本方案最大的净新增成本。
- wasm（`-m pkg`）：不提供 file/input 导入。用户程序若调用，得到**确定性错误**（编译期诊断或运行期可 catch 异常），错误文案引导到 interp/exe，例如：
  `injex: 错误: file::read 在 wasm 包模式下不支持；请使用 injex run 或 -m elf/exe`。措辞沿用 ISSUE-1 的"后端能力不足"先例（`docs/KNOWN_ISSUES.md:28-36`）。

### 2.2 API 草案（挂在已登记的 `std` 内置模块下）

与刚完成的 `std` 内置模块（`LIB_DESIGN.md` §12）对齐，候选形态：

```
std::read_file(path: string) -> string      // 源码名；IR 名如 __file_read
std::write_file(path: string, data: string) -> bool
std::input() -> string                       // 读一行 stdin
```

须走 symbiosis 双层名字通道（事实 14）：登记源码名到 `BUILTIN_API_NAMESPACES`，IR 签名到 `symbiosis_signature`，诊断只显示源码名。权限类建议新增 `FileRead` / `FileWrite` / `Input`（或复用既有类），并入 `API_PERMISSIONS` 与 manifest `--allow`。

### 2.3 接触面（按事实 13 的 6 层）

| 层 | 改动 |
| --- | --- |
| `injex-std` | 新增权限类 + `API_PERMISSIONS` 条目 + `is_symbiosis_api`/`permission_for` + 平台后端实现（`backend/mod.rs::sys` 分派，Linux/Windows/macOS/unsupported） |
| `injex-ir` | `symbiosis_signature` 加签名；`BUILTIN_API_NAMESPACES` 加源码前缀 |
| `injex-interp` | `call_symbiosis` 加分支；用 `std::fs`/stdin 实现；错误转可 catch 异常 |
| `injex-codegen/wasm.rs` | **不改**（明确拒绝即可）；若将来解除拒绝，需加 fd_read/path_open 导入 + 结果槽 + 编码分支 |
| `injex-codegen/lib.rs` | 原生 stub 从"全部拒绝"改为对 file/input 生成真实宿主调用（打破既有无宿主定位） |
| `injex-runtime` | wasm host 侧无需注册（因不支持）；若解除则需 `register_symbiosis` 新函数 |

另需：CLI `--allow` / manifest `[permissions]`、三后端错误一致性测试、双层名字诊断、CI 夹具。

### 2.4 优点 / 代价

- 优点：满足本地文件与输入场景；wasm 保持沙箱纯净、攻击面不扩大；`std` 模块获得首个真实 API。
- 代价：① 三后端能力不对称，需新定义"后端能力表 + 统一错误语义"（事实 11 的一致性约束被打破，需显式管理）；② 原生 exe 部分是净新增宿主实现且需重新论证跨平台静态可执行文件如何安全做文件 I/O；③ 6 层同步 + 权限模型扩展 + 文档/CI，回归面大。

## 3. 方案 B：`defer`（整体推迟）

### 3.1 语义

- 本轮不改任何语言/后端代码，不引入 file/input 关键字或 API；仅在本文登记设计约束与候选方案。
- 待将来有明确需求、且"权限模型 + 三后端一致性 + 双层名字 + wasm 沙箱边界"四项统一设计就绪后，再一次性落地（避免本轮做出会被未来推翻的局部决定）。
- 若拍板 defer，建议在 `KNOWN_ISSUES.md` 新增一条开放项（指向本文），与本轮"只出文档"的约束一致——**本轮不实际修改该文件**。

### 3.2 优点 / 代价

- 优点：零实现成本、零回归风险；不破坏三后端一致性（事实 11）；wasm 沙箱边界保持清晰；与项目既有挂账惯例（`ISSUE-6` 等）一致；避免在"原生 exe 是否应有宿主能力"尚未定型时做出错误投资。
- 代价：所有后端短期内都没有 file/input；需要本地文件/stdin 交互的程序无法用 Injex 表达（只能用 symbiosis 现有 8 个 API 或外部脚本配合）。

## 4. 对比表

| 维度 | A. file/input only exe/interpreter | B. defer |
| --- | --- | --- |
| 语言面改动 | 新增 std API + 权限类 + 6 层同步 | 无 |
| 三后端一致性 | **被打破**，需定义能力表与统一错误语义 | 保持（事实 11） |
| wasm 沙箱 | 保持纯净（明确拒绝）；若将来解除需扩导入面 | 保持纯净 |
| 原生 exe | **净新增宿主实现**，打破"无宿主实现"定位（事实 9） | 不动 |
| 工作量 / 回归面 | 大（6 层 + 权限 + CI + 文档） | 零 |
| 用户需求满足 | 本地场景可用；wasm 场景明确不可用 | 短期全部不可用 |
| 决策可逆性 | 低：一旦定义 API/权限/错误语义，未来难改 | 高：未来可一次性做对 |
| 与现有挂账惯例契合 | 低 | 高（`ISSUE-6` 先例） |

## 5. 推荐 + 理由

**推荐方案 B（defer）**，理由基于事实而非偏好：

1. **前提不成立**：事实 1/2/9 表明连 exe 都还没有任何 file/input 宿主实现——"only exe/interpreter 支持"不是放开一个既有能力，而是净新增两处实现（interp + exe）并打破原生后端"无宿主实现"的定位。在需求尚未落到具体程序时先行投资，方向风险高。
2. **一致性代价实打实**：三后端行为一致是 CI 硬约束（事实 11），方案 A 主动引入能力不对称，必须配套一整套"后端能力表 + 错误语义 + 引导文案"才能不破坏验收，这部分设计本身尚未拍板。
3. **wasm 边界值得单独设计**：stdin 可通过 WASI `fd_read` 捷径（runtime 已 `inherit_stdio`，事实 7），但会绕过 symbiosis 声明式权限模型；文件读写则需 `path_open` 等，显著扩大沙箱面。这两条路线的取舍应在解除 defer 时专项决策，不宜夹带在"file/input 首次引入"里仓促决定。
4. **可逆性**：defer 保留全部选择权；方案 A 一旦定 API/权限/双层名字，未来修正成本远高于现在等待。

**若用户确认需求已经明确、坚持要 file/input 落地**，则退而取方案 A，但建议收窄为"**interpreter only**"起步（exe 部分待"原生后端是否引入宿主能力"专项拍板后再补），并在 wasm 上给确定性可 catch 错误——这样既满足本地场景，又不提前透支 exe 的设计定位。此收窄仍是方案 A 的子集，不引入第三候选。

## 6. 若采纳 A / 解除 defer 时的实施清单（仅清单，本轮不实施）

1. 权限：定义 `FileRead`/`FileWrite`/`Input` 类，接入 `API_PERMISSIONS`、`PermissionSet`、manifest `[permissions]`、CLI `--allow`。
2. API 与命名：`std::read_file`/`std::write_file`/`std::input`（源码名）+ `__file_*`（IR 名），登记 `BUILTIN_API_NAMESPACES` 与 `symbiosis_signature`，诊断只显示源码名（事实 14）。
3. 解释器：`call_symbiosis` 分支 + `std::fs`/stdin + 权限检查先于 I/O + 错误转可 catch 异常。
4. 原生 exe（若纳入）：`define_symbiosis_stubs` 由"全拒绝"改为对 file/input 生成真实宿主调用；重新论证静态可执行文件的 I/O 安全边界。
5. wasm：先明确拒绝（编译期诊断 + 文案）；如解除，加 `fd_read`/`path_open` 导入、结果槽地址（避开 `MEMORY_PAGES` 与错误槽区，事实 8）、`encode_symbiosis_call` 分支、runtime `register_symbiosis` 函数。
6. 验收：三后端错误一致性测试、`--allow` 授权/拒绝测试、双层名字诊断测试、CI 夹具；文档同步 `LANGUAGE.md` / `SYMBIOSIS.md` / `SECURITY.md` / `OVERVIEW.md`。

## 7. 拍板结论

- [x] **方向一：defer** —— 用户拍板采纳。本轮不引入 file/input，仅保留本文；将来统一设计后一次性落地。
- [ ] 方向二：file/input only exe/interpreter —— 未采纳。

### 7.1 defer 决策记录（用户拍板）

- **决定**：本轮不引入 file/input，read/file 移入"待 FILE_INPUT 大立项"队列（任务 #181，
  pending），注明三个前置条件。
- **三个前置条件**（每个都是独立设计章节，须分别拍板后才解除 defer）：
  1. **权限模型**：FileRead / FileWrite / Input 权限类，接入 `API_PERMISSIONS`、manifest
     `[permissions]`、CLI `--allow`。
  2. **三后端一致性**：方向二会造成"interpreter 能读文件、wasm 报错"的后端分叉，
     违反三后端逐字节一致铁律；须先定义后端能力表与统一错误语义。
  3. **wasm 沙箱边界**：stdin 可走 WASI `fd_read`（runtime 已 `inherit_stdio`），文件读写需
     `path_open` 等导入，显著扩大沙箱面；须专项决策，不夹带在首次引入里。
- **不阻塞说明**：`filetypes` 只等字符串 API（`STRING_API_DESIGN.md`），与本 defer 无关；
  defer 不阻塞任何当前活动项。
- **归档口径**：本文当前版本按 defer 决策归档，作为将来立项的依据；实施设计另起新文档。
  本文范围内的任何代码改动均不属于本文件，拍板后另起实施任务与 commit。
