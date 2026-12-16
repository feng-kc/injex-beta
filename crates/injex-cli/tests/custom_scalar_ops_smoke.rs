//! 自创标量类型第③步回归：类型类别谓词打通运算 dispatch + 白名单扩 `!= <= >= %`。
//!
//! 自定义类型集合从 struct 扩为 struct ∪ 自创标量；`impl U12 { fn ne/le/ge/mod ... }`
//! 可由对应运算符脱糖调用。解释器 / 原生 / WASM 三后端输出一致。

use std::path::PathBuf;
use std::process::{Command, Output};

const SOURCE: &str = "type U12 = scalar(bits: 12, signed: false);\n\
impl U12 {\n\
  fn add(self, other: i32) -> i32 { return 100 + other; }\n\
  fn sub(self, other: i32) -> i32 { return 100 - other; }\n\
  fn mul(self, other: i32) -> i32 { return 100 * other; }\n\
  fn div(self, other: i32) -> i32 { return 100 / other; }\n\
  fn eq(self, other: i32) -> bool { return 100 == other; }\n\
  fn ne(self, other: i32) -> bool { return 100 != other; }\n\
  fn lt(self, other: i32) -> bool { return 100 < other; }\n\
  fn le(self, other: i32) -> bool { return 100 <= other; }\n\
  fn gt(self, other: i32) -> bool { return 100 > other; }\n\
  fn ge(self, other: i32) -> bool { return 100 >= other; }\n\
  fn mod(self, other: i32) -> i32 { return 100 % other; }\n\
  fn neg(self) -> i32 { return 0 - 100; }\n\
  fn index(self, i: i32) -> i32 { return 100 + i; }\n\
}\n\
fn main() {\n\
  let a: U12 = 100u12;\n\
  print(a + 1);\n\
  print(a - 2);\n\
  print(a * 3);\n\
  print(a / 4);\n\
  print(a == 100);\n\
  print(a != 100);\n\
  print(a < 101);\n\
  print(a <= 100);\n\
  print(a > 99);\n\
  print(a >= 100);\n\
  print(a % 7);\n\
  print(-a);\n\
  print(a[5]);\n\
}\n";

const EXPECTED: &str = "101\n98\n300\n25\ntrue\nfalse\ntrue\ntrue\ntrue\ntrue\n2\n-100\n105";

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
    let dir = std::env::temp_dir().join(format!("injex-cs3-{}-{}", tag, std::process::id()));
    let file = write_source(&dir, src);
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("run")
        .arg(&file)
        .output()
        .expect("运行 injex 应成功")
}

#[test]
fn custom_scalar_operators_dispatch_across_all_backends() {
    let interpreted = ok(&run_src("interp", SOURCE), "解释器");
    assert_eq!(interpreted.trim(), EXPECTED, "解释器输出错误: {}", interpreted);

    let dir = std::env::temp_dir().join(format!("injex-cs3-backends-{}", std::process::id()));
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
fn new_whitelist_operator_diagnostic_teaches_user_syntax() {
    // 缺少 ne 方法时必须提示用户写法 `p != 1`，而不是内部修饰名。
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               impl U12 { fn add(self, other: i32) -> i32 { return 100 + other; } }\n\
               fn main() { let a: U12 = 100u12; print(a != 100); }\n";
    let out = run_src("diagnostic", src);
    assert!(!out.status.success(), "缺少 ne 方法应报错: {:?}", out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("p != 1"), "错误应给出用户写法，实际: {}", stderr);
}
