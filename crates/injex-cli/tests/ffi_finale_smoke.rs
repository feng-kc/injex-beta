//! FFI 收官三账 smoke：ISSUE-34 一等函数值、ISSUE-32/33 回调生命周期与 user_data。
//! 25 号（函数存 Vec 按索引调用）、26 号（EnumWindows 回调 + user_data 上下文）native 实跑。
//! 解释器 / WASM 锁中文诊断；22/24 号回归由 window_smoke / dll_smoke 覆盖。

use std::path::PathBuf;
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-ffi-finale-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn cli() -> Command {
    let home = temp_dir("home");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_injex"));
    cmd.env("HOME", &home).env("USERPROFILE", &home);
    cmd
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn desktop_available() -> bool {
    if !cfg!(target_os = "windows") || std::env::var_os("CI").is_some() {
        return false;
    }
    std::env::var("SESSIONNAME")
        .map(|s| s.contains("Console"))
        .unwrap_or(false)
}

#[test]
fn first_class_fn_value_behavior_table() {
    let work = temp_dir("fnval");
    let fixture = repo_root().join("examples").join("25_fnval.ix");
    let fixture = fixture.to_str().unwrap();

    let ran = cli().args(["run", fixture]).output().expect("run 应完成");
    assert!(!ran.status.success(), "解释器应拒绝函数值");
    assert!(stderr(&ran).contains("函数值仅 native 后端支持"), "{}", stderr(&ran));

    let pkg = work.join("fnval.injx");
    let built_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("pkg build 应完成");
    assert!(!built_pkg.status.success(), "WASM 应拒绝函数值");
    assert!(stderr(&built_pkg).contains("函数值仅 native 后端支持"), "{}", stderr(&built_pkg));

    if cfg!(target_os = "windows") {
        let exe = work.join("fnval.exe");
        let built = cli()
            .args(["build", fixture, "-m", "exe", "-o", exe.to_str().unwrap()])
            .output()
            .expect("exe build 应完成");
        assert!(built.status.success(), "native build 失败: {}", stderr(&built));
        let out = Command::new(&exe).output().expect("原生产物应运行");
        assert!(out.status.success(), "原生产物失败: {:?}", out);
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert_eq!(stdout.trim_end_matches('\n'), "10\n4", "函数值调用结果不一致");
    }
}

#[test]
fn callback_user_data_behavior_table() {
    let work = temp_dir("cbctx");
    let fixture = repo_root().join("examples").join("26_callback_ctx.ix");
    let fixture = fixture.to_str().unwrap();

    let ran = cli().args(["run", fixture]).output().expect("run 应完成");
    assert!(!ran.status.success(), "解释器应拒绝 extern fn");
    assert!(stderr(&ran).contains("extern fn 仅 native 后端支持"), "{}", stderr(&ran));
    assert!(stderr(&ran).contains("EnumWindows"), "{}", stderr(&ran));

    let pkg = work.join("cbctx.injx");
    let built_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("pkg build 应完成");
    assert!(!built_pkg.status.success(), "WASM 应拒绝 extern fn");
    assert!(stderr(&built_pkg).contains("extern fn 仅 native 后端支持"), "{}", stderr(&built_pkg));
    assert!(stderr(&built_pkg).contains("EnumWindows"), "{}", stderr(&built_pkg));

    if !desktop_available() {
        println!("跳过 native 实跑：当前环境无桌面会话，本地交互会话下以 examples/26_callback_ctx.ix 为准。");
        return;
    }

    let exe = work.join("cbctx.exe");
    let built = cli()
        .args(["build", fixture, "-m", "exe", "-o", exe.to_str().unwrap()])
        .output()
        .expect("exe build 应完成");
    assert!(built.status.success(), "native build 失败: {}", stderr(&built));
    let out = Command::new(&exe).output().expect("原生产物应运行");
    assert!(out.status.success(), "原生产物失败: {:?}", out);
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    let lines: Vec<_> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "应输出 marker 与 calls 两行: {}", stdout);
    assert_eq!(lines[0], "20261223", "user_data 上下文未透传到标记: {}", stdout);
    let calls: i32 = lines[1].parse().expect("calls 应为整数");
    assert!(calls > 0, "回调应至少命中一次: {}", stdout);
}
