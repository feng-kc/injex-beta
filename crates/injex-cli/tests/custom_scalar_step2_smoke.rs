//! 自创标量类型第②步回归：升位存储 + 掩码 + size_of 逻辑值。
//!
//! - 逻辑 bit 宽 N：无符号取低 N 位；有符号低 N 位后按符号扩展。
//! - 物理槽 <=32 位用 i32、>32 位用 i64；`size_of` 返回 ceil(N/8) 逻辑字节。
//! - 解释器 / 宿主原生后端 / WASM 包三后端输出一致。

use std::path::PathBuf;
use std::process::{Command, Output};

const SOURCE: &str = "type U12 = scalar(bits: 12, signed: false);\n\
type I7 = scalar(bits: 7, signed: true);\n\
type U7 = scalar(bits: 7, signed: false);\n\
type U40 = scalar(bits: 40, signed: false);\n\
impl U12 { fn __fmt__(self) -> string { return \"1\"; } }\n\
struct S { v: U12 }\n\
fn main() {\n\
  print(size_of(U12));\n\
  print(size_of(I7));\n\
  print(size_of(U40));\n\
  print(4097u12);\n\
  print(130u7);\n\
  print(200i7);\n\
  print(-5i7);\n\
  print(-5u12);\n\
  print(1099511627777u40);\n\
  let x: U12 = 4097u12;\n\
  print(x);\n\
  print(size_of(S));\n\
}\n";

const EXPECTED: &str = "2\n1\n5\n1\n2\n-56\n-5\n4091\n1\n1\n8";

fn runtime_bin() -> PathBuf {
    let cli = PathBuf::from(env!("CARGO_BIN_EXE_injex"));
    cli.parent()
        .unwrap()
        .join(format!("injex-runtime{}", std::env::consts::EXE_SUFFIX))
}

/// 原生后端按宿主平台选择构建模式（`-m exe` 只产出 Windows COFF）。
fn native_build_mode() -> &'static str {
    match std::env::consts::OS {
        "windows" => "exe",
        "macos" => "macho",
        _ => "elf",
    }
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{} 失败: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

#[test]
fn mask_and_logical_size_of_match_across_interp_native_and_wasm() {
    let interpreted = ok(&run_src("interp", SOURCE), "解释器");
    assert_eq!(interpreted.trim(), EXPECTED, "解释器输出错误: {}", interpreted);

    let dir = std::env::temp_dir().join(format!("injex-cs2-backends-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.ix");
    std::fs::write(&file, SOURCE).unwrap();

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
    assert_eq!(norm(native.trim()), EXPECTED, "原生后端输出错误: {}", native);
    assert_eq!(norm(wasm.trim()), EXPECTED, "WASM 包输出错误: {}", wasm);
}

#[test]
fn undeclared_custom_suffix_is_rejected() {
    let out = run_src("undeclared", "fn main() { print(1u13); }\n");
    assert!(!out.status.success(), "未声明的后缀应报错: {:?}", out);
}

#[test]
fn out_of_range_bit_width_is_rejected() {
    let src = "type U65 = scalar(bits: 65, signed: false);\nfn main() {}\n";
    let out = run_src("bits", src);
    assert!(!out.status.success(), "bit 宽超过 64 应报错: {:?}", out);
}

fn run_src(tag: &str, src: &str) -> Output {
    let dir = std::env::temp_dir().join(format!("injex-cs2-{}-{}", tag, std::process::id()));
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
