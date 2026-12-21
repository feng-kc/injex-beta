//! extern fn 最小版：仅 native exe 承诺；解释器/WASM 在 IR 阶段拒绝。
//! 自动化用 GetStdHandle 避免 MessageBoxA 弹窗阻塞。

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
    let p = std::env::temp_dir().join(format!("injex-extern-{}-{}", tag, std::process::id()));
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

fn assert_rejected(out: &Output, backend: &str) {
    assert!(!out.status.success(), "{} 应拒绝 extern fn", backend);
    let text = stderr(out);
    assert!(text.contains("extern fn 仅 native exe 后端支持"), "{}: {}", backend, text);
    assert!(text.contains("GetStdHandle"), "{}: {}", backend, text);
    assert!(!text.contains("LLVM ERROR"), "{}: {}", backend, text);
}

#[test]
fn extern_fn_only_native_exe() {
    let work = temp_dir("e2e");
    let fixture = repo_root().join("examples").join("20_extern_get_std_handle.ix");
    let fixture = fixture.to_str().unwrap();

    let ran = cli().args(["run", fixture]).output().expect("run 应完成");
    assert_rejected(&ran, "解释器");

    let pkg = work.join("extern.injx");
    let built_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("pkg build 应完成");
    assert_rejected(&built_pkg, "WASM");

    if cfg!(target_os = "windows") {
        let exe = work.join(format!("extern{}", std::env::consts::EXE_SUFFIX));
        let built = cli()
            .args(["build", fixture, "-m", "exe", "-o", exe.to_str().unwrap()])
            .output()
            .expect("exe build 应完成");
        assert!(
            built.status.success(),
            "native exe build 失败: {}",
            stderr(&built)
        );
        let out = Command::new(&exe).output().expect("原生产物应运行");
        assert!(out.status.success(), "原生产物运行失败: {:?}", out);
        let text = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert_eq!(text.trim_end_matches('\n'), "called", "WinApi 调用结果错误: {}", text);

        // MessageBoxA demo 只构建、不运行，避免弹窗阻塞 CI。
        let demo = repo_root().join("examples").join("19_extern_message_box.ix");
        let demo_exe = work.join(format!("message_box{}", std::env::consts::EXE_SUFFIX));
        let demo_build = cli()
            .args(["build", demo.to_str().unwrap(), "-m", "exe", "-o", demo_exe.to_str().unwrap()])
            .output()
            .expect("MessageBoxA demo build 应完成");
        assert!(
            demo_build.status.success(),
            "MessageBoxA demo build 失败: {}",
            stderr(&demo_build)
        );
    }
}
