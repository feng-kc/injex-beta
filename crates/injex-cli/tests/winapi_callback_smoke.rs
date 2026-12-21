//! FFI 第二轮验收：WndProc 回调通路。
//! Windows native exe 实跑并断言回调标记；解释器/WASM 仍锁既有 extern fn 诊断。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-callback-{}-{}", tag, std::process::id()));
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

fn build_ext_lib(lib_dir: &Path) {
    let out_dir = lib_dir.join("ext").join("windows");
    std::fs::create_dir_all(&out_dir).unwrap();
    let src = repo_root().join("libs").join("ext").join("windows").join("winapi.ix");
    let out = out_dir.join("winapi.ixlib");
    let result = cli()
        .args(["build", "--lib", src.to_str().unwrap(), "-o", out.to_str().unwrap()])
        .output()
        .expect("build --lib 应成功");
    assert!(result.status.success(), "构建 winapi.ixlib 失败: {}", stderr(&result));
}

fn assert_extern_rejected(out: &Output, backend: &str) {
    assert!(!out.status.success(), "{} 应拒绝 extern fn", backend);
    let text = stderr(out);
    assert!(text.contains("extern fn 仅 native 后端支持"), "{}: {}", backend, text);
    assert!(text.contains("GetModuleHandleA"), "{}: {}", backend, text);
    assert!(!text.contains("LLVM ERROR"), "{}: {}", backend, text);
}

#[test]
fn winapi_callback_path_matches_behavior_table() {
    let work = temp_dir("e2e");
    let lib_dir = work.join("lib");
    build_ext_lib(&lib_dir);
    let fixture = repo_root().join("examples").join("21_winapi_callback.ix");
    let fixture = fixture.to_str().unwrap();
    let lib = lib_dir.to_str().unwrap();

    let ran = cli().args(["run", fixture, "--lib-path", lib]).output().expect("run 应完成");
    assert_extern_rejected(&ran, "解释器");

    let pkg = work.join("callback.injx");
    let built_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", lib])
        .output()
        .expect("pkg build 应完成");
    assert_extern_rejected(&built_pkg, "WASM");

    if cfg!(target_os = "windows") {
        let exe = work.join(format!("callback{}", std::env::consts::EXE_SUFFIX));
        let built = cli()
            .args(["build", fixture, "-m", "exe", "-o", exe.to_str().unwrap(), "--lib-path", lib])
            .output()
            .expect("exe build 应完成");
        assert!(built.status.success(), "native build 失败: {}", stderr(&built));
        let out = Command::new(&exe).output().expect("原生产物应运行");
        assert!(out.status.success(), "原生产物运行失败: {:?}", out);
        let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
        assert_eq!(stdout.trim_end_matches('\n'), "callback", "回调标记错误: {}", stdout);
    }
}
