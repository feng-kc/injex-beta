//! 内置模块 import 语义：语法接受、运行时忽略，不查磁盘库。
//! `.ixlib` 退役后，保留名只由 `injex_ir::BUILTIN_MODULES` 在装载侧豁免。

use std::path::PathBuf;
use std::process::Command;

fn temp_home(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-builtin-rsv-{}-{}", tag, std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn run_source(tag: &str, source: &str) -> (std::process::Output, String) {
    let home = temp_home(tag);
    let dir = temp_home(&format!("{}-src", tag));
    let src = dir.join("main.ix");
    std::fs::write(&src, source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_injex"))
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .arg("run")
        .arg(&src)
        .output()
        .expect("运行 injex 二进制应成功");
    (out, src.display().to_string())
}

fn assert_ignored(tag: &str, module: &str) {
    let source = format!("import \"{}\";\nfn main() {{ print(\"ok\"); }}\n", module);
    let (out, src) = run_source(tag, &source);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "import {} 应被忽略（{}）: stdout={}, stderr={}", module, src, stdout, stderr);
    assert_eq!(stdout.trim_end(), "ok", "stdout={}", stdout);
    assert!(!stderr.contains("未找到"), "不应查磁盘库: stderr={}", stderr);
}

#[test]
fn import_symbiosis_remains_ignored() {
    assert_ignored("symbiosis", "symbiosis");
}

#[test]
fn import_std_remains_ignored() {
    assert_ignored("std", "std");
}
