//! macro/math.ixlib 端到端：库 = 宏包装内建的第一个样板。
//!
//! 库源 `libs/macro/math.ix` 只导出纯宏（展开为 math_* 内建调用），
//! 真实 CLI `injex build --lib` 打包为 .ixlib 后，消费者 `tests/maths_lib_use.ix`
//! 以限定名调用；解释器 / native / WASM 三后端输出逐字节一致（换行统一后）。
//! verbose 日志走 stderr，不污染 stdout；构建时不加 --verbose。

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
    let p = std::env::temp_dir().join(format!(
        "injex-maths-lib-smoke-{}-{}",
        tag,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// `build --lib` 会写全局缓存；把子进程 HOME 重定向到临时目录，避免污染真实用户目录。
fn e2e_home() -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-maths-lib-smoke-home-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn runtime_bin() -> PathBuf {
    let cli = PathBuf::from(env!("CARGO_BIN_EXE_injex"));
    cli.parent()
        .unwrap()
        .join(format!("injex-runtime{}", std::env::consts::EXE_SUFFIX))
}

/// 原生后端按宿主平台选择构建模式：`-m exe` 产出 MSVC COFF 对象，只能在 Windows 链接。
fn native_build_mode() -> &'static str {
    match std::env::consts::OS {
        "windows" => "exe",
        "macos" => "macho",
        _ => "elf",
    }
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .env("HOME", e2e_home())
        .env("USERPROFILE", e2e_home())
        .args(args)
        .output()
        .expect("运行 injex 二进制应成功")
}

/// 用真实 CLI 把 `libs/macro/math.ix` 打包为 `<dir>/macro/math.ixlib`。
fn build_library_via_cli(dir: &Path) -> PathBuf {
    let macro_dir = dir.join("macro");
    std::fs::create_dir_all(&macro_dir).unwrap();
    let src = repo_root().join("libs").join("macro").join("math.ix");
    assert!(src.exists(), "缺少库源夹具 {}", src.display());
    let out = macro_dir.join("math.ixlib");
    let result = run_cli(&[
        "build",
        "--lib",
        src.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    ok(&result, "injex build --lib math");
    assert!(out.is_file(), "未生成 {}", out.display());
    out
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "{}: stdout={}, stderr={}",
        ctx,
        stdout,
        stderr
    );
    stdout
}

/// native 在 Windows 下把 `\n` 写成 `\r\n`；统一换行后三后端按字节对比。
fn norm(s: &str) -> String {
    s.replace("\r\n", "\n")
}

const EXPECTED: &str = "3.000000\n\
                        8.000000\n\
                        2.500000\n\
                        2.000000\n\
                        3.000000\n\
                        0.000000\n\
                        1.000000\n\
                        0.000000\n";

#[test]
fn maths_lib_macro_wrapping_builtins_end_to_end() {
    let lib_dir = temp_dir("lib");
    let lib_path = build_library_via_cli(&lib_dir);
    let fixture = repo_root().join("tests").join("maths_lib_use.ix");
    assert!(fixture.exists(), "缺少消费者夹具 {}", fixture.display());

    // 解释器路径：唯一加 --verbose 的一次，日志只走 stderr。
    let out = run_cli(&[
        "run",
        fixture.to_str().unwrap(),
        "--lib-path",
        lib_dir.to_str().unwrap(),
        "--verbose",
    ]);
    let interp = ok(&out, "解释器 run maths_lib_use.ix");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(norm(&interp), EXPECTED, "解释器输出错误: {}", interp);
    assert!(
        stderr.contains("已装载库 'math'") && stderr.contains("math.ixlib"),
        "verbose 日志未含库名/来源路径: stderr={}",
        stderr
    );

    // 原生后端：构建不带 --verbose，产物直接执行。
    let exe = lib_dir.join(format!("maths_main{}", std::env::consts::EXE_SUFFIX));
    let build_native = run_cli(&[
        "build",
        fixture.to_str().unwrap(),
        "-m",
        native_build_mode(),
        "-o",
        exe.to_str().unwrap(),
        "--lib-path",
        lib_dir.to_str().unwrap(),
    ]);
    ok(&build_native, "原生后端 build");
    let native = ok(
        &Command::new(&exe).output().expect("原生产物应可运行"),
        "原生产物",
    );

    // WASM 包：经 injex-runtime 执行。
    let pkg = lib_dir.join("maths_main.injx");
    let build_pkg = run_cli(&[
        "build",
        fixture.to_str().unwrap(),
        "-m",
        "pkg",
        "-o",
        pkg.to_str().unwrap(),
        "--lib-path",
        lib_dir.to_str().unwrap(),
    ]);
    ok(&build_pkg, "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin())
            .arg(&pkg)
            .output()
            .expect("injx 包应可运行"),
        "injx 包",
    );

    assert_eq!(norm(&native), EXPECTED, "原生后端输出错误: {}", native);
    assert_eq!(norm(&wasm), EXPECTED, "WASM 包输出错误: {}", wasm);
    assert_eq!(norm(&interp), norm(&native), "解释器与原生后端输出不一致");
    assert_eq!(norm(&interp), norm(&wasm), "解释器与 WASM 后端输出不一致");
    assert!(lib_path.exists());
}
