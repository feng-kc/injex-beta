//! 自创标量正式化回归：同标量运算回卷 + 显式 `as` 转换。
//!
//! 本轮锁定四条规则：
//! 1. 同标量运算结果仍为同标量，按自身位宽掩码回卷（4095u12 + 1u12 == 0）；
//! 2. 标量与内建整型无隐式混合，须写 `as`；
//! 3. `neg` 仅允许 signed 标量；
//! 4. 比较/eq 方法必须返回 bool，其余运算结果回写标量位宽。
//!
//! `as` 只允许内建整型(i32/u8/i64) ↔ 自创标量，按位模式截断/符号扩展，
//! 不进入运算符重载。解释器、原生、WASM 三后端逐字节对拍。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// 运算符回卷 + 位运算溢出 + signed neg。所有标量的打印都先 `as` 回内建整型。
const OPS_SOURCE: &str = "type U12 = scalar(bits: 12, signed: false);\n\
impl U12 {\n\
  fn add(self, other: U12) -> i32 { return (self as i32) + (other as i32); }\n\
  fn sub(self, other: U12) -> i32 { return (self as i32) - (other as i32); }\n\
  fn mul(self, other: U12) -> i32 { return (self as i32) * (other as i32); }\n\
  fn div(self, other: U12) -> i32 { return (self as i32) / (other as i32); }\n\
  fn eq(self, other: U12) -> bool { return (self as i32) == (other as i32); }\n\
  fn ne(self, other: U12) -> bool { return (self as i32) != (other as i32); }\n\
  fn lt(self, other: U12) -> bool { return (self as i32) < (other as i32); }\n\
  fn le(self, other: U12) -> bool { return (self as i32) <= (other as i32); }\n\
  fn gt(self, other: U12) -> bool { return (self as i32) > (other as i32); }\n\
  fn ge(self, other: U12) -> bool { return (self as i32) >= (other as i32); }\n\
  fn mod(self, other: U12) -> i32 { return (self as i32) % (other as i32); }\n\
  fn shl(self, other: U12) -> i32 { return (self as i32) * 4096; }\n\
}\n\
type I12 = scalar(bits: 12, signed: true);\n\
impl I12 { fn neg(self) -> i32 { return 0 - (self as i32); } }\n\
fn main() {\n\
  let a: U12 = 4095u12;\n\
  let b: U12 = 1u12;\n\
  print((a + b) as i32);\n\
  print((a - b) as i32);\n\
  print((a * b) as i32);\n\
  print((a / b) as i32);\n\
  print(a == a);\n\
  print(a != b);\n\
  print(a < b);\n\
  print(a <= a);\n\
  print(a > b);\n\
  print(a >= a);\n\
  print((a % 100u12) as i32);\n\
  print((1u12 << 12u12) as i32);\n\
  let min: I12 = 2048i12;\n\
  print((-min) as i32);\n\
}\n";

const OPS_EXPECTED: &str = "0\n4094\n4095\n4095\ntrue\ntrue\nfalse\ntrue\ntrue\ntrue\n95\n0\n-2048";

/// 截断（300 as U8标量 -> 44，4300 as U12 -> 204）、零扩展/符号扩展、>32 位标量截断回 i32。
const CAST_SOURCE: &str = "type U8Scalar = scalar(bits: 8, signed: false);\n\
type U12 = scalar(bits: 12, signed: false);\n\
type I12 = scalar(bits: 12, signed: true);\n\
type I40 = scalar(bits: 40, signed: true);\n\
fn main() {\n\
  let truncated8: U8Scalar = 300 as U8Scalar;\n\
  print(truncated8 as i32);\n\
  let truncated12: U12 = 4300 as U12;\n\
  print(truncated12 as i32);\n\
  let u: U12 = 4095u12;\n\
  print(u as i64);\n\
  let s: I12 = 4095i12;\n\
  print(s as i64);\n\
  let wide: I40 = (-1) as I40;\n\
  print(wide as i64);\n\
  print(wide as i32);\n\
}\n";

const CAST_EXPECTED: &str = "44\n204\n4095\n-1\n-1\n-1";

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

fn work_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("injex-cs-formal-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_source(dir: &Path, src: &str) -> PathBuf {
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    file
}

fn run_src(tag: &str, src: &str) -> Output {
    let dir = work_dir(tag);
    let file = write_source(&dir, src);
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("run")
        .arg(&file)
        .output()
        .expect("运行 injex 应成功")
}

/// 逐字节比较，避免 CRLF/尾随换行掩盖三后端差异。
fn assert_bytes(actual: &str, expected: &str, ctx: &str) {
    let normalized = actual.replace("\r\n", "\n");
    let bytes = normalized.trim_end_matches('\n').as_bytes();
    assert_eq!(bytes, expected.as_bytes(), "{} 输出字节不一致: {}", ctx, actual);
}

fn run_all_backends(tag: &str, src: &str) -> (String, String, String) {
    let interpreted = ok(&run_src(tag, src), "解释器");

    let dir = work_dir(tag);
    let file = write_source(&dir, src);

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

    (interpreted, native, wasm)
}

fn assert_three(actual: (String, String, String), expected: &str) {
    assert_bytes(&actual.0, expected, "解释器");
    assert_bytes(&actual.1, expected, "原生后端");
    assert_bytes(&actual.2, expected, "WASM 后端");
}

#[test]
fn same_scalar_operators_wrap_and_mask_across_all_backends() {
    assert_three(run_all_backends("ops", OPS_SOURCE), OPS_EXPECTED);
}

#[test]
fn explicit_cast_truncates_and_extends_across_all_backends() {
    assert_three(run_all_backends("cast", CAST_SOURCE), CAST_EXPECTED);
}

#[test]
fn scalar_builtin_mixing_is_compile_error() {
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               fn main() { let a: U12 = 1u12; print(a + 1); }\n";
    let out = run_src("mix_rhs", src);
    assert!(!out.status.success(), "标量 + 内建整型应编译错: {:?}", out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("不支持与内建整型或其他标量隐式混合"), "实际: {}", stderr);

    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               fn main() { let a: U12 = 1u12; let x: i32 = 1; print(x + a); }\n";
    let out = run_src("mix_lhs", src);
    assert!(!out.status.success(), "内建整型 + 标量应编译错: {:?}", out);
}

#[test]
fn unsigned_scalar_neg_is_compile_error() {
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               impl U12 { fn neg(self) -> i32 { return 0 - (self as i32); } }\n\
               fn main() { let a: U12 = 1u12; print(-a); }\n";
    let out = run_src("neg_unsigned", src);
    assert!(!out.status.success(), "无符号标量 neg 应编译错: {:?}", out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("无符号自创标量"), "实际: {}", stderr);
}

#[test]
fn comparison_methods_must_return_bool() {
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               impl U12 { fn eq(self, other: U12) -> i32 { return 1; } }\n\
               fn main() { let a: U12 = 1u12; let b: U12 = 1u12; print(a == b); }\n";
    let out = run_src("eq_ret", src);
    assert!(!out.status.success(), "比较方法返回 i32 应编译错: {:?}", out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("必须返回 bool"), "实际: {}", stderr);
}

#[test]
fn as_rejects_float_string_struct_and_class() {
    let cases = [
        (
            "float",
            "type U12 = scalar(bits: 12, signed: false);\n\
             fn main() { let a: U12 = 1u12; print(a as f64); }\n",
        ),
        (
            "string",
            "type U12 = scalar(bits: 12, signed: false);\n\
             fn main() { print(\"x\" as U12); }\n",
        ),
        (
            "struct_to_scalar",
            "type U12 = scalar(bits: 12, signed: false);\n\
             struct P { x: i32 }\n\
             fn main() { let p: P = P { x: 1 }; print(p as U12); }\n",
        ),
        (
            "scalar_to_class",
            "type U12 = scalar(bits: 12, signed: false);\n\
             class C { x: i32 }\n\
             fn main() { print(1u12 as C); }\n",
        ),
    ];
    for (tag, src) in cases {
        let out = run_src(tag, src);
        assert!(!out.status.success(), "{} 的 as 应编译错: {:?}", tag, out);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("as 仅支持"), "{} 实际: {}", tag, stderr);
    }
}

#[test]
fn whitelist_operator_diagnostic_teaches_user_syntax() {
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               impl U12 { fn add(self, other: U12) -> i32 { return 100; } }\n\
               fn main() { let a: U12 = 1u12; let b: U12 = 2u12; print(a != b); }\n";
    let out = run_src("diagnostic", src);
    assert!(!out.status.success(), "缺少 ne 方法应报错: {:?}", out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("p != 1"), "错误应给出用户写法，实际: {}", stderr);
}
