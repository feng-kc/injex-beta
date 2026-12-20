//! 位运算全链路回归：`& | ^ << >>` 从 lexer token 到 IR、三后端与自创标量白名单。
//!
//! 解释器按 i32 物理宽度求值；原生 LLVM 与 WASM 走对应整数位运算/算术右移。
//! 自创标量通过白名单脱糖调用 `and/or/xor/shl/shr` 方法。

use std::path::PathBuf;
use std::process::{Command, Output};

const SOURCE: &str = "type U12 = scalar(bits: 12, signed: false);\n\
impl U12 {\n\
  fn and(self, o: U12) -> i32 { return 12 & (o as i32); }\n\
  fn or(self, o: U12) -> i32 { return 12 | (o as i32); }\n\
  fn xor(self, o: U12) -> i32 { return 12 ^ (o as i32); }\n\
  fn shl(self, o: U12) -> i32 { return 1 << (o as i32); }\n\
  fn shr(self, o: U12) -> i32 { return 256 >> (o as i32); }\n\
}\n\
fn main() {\n\
  print(12 & 10);\n\
  print(12 | 10);\n\
  print(12 ^ 10);\n\
  print(1 << 4);\n\
  print(256 >> 4);\n\
  print(1 + 2 << 3);\n\
  print(true && false);\n\
  print(true || false);\n\
  let a: U12 = 12u12;\n\
  print((a & 10u12) as i32);\n\
  print((a | 10u12) as i32);\n\
  print((a ^ 10u12) as i32);\n\
  print((a << 4u12) as i32);\n\
  print((a >> 4u12) as i32);\n\
}\n";

const EXPECTED: &str = "8\n14\n6\n16\n16\n24\nfalse\ntrue\n8\n14\n6\n16\n16";

fn runtime_bin() -> PathBuf {
    let cli = PathBuf::from(env!("CARGO_BIN_EXE_injex"));
    cli.parent()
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

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{} 失败: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

fn write_source(dir: &std::path::Path, src: &str) -> PathBuf {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    file
}

fn run_src(tag: &str, src: &str) -> Output {
    let dir = std::env::temp_dir().join(format!("injex-bit-{}-{}", tag, std::process::id()));
    let file = write_source(&dir, src);
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("run")
        .arg(&file)
        .output()
        .expect("运行 injex 应成功")
}

#[test]
fn bitwise_operators_match_across_interp_native_and_wasm() {
    let interpreted = ok(&run_src("interp", SOURCE), "解释器");
    assert_eq!(interpreted.trim(), EXPECTED, "解释器输出错误: {}", interpreted);

    let dir = std::env::temp_dir().join(format!("injex-bit-backends-{}", std::process::id()));
    let file = write_source(&dir, SOURCE);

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
fn missing_bitwise_method_diagnostic_teaches_user_syntax() {
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               impl U12 { fn add(self, o: i32) -> i32 { return 12 + o; } }\n\
               fn main() { let a: U12 = 12u12; print(a & 10u12); }\n";
    let out = run_src("diagnostic", src);
    assert!(!out.status.success(), "缺少 and 方法应报错: {:?}", out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("p & 1"), "错误应给出用户写法，实际: {}", stderr);
}
