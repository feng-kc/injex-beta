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

## symbiosis 在 macOS 的行为（节 2 已实现）

权限检查顺序保持「权限 → 句柄 → 系统调用」。`host::list` / `host::attach` / `h.stat()` /
`h.read()` / `h.write()` 已由 `backend/platform/macos.rs` 用 libproc 与 Mach IPC 实现；
`h.stat()` 返回 `pid=<pid> state=<S> name=<comm>`，与 Linux 的 `/proc/<pid>/stat` 路径格式不同。
`inject::library` 因 SIP 限制返回 `UnsupportedPlatform`，消息注明「macOS 无远程库加载机制
（SIP 限制），无计划支持」，不记为缺陷。

`task_for_pid` 在非 root 下对任意进程返回 `kr=5`，因此 `host::attach` 与内存读写在非 root 下
返回 `PermissionDenied`（message 含 `requires root`），不会静默成功。需要真实读写时以 root 运行：

```bash
# 权限被拒绝（无需 root），解释器与 WASM 一致
./target/debug/injex run tests/sym_denied.ix
./target/debug/injex build tests/sym_denied.ix -m pkg -o /tmp/denied.injx
./target/debug/injex-runtime /tmp/denied.injx

# root 路径：list → attach → stat → read
sudo -E env DYLD_LIBRARY_PATH="$DYLD_LIBRARY_PATH" \
  ./target/debug/injex run tests/sym_granted.ix --allow process-read

```

非 root 的 `host::attach(1i64)` 应抛出含 `requires root` 的 `PermissionDenied`；
CI 用内联 `.ix` 脚本验收这一路径（见 `ci.yml` 的 macOS job）。

完整权限表、平台后端分工与 CI 验收口径见 [`SYMBIOSIS.md`](SYMBIOSIS.md)。

## 发布附件

release tag push 后产生四个附件：`injex-beta-linux-x86_64.zip`（保持现状）、
`injex-<tag>-windows-x86_64.zip`、`injex-<tag>-macos-aarch64.zip`、`injex-<tag>-macos-x86_64.zip`。
macOS 包内的 CLI 仍需本机 `brew install llvm@19` 才能使用原生后端；解释器与 WASM 包不受影响。
