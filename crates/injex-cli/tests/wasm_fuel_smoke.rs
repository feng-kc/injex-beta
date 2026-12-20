//! wasm fuel 回归：默认预算不误伤正常程序；死循环只在 wasm 后端按 OutOfFuel 退出。
//!
//! 解释器/原生 fuel 与 watchdog 按既定方案挂账，故本文件只对 wasm 包断言 fuel 耗尽；
//! 三端对拍用于确认开启 fuel 后正常程序输出仍逐字节一致。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SOURCE: &str = "type U12 = scalar(bits: 12, signed: false);\n\
impl U12 { fn __fmt__(self) -> string { return \"1\"; } }\n\
fn main() {\n\
  let x: i32 = 0;\n\
  while x < 1000 {\n\
    x = x + 1;\n\
  }\n\
  print(4097u12);\n\
  print(x);\n\
}\n";

const EXPECTED: &str = "1\n1000";

/// 循环体内必须有实际指令：wasmtime 对空 loop/br 不保证扣 fuel。
const LOOP_SOURCE: &str = "fn main() {\n  let x: i32 = 0;\n  while 1 < 2 {\n    x = x + 1;\n  }\n}\n";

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

fn work_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("injex-fuel-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_src(tag: &str, src: &str) -> Output {
    let dir = work_dir(tag);
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["run", file.to_str().unwrap()])
        .output()
        .expect("injex run")
}

fn build_pkg(dir: &Path, src: &str) -> PathBuf {
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    let pkg = dir.join("main.injx");
    let out = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", file.to_str().unwrap(), "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("build -m pkg");
    ok(&out, "build -m pkg");
    pkg
}

#[test]
fn normal_program_matches_three_backends_with_fuel_enabled() {
    let interpreted = ok(&run_src("interp", SOURCE), "解释器");
    assert_eq!(interpreted.trim(), EXPECTED, "解释器输出错误: {}", interpreted);

    let dir = work_dir("backends");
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
        .expect("原生后端 build");
    ok(&build_native, "原生后端 build");
    let native = ok(&Command::new(&exe).output().expect("原生产物应运行"), "原生产物");

    let pkg = build_pkg(&dir, SOURCE);
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "injx 包",
    );

    let norm = |s: &str| s.replace("\r\n", "\n");
    assert_eq!(norm(native.trim()), EXPECTED, "原生后端输出错误: {}", native);
    assert_eq!(norm(wasm.trim()), EXPECTED, "WASM 包输出错误: {}", wasm);
}

#[test]
fn out_of_fuel_trap_is_wasm_only() {
    let dir = work_dir("trap");
    let pkg = build_pkg(&dir, LOOP_SOURCE);
    let out = Command::new(runtime_bin())
        .arg(&pkg)
        .env("INJEX_FUEL", "1000")
        .output()
        .expect("injx 包应运行");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "fuel 耗尽应以失败退出");
    assert!(stderr.contains("OutOfFuel"), "缺少 OutOfFuel 诊断: {}", stderr);
}
