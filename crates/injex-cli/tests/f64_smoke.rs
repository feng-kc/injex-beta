//! f64 编译器级完整特性（本轮：字面量/变量/参数/返回/算术/比较/print）三后端对拍。
//!
//! 打印约定：解释器 `format!("{:.6}")`、native `printf("%.6f")`、wasm 手写
//! 定点格式化，三端逐字节一致，统一固定 6 位小数。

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

fn run_src(tag: &str, src: &str) -> Output {
    let dir = std::env::temp_dir().join(format!("injex-f64-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("run")
        .arg(&file)
        .output()
        .expect("运行 injex 应成功")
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
fn f64_literals_vars_params_returns_arithmetic_comparisons_print_match_across_backends() {
    let src = "const K: f64 = 1.5;\n\
               fn add(a: f64, b: double) -> f64 { return a + b; }\n\
               fn scale(x: float) -> double { return x * 2.0; }\n\
               fn main() {\n\
                 let a: f64 = 1.5;\n\
                 let b: float = -2.25;\n\
                 let c: double = 1e3;\n\
                 let d: f64 = 1.5e-2;\n\
                 print(a);\n\
                 print(b);\n\
                 print(c);\n\
                 print(d);\n\
                 print(K);\n\
                 print(add(a, b));\n\
                 print(scale(d));\n\
                 print(a + b);\n\
                 print(a - b);\n\
                 print(a * b);\n\
                 print(a / b);\n\
                 print(a == 1.5);\n\
                 print(a != b);\n\
                 print(a > b);\n\
                 print(a < b);\n\
                 print(a >= b);\n\
                 print(a <= b);\n\
               }\n";
    let expected = "1.500000\n\
                    -2.250000\n\
                    1000.000000\n\
                    0.015000\n\
                    1.500000\n\
                    -0.750000\n\
                    0.030000\n\
                    -0.750000\n\
                    3.750000\n\
                    -3.375000\n\
                    -0.666667\n\
                    true\n\
                    true\n\
                    true\n\
                    false\n\
                    true\n\
                    false";

    let interp = ok(&run_src("interp", src), "解释器");
    assert_eq!(interp.trim(), expected, "解释器输出错误: {}", interp);

    let dir = std::env::temp_dir().join(format!("injex-f64-backends-{}", std::process::id()));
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
        &Command::new(&exe).output().expect("原生产物应运行"),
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
            .expect("injx 包应运行"),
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
