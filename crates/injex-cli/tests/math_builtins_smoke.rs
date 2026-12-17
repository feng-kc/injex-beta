//! math_* 内建三后端对拍：解释器 / 原生（libm）/ WASM（injex_math import）。
//!
//! 打印沿用 f64 固定 6 位约定，三端逐字节一致。

use std::path::PathBuf;
use std::process::{Command, Output};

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

fn run_src(tag: &str, src: &str, extra: &[&str]) -> Output {
    let dir = std::env::temp_dir().join(format!("injex-math-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_injex"));
    cmd.arg("run");
    for a in extra {
        cmd.arg(a);
    }
    cmd.arg(&file).output().expect("运行 injex 应成功")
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

#[test]
fn math_builtins_match_across_backends() {
    let src = "fn main() {\n\
                 print(math_sqrt(9.0));\n\
                 print(math_pow(2.0, 3.0));\n\
                 print(math_abs(-2.5));\n\
                 print(math_floor(2.9));\n\
                 print(math_ceil(2.1));\n\
                 print(math_sin(0.0));\n\
                 print(math_cos(0.0));\n\
                 print(math_tan(0.0));\n\
               }\n";
    let expected = "3.000000\n\
                    8.000000\n\
                    2.500000\n\
                    2.000000\n\
                    3.000000\n\
                    0.000000\n\
                    1.000000\n\
                    0.000000";

    let interp = ok(&run_src("interp", src, &[]), "解释器");
    assert_eq!(interp.trim(), expected, "解释器输出错误: {}", interp);

    let dir = std::env::temp_dir().join(format!("injex-math-backends-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();

    let exe = dir.join(format!("main{}", std::env::consts::EXE_SUFFIX));
    let build_native = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args([
            "build",
            file.to_str().unwrap(),
            "-m",
            native_build_mode(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("原生后端 build 应成功");
    ok(&build_native, "原生后端 build");
    let native = ok(
        &Command::new(&exe).output().expect("原生产物应可运行"),
        "原生产物",
    );

    let pkg = dir.join("main.injx");
    let build_pkg = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args([
            "build",
            file.to_str().unwrap(),
            "-m",
            "pkg",
            "-o",
            pkg.to_str().unwrap(),
        ])
        .output()
        .expect("build -m pkg 应成功");
    ok(&build_pkg, "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin())
            .arg(&pkg)
            .output()
            .expect("injx 包应可运行"),
        "injx 包",
    );

    let norm = |s: &str| s.replace("\r\n", "\n");
    assert_eq!(
        norm(native.trim()),
        expected,
        "原生后端输出错误: {}",
        native
    );
    assert_eq!(norm(wasm.trim()), expected, "WASM 包输出错误: {}", wasm);
}

#[test]
fn math_builtin_wrong_arg_type_fails_clearly() {
    // i32 字面量不应隐式转换为 f64；静态检查与解释器动态检查必须给出带函数名的诊断。
    let src = "fn main() { print(math_sqrt(9)); }";
    for extra in [&[][..], &["--no-typecheck"][..]] {
        let out = run_src("bad-arg", src, extra);
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success(), "错误类型应导致失败: {}", stderr);
        assert!(stderr.contains("math_sqrt"), "诊断应含函数名: {}", stderr);
        assert!(stderr.contains("f64"), "诊断应说明需要 f64: {}", stderr);
        assert!(!stderr.contains("panicked"), "不应 panic: {}", stderr);
    }
}
