//! __fmt__ 钩子回归：struct 默认 `{field: value}`、显式 `__fmt__`、自创标量必须显式声明。
//!
//! 显式 `__fmt__` 在 parser 脱糖为字符串参数，IR/解释器沿用既有字符串打印 helper；
//! struct 无显式方法时 IR 内联默认格式、解释器同步格式化，三后端输出一致。

use std::path::PathBuf;
use std::process::{Command, Output};

const SOURCE: &str = "struct P { x: i32, name: string }\n\
struct Q { v: i32 }\n\
impl Q { fn __fmt__(self) -> string { return \"Q()\"; } }\n\
type U12 = scalar(bits: 12, signed: false);\n\
impl U12 { fn __fmt__(self) -> string { return \"u12!\"; } }\n\
fn main() {\n\
  print(P { x: 1, name: \"a\" });\n\
  print(Q { v: 7 });\n\
  let a: U12 = 12u12;\n\
  print(a);\n\
}\n";

const EXPECTED: &str = "{x: 1, name: a}\nQ()\nu12!";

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
    let dir = std::env::temp_dir().join(format!("injex-fmt-{}-{}", tag, std::process::id()));
    let file = write_source(&dir, src);
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("run")
        .arg(&file)
        .output()
        .expect("运行 injex 应成功")
}

#[test]
fn fmt_default_and_explicit_match_across_interp_native_and_wasm() {
    let interpreted = ok(&run_src("interp", SOURCE), "解释器");
    assert_eq!(interpreted.trim(), EXPECTED, "解释器输出错误: {}", interpreted);

    let dir = std::env::temp_dir().join(format!("injex-fmt-backends-{}", std::process::id()));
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
fn custom_scalar_without_fmt_is_rejected() {
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               fn main() { let a: U12 = 12u12; print(a); }\n";
    let out = run_src("no_fmt", src);
    assert!(!out.status.success(), "自创标量缺少 __fmt__ 应报错: {:?}", out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("__fmt__"), "错误应提示 __fmt__，实际: {}", stderr);
}

#[test]
fn fmt_method_must_return_string() {
    let src = "struct P { x: i32 }\n\
               impl P { fn __fmt__(self) -> i32 { return 1; } }\n\
               fn main() { let p: P = P { x: 1 }; print(p); }\n";
    let out = run_src("bad_sig", src);
    assert!(!out.status.success(), "__fmt__ 返回类型错误应报错: {:?}", out);
}
