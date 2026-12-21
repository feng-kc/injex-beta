//! WinApi 单后端承诺三端对拍。
//!
//! Windows native exe：实际调用 GetStdHandle，行为表为 true/called。
//! 解释器 / WASM / 非 Windows native：警告 + 取消调用，行为表为 false/skipped。
//! 对拍的是撤载行为，不是 Windows 调用结果本身。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const NATIVE_EXPECTED: &str = "true\ncalled";
const FALLBACK_EXPECTED: &str = "false\nskipped";
const WITHDRAW_WARNING: &str =
    "injex: 警告: WinApi 原语 'ffi_winapi_available' 仅 Windows native exe 支持，已取消调用";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-winapi-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{}: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn norm(s: &str) -> String {
    s.replace("\r\n", "\n").trim_end_matches('\n').to_owned()
}

fn native_mode() -> &'static str {
    match std::env::consts::OS {
        "windows" => "exe",
        "macos" => "macho",
        _ => "elf",
    }
}

fn runtime_bin() -> PathBuf {
    let cli = PathBuf::from(env!("CARGO_BIN_EXE_injex"));
    cli.parent()
        .unwrap()
        .join(format!("injex-runtime{}", std::env::consts::EXE_SUFFIX))
}

fn cli() -> Command {
    let cwd = temp_dir("home");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_injex"));
    cmd.env("HOME", &cwd).env("USERPROFILE", &cwd);
    cmd
}

fn build_winapi_lib(lib_dir: &Path) {
    let macro_dir = lib_dir.join("ext").join("windows");
    std::fs::create_dir_all(&macro_dir).unwrap();
    let src = repo_root().join("libs").join("ext").join("windows").join("winapi.ix");
    assert!(src.is_file(), "缺少 winapi 库源 {}", src.display());
    let out = macro_dir.join("winapi.ixlib");
    let result = cli()
        .args(["build", "--lib", src.to_str().unwrap(), "-o", out.to_str().unwrap()])
        .output()
        .expect("injex build --lib 应成功");
    ok(&result, "构建 winapi.ixlib");
    assert!(out.is_file(), "未生成 winapi.ixlib");
}

#[test]
fn winapi_behavior_table_matches_three_backends() {
    let work = temp_dir("e2e");
    let lib_dir = work.join("lib");
    std::fs::create_dir_all(&lib_dir).unwrap();
    build_winapi_lib(&lib_dir);

    let fixture = repo_root().join("examples").join("18_winapi_probe.ix");
    let fixture = fixture.to_str().unwrap();
    let lib = lib_dir.to_str().unwrap();

    let interp_out = cli()
        .args(["run", fixture, "--lib-path", lib])
        .output()
        .expect("run 应成功");
    let interp = norm(&ok(&interp_out, "解释器 run"));
    assert_eq!(interp, FALLBACK_EXPECTED, "解释器应走撤载路径");
    assert_eq!(
        stderr(&interp_out).trim_end_matches('\n').replace("\r\n", "\n"),
        WITHDRAW_WARNING,
        "解释器撤载警告文本不一致"
    );

    let exe = work.join(format!("winapi_main{}", std::env::consts::EXE_SUFFIX));
    let native_build = cli()
        .args([
            "build", fixture, "-m", native_mode(), "-o", exe.to_str().unwrap(),
            "--lib-path", lib,
        ])
        .output()
        .expect("原生 build 应成功");
    ok(&native_build, "原生 build");
    let native = norm(&ok(
        &Command::new(&exe).output().expect("原生产物应运行"),
        "原生产物",
    ));
    if cfg!(target_os = "windows") && native_mode() == "exe" {
        assert_eq!(native, NATIVE_EXPECTED, "Windows native exe 应实际调用 WinApi");
    } else {
        assert_eq!(native, FALLBACK_EXPECTED, "非 Windows native 应走撤载路径");
        assert_eq!(
            stderr(&native_build).trim_end_matches('\n').replace("\r\n", "\n"),
            WITHDRAW_WARNING,
            "native 撤载警告文本不一致"
        );
    }

    let pkg = work.join("winapi_main.injx");
    let wasm_build = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", lib])
        .output()
        .expect("pkg build 应成功");
    ok(&wasm_build, "pkg build");
    let wasm = norm(&ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "injx 包",
    ));
    assert_eq!(wasm, FALLBACK_EXPECTED, "WASM 应走撤载路径");
    assert_eq!(
        stderr(&wasm_build).trim_end_matches('\n').replace("\r\n", "\n"),
        WITHDRAW_WARNING,
        "WASM 撤载警告文本不一致"
    );
}
