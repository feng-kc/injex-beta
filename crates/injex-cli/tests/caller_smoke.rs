//! caller() 内建回归：编译期静态注入直接调用者名，三端逐字节对拍。
//!
//! 覆盖顶层空串、A→B 直接链、源码库包装转发、递归 A→B→A，
//! 以及返回值作为普通 string 参与拼接/比较/strlen。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn runtime_bin() -> PathBuf {
    let cli = PathBuf::from(env!("CARGO_BIN_EXE_injex"));
    cli.parent()
        .unwrap()
        .join(format!("injex-runtime{}", std::env::consts::EXE_SUFFIX))
}

fn native_build_mode() -> &'static str {
    match std::env::consts::OS {
        "windows" => "exe",
        "macos" => "macho",
        _ => "elf",
    }
}

fn work_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("injex-caller-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_source(dir: &Path, src: &str) -> PathBuf {
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    file
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{} 失败: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

fn norm(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// 依次运行 interp / native / wasm，返回三端归一化输出。
fn run_three(dir: &Path, file: &Path, lib_path: Option<&str>) -> (String, String, String) {
    let mut run_args = vec!["run", file.to_str().unwrap()];
    if let Some(lib) = lib_path {
        run_args.extend(["--lib-path", lib]);
    }
    let interp = ok(
        &Command::new(env!("CARGO_BIN_EXE_injex")).args(&run_args).output().expect("injex run"),
        "解释器",
    );

    let exe = dir.join(format!("main{}", std::env::consts::EXE_SUFFIX));
    let mut native_args = vec![
        "build",
        file.to_str().unwrap(),
        "-m",
        native_build_mode(),
        "-o",
        exe.to_str().unwrap(),
    ];
    if let Some(lib) = lib_path {
        native_args.extend(["--lib-path", lib]);
    }
    ok(
        &Command::new(env!("CARGO_BIN_EXE_injex")).args(&native_args).output().expect("native build"),
        "native build",
    );
    let native = ok(
        &Command::new(&exe).output().expect("原生产物应运行"),
        "native 产物",
    );

    let pkg = dir.join("main.injx");
    let mut pkg_args = vec![
        "build",
        file.to_str().unwrap(),
        "-m",
        "pkg",
        "-o",
        pkg.to_str().unwrap(),
    ];
    if let Some(lib) = lib_path {
        pkg_args.extend(["--lib-path", lib]);
    }
    ok(
        &Command::new(env!("CARGO_BIN_EXE_injex")).args(&pkg_args).output().expect("pkg build"),
        "build -m pkg",
    );
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "wasm runtime",
    );

    (norm(&interp), norm(&native), norm(&wasm))
}

fn assert_three(tag: &str, src: &str, expected: &str) {
    let dir = work_dir(tag);
    let file = write_source(&dir, src);
    let (interp, native, wasm) = run_three(&dir, &file, None);
    assert_eq!(interp, expected, "解释器输出错误: {}", interp);
    assert_eq!(native, expected, "native 输出与期望不一致: {}", native);
    assert_eq!(wasm, expected, "wasm 输出与期望不一致: {}", wasm);
}

const DIRECT_FIXTURE: &str = r#"fn A() {
    print("A:" + caller());
}
fn B() {
    print("B:" + caller());
    A();
}
fn C(n: i32) {
    print("C:" + caller());
    if n > 0 { D(n - 1); }
}
fn D(n: i32) {
    print("D:" + caller());
    C(n - 1);
}
fn strings() {
    let who: string = caller();
    if who == "main" { print("eq:" + who); } else { print("ne:" + who); }
    print("len:" + to_string(strlen(who)));
}
fn main() {
    print("top:[" + caller() + "]");
    B();
    C(1);
    strings();
}
"#;

const DIRECT_EXPECTED: &str = "top:[]\nB:main\nA:B\nC:main\nD:C\nC:D\neq:main\nlen:4\n";

#[test]
fn caller_direct_chain_recursion_and_string_api_match_three_backends() {
    assert_three("direct", DIRECT_FIXTURE, DIRECT_EXPECTED);
}

const DIRECT_COMPARE_FIXTURE: &str = r#"fn A() {
    if caller() == "main" { print("direct-eq"); }
    if caller() != "B" { print("direct-ne"); }
}
fn main() {
    A();
}
"#;

const DIRECT_COMPARE_EXPECTED: &str = "direct-eq\ndirect-ne\n";

#[test]
fn caller_direct_comparison_syntax_matches_three_backends() {
    assert_three("direct-cmp", DIRECT_COMPARE_FIXTURE, DIRECT_COMPARE_EXPECTED);
}

const LIB_FIXTURE: &str = r#"import "calllib";
fn user() {
    calllib::probe();
}
fn main() {
    user();
}
"#;

const LIB_EXPECTED: &str = "lib:user\n";

#[test]
fn caller_in_source_library_returns_user_caller() {
    let dir = work_dir("libsrc");
    let lib = dir.join("calllib.ix");
    std::fs::write(&lib, "fn probe() { print(\"lib:\" + caller()); }\n").unwrap();
    let file = write_source(&dir, LIB_FIXTURE);
    let lib_arg = dir.to_str().unwrap();
    let (interp, native, wasm) = run_three(&dir, &file, Some(lib_arg));
    assert_eq!(interp, LIB_EXPECTED, "解释器源码库输出错误: {}", interp);
    assert_eq!(native, LIB_EXPECTED, "native 源码库输出错误: {}", native);
    assert_eq!(wasm, LIB_EXPECTED, "wasm 源码库输出错误: {}", wasm);
}
