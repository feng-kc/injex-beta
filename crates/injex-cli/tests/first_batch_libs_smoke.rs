//! 第一批 A 类纯宏库端到端：sort / simpletable / plans / stream / protocol。
//!
//! 5 个库源都只含 `macro_rules!`，.ix 源码天然承载宏；消费者直接复用
//! `examples/11_first_batch_libs.ix`，通过 `--lib-path <repo>/libs` 让 5 个库可见。
//! 解释器 / native（exe/macho/elf）/ WASM（pkg + injex-runtime）三后端输出逐字节一致。

use std::path::PathBuf;
use std::process::{Command, Output};

/// 示例逐行输出，按示例计算：
/// 排序 1 2 5 9；表格行 alice:A 与单元格 bob；计划 compile/run；
/// map 2/8；filter 3/4；reduce 10；单值包 [1,1,7]；数对包与 payload 4。
const EXPECTED: &str = "1 2 5 9\n\
                        alice:A\n\
                        bob\n\
                        compile\n\
                        run\n\
                        2 8\n\
                        3 4\n\
                        10\n\
                        1 1 7\n\
                        2 2 4\n";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "injex-first-batch-libs-{}-{}",
        tag,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// `build --lib` 与 `run` 都可能触达全局缓存；隔离 HOME/USERPROFILE。
fn e2e_home() -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "injex-first-batch-libs-home-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .env("HOME", e2e_home())
        .env("USERPROFILE", e2e_home())
        .args(args)
        .output()
        .expect("运行 injex 二进制应成功")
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

/// native 在 Windows 下把 `\n` 写成 `\r\n`；统一换行后按字节对比。
fn norm(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// 原生后端按宿主平台选择构建模式：`-m exe` 产出 MSVC COFF 对象，只能在 Windows 链接。
fn native_build_mode() -> &'static str {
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

/// 源码库根目录：分层 import `macro/<lib>` 按同一层级查找。
fn libs_root() -> PathBuf {
    repo_root().join("libs")
}

#[test]
fn first_batch_libraries_three_backends() {
    let work = temp_dir("e2e");
    let libs = libs_root();

    // 消费者直接复用第一批宏库示例；它只依赖这 5 个 .ix 源码库。
    let fixture = repo_root().join("examples").join("11_first_batch_libs.ix");
    assert!(fixture.is_file(), "缺少示例 {}", fixture.display());

    // 解释器路径。
    let out = run_cli(&[
        "run",
        fixture.to_str().unwrap(),
        "--lib-path",
        libs.to_str().unwrap(),
    ]);
    let interp = ok(&out, "解释器 run 11_first_batch_libs.ix");
    assert_eq!(norm(&interp), EXPECTED, "解释器输出错误: {}", interp);

    // 原生后端：构建后直接执行产物。
    let exe = work.join(format!("first_batch_main{}", std::env::consts::EXE_SUFFIX));
    let build_native = run_cli(&[
        "build",
        fixture.to_str().unwrap(),
        "-m",
        native_build_mode(),
        "-o",
        exe.to_str().unwrap(),
        "--lib-path",
        libs.to_str().unwrap(),
    ]);
    ok(&build_native, "原生后端 build");
    let native = ok(
        &Command::new(&exe).output().expect("原生产物应可运行"),
        "原生产物",
    );

    // WASM 包：经 injex-runtime 执行。
    let pkg = work.join("first_batch_main.injx");
    let build_pkg = run_cli(&[
        "build",
        fixture.to_str().unwrap(),
        "-m",
        "pkg",
        "-o",
        pkg.to_str().unwrap(),
        "--lib-path",
        libs.to_str().unwrap(),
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
}
