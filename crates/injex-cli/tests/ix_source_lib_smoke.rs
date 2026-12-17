//! `.ix` 源码库端到端：函数体分发的正式形态。
//!
//! 库源 `tests/libsrc/sourcecalc.ix` 只含顶层 `fn`（无宏、无 struct/class）。
//! CLI 在 `import "sourcecalc";` 时直接解析该 `.ix` 为 AST，注入消费者程序：
//! 顶层 fn 保留原名供库内未限定互相调用，再各生成一个 `sourcecalc::<fn>` 包装函数
//! 供消费者以 `sourcecalc::add(...)` 等限定名调用。
//! 解释器 / native / WASM 三后端输出逐字节一致（换行统一后）。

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
        "injex-ix-source-lib-smoke-{}-{}",
        tag,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// `build -m pkg` 不写全局缓存，但子进程 HOME 仍重定向到临时目录以隔离用户环境。
fn e2e_home() -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-ix-source-lib-home-{}", std::process::id()));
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

const CONSUMER: &str = "import \"sourcecalc\";\n\
                        fn main() {\n\
                          print(sourcecalc::add(2, 3));\n\
                          print(sourcecalc::mul(4, 5));\n\
                          print(sourcecalc::add_twice(10));\n\
                        }\n";

const EXPECTED: &str = "5\n20\n12\n";

/// 写入消费者夹具到临时目录，返回其路径。
fn write_consumer(dir: &Path) -> PathBuf {
    let file = dir.join("sourcecalc_use.ix");
    std::fs::write(&file, CONSUMER).unwrap();
    file
}

#[test]
fn ix_source_lib_three_backends() {
    let work = temp_dir("e2e");
    let fixture = write_consumer(&work);
    let lib_dir = repo_root().join("tests").join("libsrc");
    assert!(
        lib_dir.join("sourcecalc.ix").is_file(),
        "缺少源码库夹具 {}",
        lib_dir.join("sourcecalc.ix").display()
    );

    // 解释器路径：唯一加 --verbose 的一次，日志只走 stderr。
    let out = run_cli(&[
        "run",
        fixture.to_str().unwrap(),
        "--lib-path",
        lib_dir.to_str().unwrap(),
        "--verbose",
    ]);
    let interp = ok(&out, "解释器 run（源码库）");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(norm(&interp), EXPECTED, "解释器输出错误: {}", interp);
    assert!(
        stderr.contains("sourcecalc") && stderr.contains("sourcecalc.ix"),
        "verbose 日志应含源码库名与 .ix 路径: stderr={}",
        stderr
    );

    // 原生后端：构建不带 --verbose，产物直接执行。
    let exe = work.join(format!("sourcecalc_main{}", std::env::consts::EXE_SUFFIX));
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
    ok(&build_native, "原生后端 build（源码库）");
    let native = ok(
        &Command::new(&exe).output().expect("原生产物应可运行"),
        "原生产物",
    );

    // WASM 包：经 injex-runtime 执行。
    let pkg = work.join("sourcecalc_main.injx");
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
    ok(&build_pkg, "build -m pkg（源码库）");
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
