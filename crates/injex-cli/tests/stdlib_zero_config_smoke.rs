//! 发布包零配置 import 三端对拍。
//!
//! 模拟解压后的编译器目录：把 injex/injex-runtime 复制到临时根，
//! 把 libs/macro/*.ix 预构建到 <root>/libs/macro/*.ixlib，
//! 再从另一个工作目录运行消费者，全程不传 --lib-path。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const LIBS: &[&str] = &[
    "math", "str", "intutil", "vec", "fmt", "text",
    "sort", "simpletable", "plans", "stream", "protocol",
];

const EXPECTED: &str = "3.250000\n\
1.500000\n\
3\n\
bcd\n\
abcd\n\
a+b+c\n\
7\n\
9\n\
4 3 2 1\n\
true\n\
2\n\
ABC\n\
x=2 p=P(9)";

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-stdlib-zero-{}-{}", tag, std::process::id()));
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

fn cli_at(compiler: &Path, home: &Path, cwd: &Path) -> Command {
    let mut cmd = Command::new(compiler);
    cmd.env("HOME", home).env("USERPROFILE", home).current_dir(cwd);
    cmd
}

fn build_packaged_libs(root: &Path, home: &Path, cwd: &Path) {
    let compiler = root.join(format!("injex{}", std::env::consts::EXE_SUFFIX));
    let macro_dir = root.join("libs").join("macro");
    std::fs::create_dir_all(&macro_dir).unwrap();
    for lib in LIBS {
        let src = repo_root().join("libs").join("macro").join(format!("{}.ix", lib));
        assert!(src.is_file(), "缺少库源 {}", src.display());
        let out = macro_dir.join(format!("{}.ixlib", lib));
        let result = cli_at(&compiler, home, cwd)
            .args(["build", "--lib", src.to_str().unwrap(), "-o", out.to_str().unwrap()])
            .output()
            .expect("build --lib 应成功");
        ok(&result, &format!("预构建 {}", lib));
        assert!(out.is_file(), "未生成 {}", out.display());
    }
}

#[test]
fn zero_config_libs_three_backends() {
    let root = temp_dir("root");
    let home = temp_dir("home");
    let cwd = temp_dir("cwd");

    let compiler = root.join(format!("injex{}", std::env::consts::EXE_SUFFIX));
    let runtime = root.join(format!("injex-runtime{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_injex"), &compiler).unwrap();
    std::fs::copy(
        PathBuf::from(env!("CARGO_BIN_EXE_injex"))
            .parent()
            .unwrap()
            .join(format!("injex-runtime{}", std::env::consts::EXE_SUFFIX)),
        &runtime,
    )
    .unwrap();

    build_packaged_libs(&root, &home, &cwd);

    let fixture = repo_root().join("examples").join("17_stdlib_zero_config.ix");
    let fixture = fixture.to_str().unwrap();

    let interpreted = norm(&ok(
        &cli_at(&compiler, &home, &cwd)
            .args(["run", fixture])
            .output()
            .expect("run 应成功"),
        "解释器 run",
    ));

    let exe = root.join(format!("zero_main{}", std::env::consts::EXE_SUFFIX));
    let build_native = cli_at(&compiler, &home, &cwd)
        .args(["build", fixture, "-m", native_mode(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("原生 build 应成功");
    ok(&build_native, "原生 build");
    let native = norm(&ok(
        &Command::new(&exe).output().expect("原生产物应运行"),
        "原生产物",
    ));

    let pkg = root.join("zero_main.injx");
    let build_pkg = cli_at(&compiler, &home, &cwd)
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("pkg build 应成功");
    ok(&build_pkg, "pkg build");
    let wasm = norm(&ok(
        &Command::new(&runtime).current_dir(&cwd).arg(&pkg).output().expect("injx 包应运行"),
        "injx 包",
    ));

    for (name, out) in [("解释器", interpreted), ("原生后端", native), ("WASM 后端", wasm)] {
        assert_eq!(out, EXPECTED, "{} 零配置输出不一致", name);
    }
}
