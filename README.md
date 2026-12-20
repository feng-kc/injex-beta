# Injex

Injex 是一门静态类型、表达式导向的语言（源文件 `.ix`），语法风格介于 Rust 与 Python 之间。
它带有一个多后端编译器：树遍历解释器、LLVM 原生可执行文件、以及基于 wasmtime 的 WASM 包；
三条路径共享同一套 IR 语义，行为保证一致。自 v0.5 起，还可将受限的 C / Python 子集转译为 Injex 源码。

- 语言语法：[`docs/LANGUAGE.md`](docs/LANGUAGE.md)
- 设计与架构：[`docs/OVERVIEW.md`](docs/OVERVIEW.md)
- 转译器映射表：[`docs/TRANSPILE.md`](docs/TRANSPILE.md)
- 包格式：[`docs/INJX_FORMAT.md`](docs/INJX_FORMAT.md)
- 安全模型：[`docs/SECURITY.md`](docs/SECURITY.md)
- macOS 本地构建：[`docs/BUILD_MACOS.md`](docs/BUILD_MACOS.md)
- 已知限制：[`docs/KNOWN_ISSUES.md`](docs/KNOWN_ISSUES.md)
- 版本历史：[`CHANGELOG.md`](CHANGELOG.md)

## 特性

- 基础类型 `i32` / `u8` / `i64` / `bool` / `string` / `Vec<T>`，以及 `struct` / `class` 与 `impl` 方法
- 异常类与 `throw` / `catch`（解释器与 WASM 一致）
- 纯编译期声明宏（parser 产出 AST 后展开，后端零改动）
- symbiosis 权限系统：宿主 API 默认全部拒绝，按类显式授权
- 四个执行后端：`injex run`（解释器）、`-m elf`/`-m exe`/`-m macho`（LLVM 原生）、`-m pkg`（WASM 包）
- `injex run` 默认先做静态类型检查（与 `build` 共用 IR lowering）；逃生口 `injex run file.ix --no-typecheck`
- `injex check`：只做词法、语法与 parser 静态校验，不执行、不生成产物、不跑 IR lowering；
  需要 IR 类型检查请用 `injex run`（默认开启）或 `injex build`
- `injex transpile`：将受限 C / Python L1 子集转为 `.ix`，不可转译语法输出 TODO 并计入报告

## 平台支持矩阵

| 能力 | Windows x86_64 | Linux x86_64 | macOS ARM64 / x86_64 |
| --- | --- | --- | --- |
| 编译器 / 解释器 | ✅ | ✅ | ✅ |
| `-m pkg`（WASM 包） | ✅ | ✅ | ✅ |
| LLVM 原生 | `-m exe` ✅ | `-m elf` ✅ | `-m macho` ✅ |
| `host::list` 枚举进程 | ✅ | ✅ | ✅ 真实 Mac；容器/沙箱 runner 可能返回受限列表¹ |
| `host::attach` / `h.stat` / `mem::read` / `mem::write` | ✅ | ✅ | ✅ 内存读写需 root（`task_for_pid`） |
| `net::request` | ✅ | ✅ | ✅ |
| `inject::library` | ✅ | ❌ 未实现 | ❌ SIP 限制，无计划支持 |

> ¹ `host::list` 依赖 OS 进程可见性。容器化/沙箱环境（如部分云 CI 的 macOS runner）里
> PID 1 是受限 init、`proc_pidinfo` 无法枚举到普通子进程，`list()` 可能返回空或受限列表。
> 这是**环境限制，不是 Injex 缺陷**：权限门控、空列表行为、spawn、`PermissionDenied` 语义
> 与 SIP 边界在任何环境都照常验证；"枚举到子进程的成功路径"仅在本地真实 Mac 上做全量断言。
> 详见 [`docs/SYMBIOSIS.md`](docs/SYMBIOSIS.md) 与
> [`docs/KNOWN_ISSUES.md`](docs/KNOWN_ISSUES.md) 的 macOS runner 条目。

macOS 上原生后端需要 `brew install llvm@19`（CLI 动态链接 libLLVM）；本地步骤见
[`docs/BUILD_MACOS.md`](docs/BUILD_MACOS.md)。CI 在 macOS ARM64（namespace runner）与
`macos-15-intel`（x86_64，GitHub-hosted）上验证全 workspace 编译、测试、clippy、Mach-O 产物与
三后端异常一致性。macOS job 先用 `tests/sym_env_probe.ix` 探测 runner 的进程可见性并把证据写入
日志，据此决定 "list 枚举成功路径" 是否可验；权限门控、SIP 边界与 `sudo` 下的 Mach
`task_for_pid` / `mach_vm_read_overwrite` 读写链路在任何环境都实测。macOS 权限模型见
[`docs/SYMBIOSIS.md`](docs/SYMBIOSIS.md)。

## 快速开始

前置：Rust stable（含 `clippy` / `rustfmt`）；原生后端需 LLVM 19 C API 与 clang。

```bash
# 构建 CLI
cargo build -p injex-cli

# 运行一个 .ix 程序
cargo run -q -p injex-cli -- run tests/hello.ix
# 输出：
# big
# 45

# 仅检查语法与静态语义
cargo run -q -p injex-cli -- check tests/hello.ix

# 生成原生的 Linux ELF 可执行文件
cargo run -q -p injex-cli -- build tests/hello.ix -m elf -o /tmp/hello

# 生成跨平台 WASM 包（由 injex-runtime 执行）
cargo run -q -p injex-cli -- build tests/hello.ix -m pkg -o /tmp/hello.injx
cargo run -q -p injex-runtime -- /tmp/hello.injx
```

一个最小的 Injex 程序：

```
fn main() {
    print("hello");
}
```

## 转译 C / Python

```
# 单文件（语言按扩展名推断，也可显式 --lang）
injex transpile program.c -o program.ix
injex transpile script.py -o script.ix --lang python

# 目录批量，生成 report.md
injex transpile src/ -o out/ --lang c
```

转译器只覆盖受限的 L1 子集；不可转译的语法会以 `// TODO(transpile): ...` 注释保留，并写入
批量报告，绝不静默丢弃。映射规则与限制见 [`docs/TRANSPILE.md`](docs/TRANSPILE.md)。

## 工作区结构

| crate | 职责 |
| --- | --- |
| `injex-lexer` | 词法分析 |
| `injex-parser` | AST、递归下降解析、静态校验、方法调用归一化 |
| `injex-ir` | IxIR 定义与 AST→IR lowering |
| `injex-interp` | 树遍历解释器 |
| `injex-std` | 权限单一权威层与宿主 API 签名 |
| `injex-codegen` | LLVM 与 WASM 后端、`.injx` 打包 |
| `injex-runtime` | wasmtime + WASI 宿主、权限与 OS 限制校验 |
| `injex-transpile` | 受限 C / Python L1 子集转译器 |
| `injex-cli` | 命令行入口 |

## 测试

```bash
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

CI 在 GitHub Actions 上验证三条后端路径的端到端一致性、权限与异常行为，以及转译器的
`check` / `run` 输出与报告统计（见 `.github/workflows/ci.yml`）。

## 许可证

见 [`LICENSE`](LICENSE)。
