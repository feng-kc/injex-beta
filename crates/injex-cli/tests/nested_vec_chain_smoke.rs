//! `Vec<Vec<T>>` 链式方法推断的三后端验收。
//!
//! 方案 A 修复 parser 的 `infer_type` 后，`rows.get(0).len()` 与
//! `rows.get(0).get(1)` 应能解析，且解释器/native/wasm 输出一致。

use std::path::PathBuf;
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(args)
        .output()
        .expect("运行 injex 二进制应成功")
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{}: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn runtime_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_injex"))
        .parent()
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

const EXPECTED: &str = "2\nbb\nccc\n";

#[test]
fn nested_vec_chain_matches_across_backends() {
    let fixture = repo_root().join("tests").join("nested_vec_chain.ix");
    assert!(fixture.is_file(), "缺少夹具 {}", fixture.display());
    let fixture = fixture.to_str().unwrap();

    let interp = ok(&run_cli(&["run", fixture]), "解释器 run nested_vec_chain.ix");
    assert_eq!(normalize(&interp), EXPECTED, "解释器输出错误: {}", interp);

    let dir = std::env::temp_dir().join(format!("injex-nested-vec-chain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let pkg = dir.join("nested_vec_chain.injx");
    let build_pkg = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("生成 wasm 包应成功");
    ok(&build_pkg, "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime",
    );

    let exe = dir.join(format!("nested_vec_chain{}", std::env::consts::EXE_SUFFIX));
    let build_native = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("生成 native 产物应成功");
    ok(&build_native, "native build");
    let native = ok(
        &Command::new(&exe).output().expect("native 产物应运行"),
        "native 产物",
    );

    assert_eq!(normalize(&wasm), EXPECTED, "wasm 输出与解释器不一致");
    assert_eq!(normalize(&native), EXPECTED, "native 输出与解释器不一致");
}
