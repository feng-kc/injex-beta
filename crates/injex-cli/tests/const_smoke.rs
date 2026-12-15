//! `const` 顶层静态常量回归。
//!
//! 语义：顶层 `const NAME: Type = expr;`，声明必须初始化；初值为编译期常量；
//! 赋值在 IR lowering 与解释器双重拒绝；函数内 `const` 直接报解析错误。

use std::path::PathBuf;
use std::process::{Command, Output};

fn home() -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-const-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn run_source(tag: &str, src: &str) -> Output {
    let dir = std::env::temp_dir().join(format!("injex-const-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .env("HOME", home())
        .env("USERPROFILE", home())
        .arg("run")
        .arg(&file)
        .output()
        .expect("运行 injex 二进制应成功")
}

fn run_source_no_typecheck(tag: &str, src: &str) -> Output {
    let dir = std::env::temp_dir().join(format!("injex-const-nt-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .env("HOME", home())
        .env("USERPROFILE", home())
        .arg("--no-typecheck")
        .arg("run")
        .arg(&file)
        .output()
        .expect("运行 injex 二进制应成功")
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{}: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

fn err(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "{} 应当失败: stdout={}, stderr={}", ctx, stdout, stderr);
    format!("{}{}", stdout, stderr)
}

#[test]
fn const_reads_value() {
    let src = "const N: i32 = 42;\nfn main() { print(N); }\n";
    assert_eq!(ok(&run_source("read", src), "const 读取").trim(), "42");
}

#[test]
fn const_compile_time_i64_negative() {
    // 编译期求值：const_operand 支持 -I64Lit。
    let src = "const N: i64 = -5i64;\nfn main() { print(N); }\n";
    assert_eq!(ok(&run_source("neg", src), "const i64 负数").trim(), "-5");
}

#[test]
fn const_assignment_is_rejected() {
    let src = "const N: i32 = 1;\nfn main() { N = 2; }\n";
    let msg = err(&run_source("assign", src), "const 赋值拒绝");
    assert!(msg.contains("常量") && msg.contains("不可赋值"), "应报常量不可赋值: {}", msg);
}

#[test]
fn const_assignment_rejected_by_interpreter_without_typecheck() {
    // --no-typecheck 走解释器，验证解释器侧兜底检查。
    let src = "const N: i32 = 1;\nfn main() { N = 2; }\n";
    let msg = err(&run_source_no_typecheck("assign-nt", src), "解释器 const 赋值拒绝");
    assert!(msg.contains("常量") && msg.contains("不可赋值"), "应报常量不可赋值: {}", msg);
}

#[test]
fn const_without_initializer_is_rejected() {
    let src = "const N: i32;\nfn main() { print(N); }\n";
    let msg = err(&run_source("noinit", src), "const 缺初值拒绝");
    assert!(msg.contains("=") || msg.contains("expected"), "应报缺少初值: {}", msg);
}

#[test]
fn const_inside_function_is_rejected() {
    let src = "fn main() { const N: i32 = 1; print(N); }\n";
    let msg = err(&run_source("local", src), "函数内 const 拒绝");
    assert!(msg.contains("顶层") || msg.contains("let"), "应报仅支持顶层 const: {}", msg);
}

#[test]
fn local_let_can_shadow_const_global() {
    // 同名局部 let 遮蔽全局 const 后，局部值可变。
    let src = "const N: i32 = 1;\nfn main() { let N: i32 = 7; N = 8; print(N); }\n";
    assert_eq!(ok(&run_source("shadow", src), "局部遮蔽 const").trim(), "8");
}
