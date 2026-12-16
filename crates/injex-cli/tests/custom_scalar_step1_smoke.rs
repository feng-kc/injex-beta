//! 自创标量类型第①步回归：type 声明语法 + uN/iN 后缀字面量。
//!
//! 第①步语义：`type U12 = scalar(bits: 12, signed: false);` 可解析为顶层声明；
//! `100u12` / `-5i7` 等后缀字面量词法化为 IntCustom、语法化为 CustomLit，
//! IR/interp 物理上按 i32 承载（bit 宽/符号语义留待后续步骤兑现）。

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
    let dir = std::env::temp_dir().join(format!("injex-cs1-{}-{}", tag, std::process::id()));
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
    assert!(out.status.success(), "{}: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

#[test]
fn type_decl_and_custom_suffix_literals_parse_and_run() {
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               type I7 = scalar(bits: 7, signed: true);\n\
               fn main() {\n\
                 let a: i32 = 100u12;\n\
                 let b: i32 = -5i7;\n\
                 print(a);\n\
                 print(b);\n\
               }\n";
    let out = ok(&run_src("basic", src), "type 声明 + uN/iN 字面量");
    assert_eq!(out.trim(), "100\n-5");
}

#[test]
fn custom_literal_as_global_const_initializer() {
    // 全局常量初值走 const_operand，须支持 CustomLit 及其一元负号。
    // 第②步起后缀须有对应类型声明，否则报"未定义的自创标量后缀"。
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               type I7 = scalar(bits: 7, signed: true);\n\
               const N: i32 = 42u12;\n\
               const M: i32 = -9i7;\n\
               fn main() { print(N); print(M); }\n";
    let out = ok(&run_src("global", src), "全局 const 用自定义字面量");
    assert_eq!(out.trim(), "42\n-9");
}

#[test]
fn builtin_suffixes_unchanged() {
    // u8 / i64 既有后缀行为不受通用后缀扫描影响。
    let src = "fn main() { let a: u8 = 255u8; let b: i64 = 7i64; print(a); print(b); }\n";
    let out = ok(&run_src("builtin", src), "u8/i64 后缀不变");
    assert_eq!(out.trim(), "255\n7");
}

#[test]
fn digit_then_ident_is_not_swallowed() {
    // `100u8x` 这类数字后紧跟非法后缀须回滚，不吞掉标识符（此处应报类型/语法错误而非静默接受）。
    let src = "fn main() { let a: i32 = 100u8x; print(a); }\n";
    let out = run_src("rollback", src);
    assert!(!out.status.success(), "非法后缀应报错: {:?}", out);
}

#[test]
fn step1_literals_match_across_interp_native_and_wasm() {
    // 第①步三后端对拍：声明与字面量在解释器、宿主原生后端、WASM 包输出一致。
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               type I7 = scalar(bits: 7, signed: true);\n\
               const N: i32 = 42u12;\n\
               const M: i32 = -9i7;\n\
               fn main() {\n\
                 let a: i32 = 100u12;\n\
                 let b: i32 = -5i7;\n\
                 print(a);\n\
                 print(b);\n\
                 print(N);\n\
                 print(M);\n\
               }\n";
    let expected = "100\n-5\n42\n-9";

    let interp = ok(&run_src("backends", src), "解释器");
    assert_eq!(interp.trim(), expected, "解释器输出错误: {}", interp);

    let dir = std::env::temp_dir().join(format!("injex-cs1-backends-{}", std::process::id()));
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
    let native = ok(&Command::new(&exe).output().expect("原生产物应运行"), "原生产物");

    let pkg = dir.join("main.injx");
    let build_pkg = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", file.to_str().unwrap(), "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("build -m pkg 应成功");
    ok(&build_pkg, "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "injx 包",
    );

    let norm = |s: &str| s.replace("\r\n", "\n");
    assert_eq!(norm(native.trim()), expected, "原生后端输出错误: {}", native);
    assert_eq!(norm(wasm.trim()), expected, "WASM 包输出错误: {}", wasm);
}
