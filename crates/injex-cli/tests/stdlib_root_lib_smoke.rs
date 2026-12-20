//! 批次 0：标准库最小根库 dll.ixlib 三端对拍。
//!
//! 只使用既有“库 = 宏包装内建”机制：`injex build --lib tests/libsrc/dll.ix` 产出 dll.ixlib，
//! 消费者 `import "dll";` 后按 `dll::math_/str_/int_` 宏名前缀调用。
//! 不引入新语法、不新开 dispatch、不要求 .ixlib 含可执行代码。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const EXPECTED: &str = "3.250000\n2.000000\n3\nhi\n42\n7";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-stdlib-root-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn isolated_home() -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-stdlib-root-home-{}", std::process::id()));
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

fn build_root_lib(lib_dir: &Path) {
    let src = repo_root().join("tests").join("libsrc").join("dll.ix");
    assert!(src.is_file(), "缺少标准库根库源 {}", src.display());
    let out = lib_dir.join("dll.ixlib");
    let result = cli()
        .args(["build", "--lib", src.to_str().unwrap(), "-o", out.to_str().unwrap()])
        .output()
        .expect("injex build --lib 应成功");
    ok(&result, "构建 dll.ixlib");
    assert!(out.is_file(), "未生成 dll.ixlib");
}

#[test]
fn stdlib_root_lib_runs_on_all_backends() {
    let work = temp_dir("e2e");
    let lib_dir = work.join("lib");
    std::fs::create_dir_all(&lib_dir).unwrap();
    build_root_lib(&lib_dir);

    let fixture = repo_root().join("examples").join("12_stdlib_root.ix");
    assert!(fixture.is_file(), "缺少消费样例 {}", fixture.display());
    let fixture = fixture.to_str().unwrap();
    let lib = lib_dir.to_str().unwrap();

    let interpreted = ok(
        &cli().args(["run", fixture, "--lib-path", lib]).output().expect("run 应成功"),
        "解释器 run",
    );

    let exe = work.join(format!("stdlib_root{}", std::env::consts::EXE_SUFFIX));
    let build_native = cli()
        .args([
            "build",
            fixture,
            "-m",
            native_mode(),
            "-o",
            exe.to_str().unwrap(),
            "--lib-path",
            lib,
        ])
        .output()
        .expect("原生 build 应成功");
    ok(&build_native, "原生 build");
    let native = ok(&Command::new(&exe).output().expect("原生产物应运行"), "原生产物");

    let pkg = work.join("stdlib_root.injx");
    let build_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", lib])
        .output()
        .expect("pkg build 应成功");
    ok(&build_pkg, "pkg build");
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "injx 包",
    );

    for (name, out) in [("解释器", interpreted), ("原生后端", native), ("WASM 后端", wasm)] {
        assert_eq!(norm(&out), EXPECTED, "{} 输出字节不一致", name);
    }
}
