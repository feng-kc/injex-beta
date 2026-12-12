//! injex-runtime —— `.injx` 包运行时（基于 wasmtime）。
//!
//! 当前为阶段 0 占位，具体实现将在阶段 3 完成。

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("用法: injex-runtime <app.injx>");
        return ExitCode::FAILURE;
    }
    eprintln!(
        "injex-runtime: 尚未实现（阶段 3 实现），目标包: {}",
        args[1]
    );
    ExitCode::FAILURE
}
