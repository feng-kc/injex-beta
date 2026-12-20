//! ISSUE-27：解释器 i64 算术三端对拍。
//!
//! 覆盖 add/sub/mul/div/rem、六种比较、一元 neg、超过 2^32 的打印，
//! 以及全 i64 求和程序（Vec 下标按既有契约仍为 i32）。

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

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{} 失败: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

fn work_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("injex-i64-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_source(dir: &Path, src: &str) -> PathBuf {
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    file
}

fn run_src(tag: &str, src: &str) -> Output {
    let dir = work_dir(tag);
    let file = write_source(&dir, src);
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("run")
        .arg(&file)
        .output()
        .expect("运行 injex 应成功")
}

fn assert_bytes(actual: &str, expected: &str, ctx: &str) {
    let normalized = actual.replace("\r\n", "\n");
    let bytes = normalized.trim_end_matches('\n').as_bytes();
    assert_eq!(bytes, expected.as_bytes(), "{} 输出字节不一致: {}", ctx, actual);
}

fn run_all_backends(tag: &str, src: &str) -> (String, String, String) {
    let interpreted = ok(&run_src(tag, src), "解释器");

    let dir = work_dir(tag);
    let file = write_source(&dir, src);

    let exe = dir.join(format!("main{}", std::env::consts::EXE_SUFFIX));
    let build_native = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args([
            "build",
            file.to_str().unwrap(),
            "-m",
            native_build_mode(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("原生后端 build 应成功");
    ok(&build_native, "原生后端 build");
    let native = ok(&Command::new(&exe).output().expect("原生产物应运行"), "原生产物");

    let pkg = dir.join("main.injx");
    let build_pkg = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", file.to_str().unwrap(), "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("build -m pkg 应成功");
    ok(&build_pkg, "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "injx 包",
    );

    (interpreted, native, wasm)
}

fn assert_three(actual: (String, String, String), expected: &str) {
    assert_bytes(&actual.0, expected, "解释器");
    assert_bytes(&actual.1, expected, "原生后端");
    assert_bytes(&actual.2, expected, "WASM 后端");
}

const ARITH_SOURCE: &str = "fn main() {\n\
  let a: i64 = 10i64;\n\
  let b: i64 = 3i64;\n\
  print(a + b);\n\
  print(a - b);\n\
  print(a * b);\n\
  print(a / b);\n\
  print(a % b);\n\
  print(a == b);\n\
  print(a != b);\n\
  print(a < b);\n\
  print(a > b);\n\
  print(a <= b);\n\
  print(a >= b);\n\
  print(-a);\n\
  print(4294967297i64 + 1i64);\n\
}\n";
const ARITH_EXPECTED: &str = "13\n7\n30\n3\n1\nfalse\ntrue\nfalse\ntrue\nfalse\ntrue\n-10\n4294967298";

#[test]
fn i64_arithmetic_matches_across_backends() {
    assert_three(run_all_backends("arith", ARITH_SOURCE), ARITH_EXPECTED);
}

const SUM_SOURCE: &str = "fn main() {\n\
  let xs: Vec<i64> = [1i64, 2i64, 3i64];\n\
  xs.push(4i64);\n\
  let sum: i64 = 0i64;\n\
  let i: i32 = 0;\n\
  while i < xs.len() {\n\
    let v: i64 = xs.get(i);\n\
    sum = sum + v;\n\
    i = i + 1;\n\
  }\n\
  print(sum);\n\
}\n";

#[test]
fn i64_sum_program_outputs_ten_across_backends() {
    assert_three(run_all_backends("sum", SUM_SOURCE), "10");
}

#[test]
fn i64_mixed_with_i32_is_compile_error() {
    let out = run_src(
        "mixed",
        "fn main() { let a: i64 = 1i64; print(a + 2); }\n",
    );
    assert!(!out.status.success(), "i64 与 i32 混合应编译错: {:?}", out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("i64 不做隐式转换"),
        "缺少 i64 混合诊断: {}",
        stderr
    );
}
