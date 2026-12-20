//! 批次 1：纯函数标准库逐函数三端对拍与边界负例。
//!
//! 所有函数由 dll.ixlib 的宏包装既有内建/语句模板实现，不新增内建、不新开 dispatch。
//! 需要输出变量的宏沿用既有 stream.ixlib 模板；错误走可 catch 的 InvalidArgument。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const POSITIVE_EXPECTED: &str = "3.250000\n\
3.000000\n\
8.000000\n\
2.000000\n\
3.000000\n\
1.500000\n\
2.500000\n\
3.000000\n\
-2.000000\n\
1.000000\n\
-1.000000\n\
0.000000\n\
3\n\
bcd\n\
abcd\n\
hi\n\
ABC\n\
abc\n\
true\n\
a+b+c\n\
a,b,c\n\
3\n\
true\n\
true\n\
42\n\
7\n\
9";

const NEGATIVE_EXPECTED: &str = "abs_min\nparse_bad\nsubstring_oob";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-stdlib-pure-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn isolated_home() -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-stdlib-pure-home-{}", std::process::id()));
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
    let out = lib_dir.join("dll.ixlib");
    let result = cli()
        .args(["build", "--lib", src.to_str().unwrap(), "-o", out.to_str().unwrap()])
        .output()
        .expect("injex build --lib 应成功");
    ok(&result, "构建 dll.ixlib");
    assert!(out.is_file(), "未生成 dll.ixlib");
}

fn three_backends(work: &Path, lib_dir: &Path, example: &str, tag: &str) -> (String, String, String) {
    let fixture = repo_root().join("examples").join(example);
    assert!(fixture.is_file(), "缺少样例 {}", fixture.display());
    let fixture = fixture.to_str().unwrap();
    let lib = lib_dir.to_str().unwrap();

    let interpreted = norm(&ok(
        &cli().args(["run", fixture, "--lib-path", lib]).output().expect("run 应成功"),
        &format!("{} 解释器", tag),
    ));

    let exe = work.join(format!("{}{}", tag, std::env::consts::EXE_SUFFIX));
    let build_native = cli()
        .args([
            "build", fixture, "-m", native_mode(), "-o", exe.to_str().unwrap(),
            "--lib-path", lib,
        ])
        .output()
        .expect("原生 build 应成功");
    ok(&build_native, &format!("{} 原生 build", tag));
    let native = norm(&ok(
        &Command::new(&exe).output().expect("原生产物应运行"),
        &format!("{} 原生产物", tag),
    ));

    let pkg = work.join(format!("{}.injx", tag));
    let build_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", lib])
        .output()
        .expect("pkg build 应成功");
    ok(&build_pkg, &format!("{} pkg build", tag));
    let wasm = norm(&ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        &format!("{} injx 包", tag),
    ));

    (interpreted, native, wasm)
}

fn assert_three(actual: &(String, String, String), expected: &str, tag: &str) {
    assert_eq!(actual.0, expected, "{} 解释器输出不一致", tag);
    assert_eq!(actual.1, expected, "{} 原生后端输出不一致", tag);
    assert_eq!(actual.2, expected, "{} WASM 后端输出不一致", tag);
}

#[test]
fn pure_stdlib_functions_match_three_backends() {
    let work = temp_dir("pure");
    let lib_dir = work.join("lib");
    std::fs::create_dir_all(&lib_dir).unwrap();
    build_root_lib(&lib_dir);

    let positive = three_backends(&work, &lib_dir, "13_stdlib_pure.ix", "pure");
    assert_three(&positive, POSITIVE_EXPECTED, "纯函数正例");
}

#[test]
fn pure_stdlib_boundary_errors_match_three_backends() {
    let work = temp_dir("neg");
    let lib_dir = work.join("lib");
    std::fs::create_dir_all(&lib_dir).unwrap();
    build_root_lib(&lib_dir);

    let negative = three_backends(&work, &lib_dir, "14_stdlib_pure_neg.ix", "neg");
    assert_three(&negative, NEGATIVE_EXPECTED, "边界负例");
}
