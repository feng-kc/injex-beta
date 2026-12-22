//! 窗口二期 smoke：Windows native 实跑 240x120 真窗口与消息循环。
//! 无桌面环境（CI/非交互会话）跳过并打印中文说明；解释器/WASM 仍锁既有 extern fn 诊断。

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
    let p = std::env::temp_dir().join(format!("injex-window-{}-{}", tag, std::process::id()));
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

fn assert_extern_rejected(out: &Output, backend: &str) {
    assert!(!out.status.success(), "{} 应拒绝 extern fn", backend);
    let text = stderr(out);
    assert!(text.contains("extern fn 仅 native 后端支持"), "{}: {}", backend, text);
    assert!(text.contains("GetModuleHandleA"), "{}: {}", backend, text);
    assert!(!text.contains("LLVM ERROR"), "{}: {}", backend, text);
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
fn wide_probe_roundtrip_marker() {
    let work = temp_dir("wide");
    let libs = repo_root().join("libs");
    let fixture = repo_root().join("examples").join("23_wide_probe.ix");
    let fixture = fixture.to_str().unwrap();
    let lib = libs.to_str().unwrap();

    let ran = cli().args(["run", fixture, "--lib-path", lib]).output().expect("run 应完成");
    assert_extern_rejected(&ran, "解释器");

    let pkg = work.join("wide.injx");
    let built_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", lib])
        .output()
        .expect("pkg build 应完成");
    assert_extern_rejected(&built_pkg, "WASM");

    if cfg!(target_os = "windows") {
        let exe = work.join(format!("wide{}", std::env::consts::EXE_SUFFIX));
        let built = cli()
            .args(["build", fixture, "-m", "exe", "-o", exe.to_str().unwrap(), "--lib-path", lib])
            .output()
            .expect("exe build 应完成");
        assert!(built.status.success(), "native build 失败: {}", stderr(&built));
        let out = Command::new(&exe).output().expect("原生产物应运行");
        assert!(out.status.success(), "原生产物运行失败: {:?}", out);
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert_eq!(stdout.trim_end_matches('\n'), "wide_ok", "UTF-16LE 往返失败: {}", stdout);
    }
}

#[test]
fn window_second_phase_behavior_table() {
    let work = temp_dir("e2e");
    let libs = repo_root().join("libs");
    let fixture = repo_root().join("examples").join("22_window.ix");
    let fixture = fixture.to_str().unwrap();
    let lib = libs.to_str().unwrap();

    let ran = cli().args(["run", fixture, "--lib-path", lib]).output().expect("run 应完成");
    assert_extern_rejected(&ran, "解释器");

    let pkg = work.join("window.injx");
    let built_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", lib])
        .output()
        .expect("pkg build 应完成");
    assert_extern_rejected(&built_pkg, "WASM");

    if !desktop_available() {
        println!("跳过 native 实跑：当前环境无桌面会话，本地交互会话下以 examples/22_window.ix 为准。");
        return;
    }

    let exe = work.join(format!("window{}", std::env::consts::EXE_SUFFIX));
    let built = cli()
        .args(["build", fixture, "-m", "exe", "-o", exe.to_str().unwrap(), "--lib-path", lib])
        .output()
        .expect("exe build 应完成");
    assert!(built.status.success(), "native build 失败: {}", stderr(&built));
    let out = Command::new(&exe).output().expect("原生产物应运行");
    assert!(out.status.success(), "原生产物运行失败: {:?}", out);
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    for marker in ["window_start", "callback", "wm_close", "0"] {
        assert!(stdout.lines().any(|line| line == marker), "缺少标记 '{}': {}", marker, stdout);
    }
}
