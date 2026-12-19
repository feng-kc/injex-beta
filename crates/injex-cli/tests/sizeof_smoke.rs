//! `size_of()` 三后端一致性回归（修现存 bug：IR/wasm 8 vs 原生物理 16）。
//!
//! 规范布局取 wasm32 口径：指针槽 4 字节、i64 8 字节且 8 字节对齐。
//! `struct S { p: string, x: i32 }` 的逻辑大小为 8；原生后端虽然物理分配 16 字节，
//! `size_of()` 也必须返回 8（字段偏移不暴露，逻辑布局 ≠ 原生物理布局）。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SOURCE: &str = "struct S { p: string, x: i32 }\nfn main() { print(size_of(S)); }\n";

/// 不涉 class 的 plain struct + i64 字段：size_of 与字段读写的三端直接断言。
/// 曾暴露 wasm `StructNew` / `FieldStore` 对 i64 字段误用 `i32.store`（ISSUE-20 / 21）。
const WIDE_SOURCE: &str = "struct Wide { a: i32, b: i64, c: string }\nfn main() { print(size_of(Wide)); let w: Wide = Wide { a: 1, b: 2i64, c: \"x\" }; print(w.a); print(w.b); print(w.c); w.b = 9i64; print(w.b); }\n";

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("injex-sizeof-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn source(dir: &Path, text: &str) -> PathBuf {
    let file = dir.join("case.ix");
    fs::write(&file, text).unwrap();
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

fn run_three(tag: &str, text: &str) -> (String, String, String) {
    let dir = temp_dir(tag);
    let src = source(&dir, text);

    let interpreted = assert_ok(&cli(&["run", src.to_str().unwrap()]), "injex run");

    let exe = dir.join(format!("case{}", std::env::consts::EXE_SUFFIX));
    assert_ok(
        &cli(&["build", src.to_str().unwrap(), "-m", native_build_mode(), "-o", exe.to_str().unwrap()]),
        "原生后端 build",
    );
    let native = Command::new(&exe).output().expect("运行原生产物应成功");
    let native_out = assert_ok(&native, "原生产物");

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

    (
        interpreted.replace("\r\n", "\n"),
        native_out.replace("\r\n", "\n"),
        package_out.replace("\r\n", "\n"),
    )
}

#[test]
fn size_of_is_identical_across_interpreter_native_and_package() {
    let (interp, native, wasm) = run_three("three_way", SOURCE);
    assert_eq!(interp.trim(), "8", "解释器 size_of 错误: {}", interp);
    assert_eq!(native.trim(), "8", "原生 size_of 错误: {}", native);
    assert_eq!(wasm.trim(), "8", "WASM 包 size_of 错误: {}", wasm);
}

/// plain struct（无 class / default）含 i64 字段：size_of + 字段读写三端逐字节对拍。
#[test]
fn plain_struct_with_i64_field_sizeof_and_field_io_match_three_backends() {
    let expected = "24\n1\n2\nx\n9\n";
    let (interp, native, wasm) = run_three("wide_i64", WIDE_SOURCE);
    assert_eq!(interp, expected, "解释器输出错误: {}", interp);
    assert_eq!(native, expected, "native 输出错误: {}", native);
    assert_eq!(wasm, expected, "wasm 输出错误: {}", wasm);
}
