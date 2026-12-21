//! 源码库导出面扩展三端对拍：struct 构造、字段读、impl 方法、const。
//! 本地同名符号优先，并以事实性警告列出被跳过的库项。

use std::path::PathBuf;
use std::process::{Command, Output};

const EXPECTED: &str = "1\n3\n9\n10";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-source-exports-{}-{}", tag, std::process::id()));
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
    let home = temp_dir("home");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_injex"));
    cmd.env("HOME", &home).env("USERPROFILE", &home);
    cmd
}

fn lib_dir() -> PathBuf {
    repo_root().join("tests").join("libsrc")
}

#[test]
fn source_library_exports_match_three_backends() {
    let work = temp_dir("e2e");
    let fixture = repo_root().join("tests").join("exported_types_use.ix");
    let lib = lib_dir();
    let interp = norm(&ok(
        &cli()
            .args(["run", fixture.to_str().unwrap(), "--lib-path", lib.to_str().unwrap()])
            .output()
            .expect("run 应成功"),
        "解释器",
    ));
    assert_eq!(interp, EXPECTED, "解释器输出不一致");

    let exe = work.join(format!("source_exports{}", std::env::consts::EXE_SUFFIX));
    ok(
        &cli()
            .args([
                "build", fixture.to_str().unwrap(), "-m", native_mode(),
                "-o", exe.to_str().unwrap(), "--lib-path", lib.to_str().unwrap(),
            ])
            .output()
            .expect("原生 build 应成功"),
        "原生 build",
    );
    let native = norm(&ok(&Command::new(&exe).output().expect("原生产物应运行"), "原生产物"));
    assert_eq!(native, EXPECTED, "原生后端输出不一致");

    let pkg = work.join("source_exports.injx");
    ok(
        &cli()
            .args([
                "build", fixture.to_str().unwrap(), "-m", "pkg",
                "-o", pkg.to_str().unwrap(), "--lib-path", lib.to_str().unwrap(),
            ])
            .output()
            .expect("pkg build 应成功"),
        "pkg build",
    );
    let wasm = norm(&ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "injx 包",
    ));
    assert_eq!(wasm, EXPECTED, "WASM 后端输出不一致");
}

#[test]
fn local_name_wins_with_fact_warning() {
    let work = temp_dir("conflict");
    let src = work.join("main.ix");
    std::fs::write(
        &src,
        "import \"exported_types\";\n\
         struct Point { x: i32 }\n\
         fn main() { let p: Point = Point { x: 7 }; print(p.x); }\n",
    )
    .unwrap();

    let out = cli()
        .args(["run", src.to_str().unwrap(), "--lib-path", lib_dir().to_str().unwrap()])
        .output()
        .expect("run 应成功");
    let stdout = norm(&ok(&out, "本地优先 run"));
    assert_eq!(stdout, "7", "本地 struct 应优先");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("exported_types"), "警告应含库名: {}", stderr);
    assert!(stderr.contains("struct Point"), "警告应含冲突名: {}", stderr);
    assert!(stderr.contains("已跳过"), "警告应说明动作: {}", stderr);
    assert!(!stderr.contains("请"), "诊断不应含手工建议: {}", stderr);
}
