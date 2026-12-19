//! ISSUE-16 回归：异常匹配位图位移改用异常类序号（根因修复）。
//!
//! - 位图位位置是异常类序号（0..N-1），不是 struct 全局下标；struct id 与序号不同的
//!   异常类（如 prelude 的 UnsupportedPlatform：id 9 / 序号 7）三端 catch 必须一致。
//! - struct 总数 > 64 时编译期显式失败（InvalidArgument），替代静默越界写。
//! - 53/54 边界：10 prelude + N 个普通 struct + `class Boom : Error`。
//!   N=53 → 总 64，三端通过；N=54 → 总 65，三端均拒绝。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-exc-bits-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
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

fn norm(s: &str) -> String {
    s.replace("\r\n", "\n")
}

/// 生成 `N` 个普通 struct + `class Boom : Error` + try/catch 的夹具。
fn write_boundary_fixture(dir: &Path, n: usize) -> PathBuf {
    let mut src = String::new();
    for i in 1..=n {
        src.push_str(&format!("struct P{i} {{ f: i32 }}\n"));
    }
    src.push_str("class Boom : Error { code: i32 }\n");
    src.push_str(
        "fn main() {\n\
             try {\n\
                 throw Boom { code: 7, message: \"x\" };\n\
             } catch e: Boom {\n\
                 print(\"caught-boom\", e.code);\n\
             } catch e: Error {\n\
                 print(\"wrong-handler\");\n\
             }\n\
             print(\"done\");\n\
         }\n",
    );
    let file = dir.join(format!("boundary_{n}.ix"));
    std::fs::write(&file, src).unwrap();
    file
}

const BOUNDARY_EXPECTED: &str = "caught-boom 7\ndone\n";

#[test]
fn struct_count_64_passes_three_backends() {
    // 10 prelude + 53 普通 struct + Boom = 64 → 位图表 64 行，恰好落满 300032~300544。
    let work = temp_dir("pass64");
    let fixture = write_boundary_fixture(&work, 53);
    let fixture = fixture.to_str().unwrap();

    let interp = ok(&run_cli(&["run", fixture]), "解释器 run（64 struct）");
    assert_eq!(norm(&interp), BOUNDARY_EXPECTED, "解释器输出错误: {}", interp);

    let pkg = work.join("boundary.injx");
    ok(&run_cli(&["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()]), "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime",
    );
    assert_eq!(norm(&wasm), BOUNDARY_EXPECTED, "wasm 输出错误: {}", wasm);

    let exe = work.join(format!("boundary{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&["build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap()]),
        "native build",
    );
    let native = ok(&Command::new(&exe).output().expect("原生产物应可运行"), "native 产物");
    assert_eq!(norm(&native), BOUNDARY_EXPECTED, "native 输出错误: {}", native);
}

#[test]
fn struct_count_65_fails_explicitly_three_backends() {
    // 10 prelude + 54 普通 struct + Boom = 65 → 编译期显式 InvalidArgument，三端均拒绝。
    let work = temp_dir("fail65");
    let fixture = write_boundary_fixture(&work, 54);
    let fixture = fixture.to_str().unwrap();

    let run = run_cli(&["run", fixture]);
    assert!(!run.status.success(), "解释器应在 65 struct 时显式失败");
    let run_err = String::from_utf8_lossy(&run.stderr);
    assert!(run_err.contains("InvalidArgument"), "run 错误应含 InvalidArgument: {}", run_err);
    assert!(run_err.contains("超过 64"), "run 错误应含超限说明: {}", run_err);
    assert!(!run_err.contains("panicked"), "不得 panic，须显式失败: {}", run_err);

    let pkg = work.join("boundary.injx");
    let build_pkg = run_cli(&["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()]);
    assert!(!build_pkg.status.success(), "wasm 编译应在 65 struct 时显式失败");
    let pkg_err = String::from_utf8_lossy(&build_pkg.stderr);
    assert!(pkg_err.contains("InvalidArgument"), "pkg 错误应含 InvalidArgument: {}", pkg_err);
    assert!(!pkg_err.contains("panicked"), "不得 panic，须显式失败: {}", pkg_err);

    let exe = work.join(format!("boundary{}", std::env::consts::EXE_SUFFIX));
    let build_exe = run_cli(&["build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap()]);
    assert!(!build_exe.status.success(), "native 编译应在 65 struct 时显式失败");
    let exe_err = String::from_utf8_lossy(&build_exe.stderr);
    assert!(exe_err.contains("InvalidArgument"), "native 错误应含 InvalidArgument: {}", exe_err);
    assert!(!exe_err.contains("panicked"), "不得 panic，须显式失败: {}", exe_err);
}

#[test]
fn exception_ordinal_differs_from_struct_id_three_backends() {
    // UnsupportedPlatform 的 struct id 为 9，但异常类序号为 7；InvalidArgument 经宿主
    // 错误槽写入 ERR_TYPE（struct id 6，序号 6）。位图位移用序号，三端 catch 必须一致。
    let work = temp_dir("ordinal");
    let fixture = work.join("ordinal.ix");
    std::fs::write(
        &fixture,
        r##"fn main() {
    try {
        throw UnsupportedPlatform { message: "plat" };
    } catch e: UnsupportedPlatform {
        print("caught-plat", e.message);
    } catch e: Error {
        print("wrong-handler");
    }
    try {
        let v: Vec<string> = ["a"];
        let x: string = v.get(5);
        print("no-catch", x);
    } catch e: InvalidArgument {
        print("caught-invalid-argument");
    }
    print("done");
}
"##,
    )
    .unwrap();
    let fixture = fixture.to_str().unwrap();
    const EXPECTED: &str = "caught-plat plat\ncaught-invalid-argument\ndone\n";

    let interp = ok(&run_cli(&["run", fixture]), "解释器 run ordinal.ix");
    assert_eq!(norm(&interp), EXPECTED, "解释器输出错误: {}", interp);

    let pkg = work.join("ordinal.injx");
    ok(&run_cli(&["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()]), "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime",
    );
    assert_eq!(norm(&wasm), EXPECTED, "wasm 输出错误: {}", wasm);

    let exe = work.join(format!("ordinal{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&["build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap()]),
        "native build",
    );
    let native = ok(&Command::new(&exe).output().expect("原生产物应可运行"), "native 产物");
    assert_eq!(norm(&native), EXPECTED, "native 输出错误: {}", native);
}
