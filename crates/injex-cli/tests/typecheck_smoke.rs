//! `injex run` 默认静态类型检查与 `--no-typecheck` 逃生口端到端测试。
//!
//! 选取一个“解释器可接受、IR 静态检查拒绝”的用例：把 string 赋给 i32 变量。
//! 默认必须在执行前报错；逃生口必须恢复旧行为，正常打印字符串。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn case_file(tag: &str, src: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("injex-tc-{}-{}", tag, std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("case.ix");
    fs::write(&file, src).unwrap();
    file
}

fn run(file: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("run")
        .arg(file)
        .args(extra)
        .output()
        .expect("运行 injex 二进制应成功")
}

#[test]
fn run_typechecks_by_default_and_escape_hatch_skips_it() {
    let file = case_file(
        "mismatch",
        "fn main() {\n    let x: i32 = 1;\n    x = \"s\";\n    print(x);\n}\n",
    );

    let checked = run(&file, &[]);
    let stderr = String::from_utf8_lossy(&checked.stderr);
    assert!(
        !checked.status.success(),
        "默认 run 应拒绝静态类型错误: stderr={}",
        stderr
    );
    assert!(
        stderr.contains("类型检查错误") && stderr.contains("类型不匹配"),
        "错误信息应标明静态类型检查阶段: stderr={}",
        stderr
    );

    let unchecked = run(&file, &["--no-typecheck"]);
    let stdout = String::from_utf8_lossy(&unchecked.stdout);
    assert!(
        unchecked.status.success(),
        "--no-typecheck 应恢复解释器旧行为: stdout={}, stderr={}",
        stdout,
        String::from_utf8_lossy(&unchecked.stderr)
    );
    assert_eq!(stdout.trim(), "s", "{}", stdout);
}

#[test]
fn run_default_typecheck_accepts_well_typed_program() {
    let file = case_file("valid", "fn main() { let x: i32 = 1; print(x); }\n");
    let out = run(&file, &[]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "合法程序应通过默认静态检查: stdout={}, stderr={}",
        stdout,
        stderr
    );
    assert_eq!(stdout.trim(), "1");
}
