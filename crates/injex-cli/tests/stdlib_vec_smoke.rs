//! 批次 2：Vec 容器工具三端对拍（i32 特化，无闭包）。
//! map/filter/reduce 需要函数值传参，按任务书前置检查砍掉并登记挂账。

use std::path::PathBuf;
use std::process::{Command, Output};

const EXPECTED: &str = "4 3 2 1\ntrue\nfalse\n2\n-1";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-stdlib-vec-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn isolated_home() -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-stdlib-vec-home-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn cli() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_injex"));
    cmd.env("HOME", isolated_home()).env("USERPROFILE", isolated_home());
    cmd
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{}: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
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

#[test]
fn vec_tools_match_three_backends() {
    let work = temp_dir("e2e");
    let lib_dir = work.join("lib");
    std::fs::create_dir_all(&lib_dir).unwrap();

    let lib_src = repo_root().join("tests").join("libsrc").join("dll.ix");
    let lib_out = lib_dir.join("dll.ixlib");
    ok(
        &cli()
            .args(["build", "--lib", lib_src.to_str().unwrap(), "-o", lib_out.to_str().unwrap()])
            .output()
            .expect("injex build --lib 应成功"),
        "构建 dll.ixlib",
    );

    let fixture = repo_root().join("examples").join("15_stdlib_vec.ix");
    let fixture = fixture.to_str().unwrap();
    let lib = lib_dir.to_str().unwrap();

    let interpreted = norm(&ok(
        &cli().args(["run", fixture, "--lib-path", lib]).output().expect("run 应成功"),
        "解释器 run",
    ));

    let exe = work.join(format!("stdlib_vec{}", std::env::consts::EXE_SUFFIX));
    ok(
        &cli()
            .args([
                "build", fixture, "-m", native_mode(), "-o", exe.to_str().unwrap(),
                "--lib-path", lib,
            ])
            .output()
            .expect("原生 build 应成功"),
        "原生 build",
    );
    let native = norm(&ok(
        &Command::new(&exe).output().expect("原生产物应运行"),
        "原生产物",
    ));

    let pkg = work.join("stdlib_vec.injx");
    ok(
        &cli()
            .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", lib])
            .output()
            .expect("pkg build 应成功"),
        "pkg build",
    );
    let wasm = norm(&ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "injx 包",
    ));

    for (name, out) in [("解释器", interpreted), ("原生后端", native), ("WASM 后端", wasm)] {
        assert_eq!(out, EXPECTED, "{} 输出字节不一致", name);
    }
}
