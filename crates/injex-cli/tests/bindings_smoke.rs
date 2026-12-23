//! 绑定铺开 smoke：28（ShellExecuteA 打开 URL）、29（WM_PAINT 里 TextOutA 画 ASCII）
//! native 实跑断言；解释器/WASM 维持既有 extern fn 诊断文本；22/24/25/26/27 回归由各自 smoke 覆盖。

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
    let p = std::env::temp_dir().join(format!("injex-bindings-{}-{}", tag, std::process::id()));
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

fn assert_extern_rejected(out: &Output, backend: &str, symbol: &str) {
    assert!(!out.status.success(), "{} 应拒绝 extern fn", backend);
    let text = stderr(out);
    assert!(text.contains("extern fn 仅 native 后端支持"), "{}: {}", backend, text);
    assert!(text.contains(symbol), "{}: {}", backend, text);
}

fn desktop_available() -> bool {
    if !cfg!(target_os = "windows") || std::env::var_os("CI").is_some() {
        return false;
    }
    std::env::var("SESSIONNAME")
        .map(|s| s.contains("Console"))
        .unwrap_or(false)
}

fn generated_matches_header(name: &str) {
    let work = temp_dir("gen");
    let ext = repo_root().join("libs/ext");
    let header = ext.join(format!("{}.h", name));
    let committed = ext.join(format!("{}.ix", name));
    let regenerated = work.join(format!("{}.ix", name));
    let out = cli()
        .args(["bindgen", header.to_str().unwrap(), "-o", regenerated.to_str().unwrap()])
        .output()
        .expect("bindgen 应完成");
    assert!(out.status.success(), "bindgen {} 失败: {}", name, stderr(&out));
    let strip_header = |s: &str| -> Vec<String> {
        s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("//")).map(str::to_owned).collect()
    };
    assert_eq!(
        strip_header(&std::fs::read_to_string(&regenerated).unwrap()),
        strip_header(&std::fs::read_to_string(&committed).unwrap()),
        "{} 生成物与提交版不一致",
        name
    );
}

#[test]
fn generated_libs_are_reproducible() {
    generated_matches_header("fastshell32");
    generated_matches_header("fastgdi");
}

#[test]
fn shellexecute_behavior_table() {
    let work = temp_dir("sh");
    let ext = repo_root().join("libs/ext");
    let fixture = repo_root().join("examples").join("28_shellexecute.ix");
    let fixture = fixture.to_str().unwrap();
    let libs = ext.to_str().unwrap();

    let ran = cli().args(["run", fixture, "--lib-path", libs]).output().expect("run 应完成");
    assert_extern_rejected(&ran, "解释器", "ShellExecuteA");
    let pkg = work.join("28.injx");
    let built_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", libs])
        .output()
        .expect("pkg build 应完成");
    assert_extern_rejected(&built_pkg, "WASM", "ShellExecuteA");

    if !desktop_available() {
        println!("跳过 native 实跑：当前环境无桌面会话，本地交互会话下以 examples/28_shellexecute.ix 为准。");
        return;
    }
    let exe = work.join("shellexec.exe");
    let built = cli()
        .args(["build", fixture, "-m", "exe", "-o", exe.to_str().unwrap(), "--lib-path", libs])
        .output()
        .expect("exe build 应完成");
    assert!(built.status.success(), "native build 失败: {}", stderr(&built));
    let out = Command::new(&exe).output().expect("原生产物应运行");
    assert!(out.status.success(), "原生产物失败: {:?}", out);
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert!(stdout.contains("shell_ok"), "ShellExecuteA 应成功: {}", stdout);
}

#[test]
fn gditext_behavior_table() {
    let work = temp_dir("gdi");
    let ext = repo_root().join("libs/ext");
    let fixture = repo_root().join("examples").join("29_gditext.ix");
    let fixture = fixture.to_str().unwrap();
    let libs = ext.to_str().unwrap();

    let ran = cli().args(["run", fixture, "--lib-path", libs]).output().expect("run 应完成");
    assert_extern_rejected(&ran, "解释器", "BeginPaint");
    let pkg = work.join("29.injx");
    let built_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", libs])
        .output()
        .expect("pkg build 应完成");
    assert_extern_rejected(&built_pkg, "WASM", "BeginPaint");

    if !desktop_available() {
        println!("跳过 native 实跑：当前环境无桌面会话，本地交互会话下以 examples/29_gditext.ix 为准。");
        return;
    }
    let exe = work.join("gditext.exe");
    let built = cli()
        .args(["build", fixture, "-m", "exe", "-o", exe.to_str().unwrap(), "--lib-path", libs])
        .output()
        .expect("exe build 应完成");
    assert!(built.status.success(), "native build 失败: {}", stderr(&built));
    let out = Command::new(&exe).output().expect("原生产物应运行");
    assert!(out.status.success(), "原生产物失败: {:?}", out);
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert!(stdout.contains("paint"), "应进入 WM_PAINT: {}", stdout);
    // TextOutA 成功返回非零（1）；打印的两条 paint/1 至少一组满足
    assert!(stdout.lines().any(|l| l == "1"), "TextOutA 应成功: {}", stdout);
}
