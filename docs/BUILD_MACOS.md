# macOS 本地构建与验证

macOS 与 Linux / Windows 同为受支持平台。CI 在 `macos-latest`（Apple Silicon，ARM64）与
`macos-15-intel`（Intel，x86_64）上验证全 workspace 构建、测试、clippy、Mach-O 产物与三后端异常一致性。
（`macos-13` 镜像已于 2025-12-04 退役，故使用其 x86_64 继任标签。）

## 前置条件

```bash
# Xcode Command Line Tools（提供 clang 与系统 SDK）
xcode-select --install

# LLVM 19 C API（Homebrew；CLI 动态链接 libLLVM，原生后端用 clang 链接）
brew install llvm@19
export PATH="$(brew --prefix llvm@19)/bin:$PATH"
export LLVM_LIB_DIR="$(brew --prefix llvm@19)/lib"
export DYLD_LIBRARY_PATH="$LLVM_LIB_DIR${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}"
```

Rust stable（含 `clippy` / `rustfmt`）为唯一其它依赖；无需 Gradle / Maven 或第三方系统库。

## 构建与测试

```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

`injex-codegen` 的 `build.rs` 在 macOS 上通过 `LLVM_LIB_DIR` 定位 `libLLVM.dylib`，链接库名为 `LLVM`
（不同于 Linux 的 `LLVM-19`）。inkwell 的 AArch64 target 初始化只在 macOS 编译，不影响 Windows 链接。

## Mach-O 端到端

```bash
cargo build -p injex-cli -p injex-runtime

# 生成 Mach-O 可执行文件（架构由 std::env::consts::ARCH 决定）
./target/debug/injex build tests/hello.ix -m macho -o /tmp/hello
file /tmp/hello        # 应含 "Mach-O" 与当前架构（arm64 或 x86_64）
/tmp/hello             # 应为 big / 45

# 与解释器、WASM 包逐行一致
./target/debug/injex run tests/hello.ix
./target/debug/injex build tests/hello.ix -m pkg -o /tmp/hello.injx
./target/debug/injex-runtime /tmp/hello.injx

# 异常语义护栏
./target/debug/injex build tests/exceptions_native.ix -m macho -o /tmp/exceptions_native
diff -u <(./target/debug/injex run tests/exceptions_native.ix) <(/tmp/exceptions_native)
```

`-m macho` 只能在 macOS 本机链接：其它平台上 `emit_object_file` 仍可生成 `.o`，但链接阶段会给出
明确提示（需 Xcode Command Line Tools）。

## symbiosis 在节 1 的行为

权限检查顺序保持「权限 → 句柄 → 系统调用」。macOS 上尚未实现的宿主 API（`host::list`、
`mem::read`、`mem::write`）在权限授予后返回 `UnsupportedPlatform` 异常，消息含「macOS 支持在节 2」；
不会 panic，也不会静默返回空结果。`inject::library` 因 SIP 限制返回 `UnsupportedPlatform`，
消息注明「macOS 无远程库加载机制（SIP 限制），无计划支持」，不记为缺陷。

权限被拒绝时仍返回 `PermissionDenied`，与 Linux / Windows 一致：

```bash
./target/debug/injex run tests/sym_denied.ix
```

## 发布附件

release tag push 后产生四个附件：`injex-beta-linux-x86_64.zip`（保持现状）、
`injex-<tag>-windows-x86_64.zip`、`injex-<tag>-macos-aarch64.zip`、`injex-<tag>-macos-x86_64.zip`。
macOS 包内的 CLI 仍需本机 `brew install llvm@19` 才能使用原生后端；解释器与 WASM 包不受影响。
