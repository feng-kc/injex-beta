//! `size_of()` 三后端一致性回归（修现存 bug：IR/wasm 8 vs 原生物理 16）。
//!
//! 规范布局取 wasm32 口径：指针槽 4 字节、i64 8 字节且 8 字节对齐。
//! `struct S { p: string, x: i32 }` 的逻辑大小为 8；原生后端虽然物理分配 16 字节，
//! `size_of()` 也必须返回 8（字段偏移不暴露，逻辑布局 ≠ 原生物理布局）。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SOURCE: &str = "struct S { p: string, x: i32 }\nfn main() { print(size_of(S)); }\n";

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("injex-sizeof-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn source(dir: &Path) -> PathBuf {
    let file = dir.join("case.ix");
    fs::write(&file, SOURCE).unwrap();
    file
}

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(args)
        .output()
        .expect("运行 injex 应成功")
}

fn assert_ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{} 失败: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

fn runtime_bin() -> PathBuf {
    let cli = PathBuf::from(env!("CARGO_BIN_EXE_injex"));
    cli.parent()
        .unwrap()
        .join(format!("injex-runtime{}", std::env::consts::EXE_SUFFIX))
}

/// 原生后端构建模式按宿主平台选择（`-m exe` 只适用于 Windows）。
fn native_build_mode() -> &'static str {
    match std::env::consts::OS {
        "windows" => "exe",
        "macos" => "macho",
        _ => "elf",
    }
}

#[test]
fn size_of_is_identical_across_interpreter_native_and_package() {
    let dir = temp_dir("three_way");
    let src = source(&dir);

    let interpreted = assert_ok(&cli(&["run", src.to_str().unwrap()]), "injex run");
    assert_eq!(interpreted.trim(), "8", "解释器 size_of 错误: {}", interpreted);

    let exe = dir.join(format!("case{}", std::env::consts::EXE_SUFFIX));
    assert_ok(
        &cli(&["build", src.to_str().unwrap(), "-m", native_build_mode(), "-o", exe.to_str().unwrap()]),
        "原生后端 build",
    );
    let native = Command::new(&exe).output().expect("运行原生产物应成功");
    let native_out = assert_ok(&native, "原生产物");
    assert_eq!(native_out.trim(), "8", "原生 size_of 错误: {}", native_out);

    let pkg = dir.join("case.injx");
    assert_ok(
        &cli(&["build", src.to_str().unwrap(), "-m", "pkg", "-o", pkg.to_str().unwrap()]),
        "injex build -m pkg",
    );
    let package = Command::new(runtime_bin())
        .arg(&pkg)
        .output()
        .expect("运行 injex-runtime 应成功");
    let package_out = assert_ok(&package, "injx 包");
    assert_eq!(package_out.trim(), "8", "WASM 包 size_of 错误: {}", package_out);
}
