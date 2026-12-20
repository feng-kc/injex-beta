//! ⑥ 隐式转换声明表回归：同符号窄到宽、直接边不链式、显式 `as` 优先、三端对拍。
//!
//! 规则锁：
//! 1. `implicit_to` 只接受同符号且更宽的自创标量，前向引用在声明收集后解析；
//! 2. direct edge 只在调用/运算候选选择时命中一次，不传递展开；
//! 3. 精确匹配优先于 direct edge；同为 direct edge 且候选不唯一时编译错并列候选；
//! 4. 跨 32/64 物理边界由 IR `CastOp::ScalarToScalar` 统一登记，三端只执行已选定转换。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// 同符号窄到宽升位：U12→U16、U12→U34、U30→U34、I12→I16。
/// 跨 32/64 物理边界的 U34 由 IR Cast 统一从 i32 槽扩到 i64 槽。
const WIDEN_SOURCE: &str = "type U12 = scalar(bits: 12, signed: false, implicit_to: [U16, U34]);\n\
type U16 = scalar(bits: 16, signed: false);\n\
type U30 = scalar(bits: 30, signed: false, implicit_to: [U34]);\n\
type U34 = scalar(bits: 34, signed: false);\n\
type I12 = scalar(bits: 12, signed: true, implicit_to: [I16]);\n\
type I16 = scalar(bits: 16, signed: true);\n\
struct W { a: U16, b: U34, c: U34, d: I16 }\n\
impl W { fn default(a: U16, b: U34, c: U34, d: I16) { self.a = a; self.b = b; self.c = c; self.d = d; } }\n\
fn main() {\n\
  let w: W = default(W, 4095u12, 4095u12, 1u30, 4095i12);\n\
  print(w.a as i64);\n\
  print(w.b as i64);\n\
  print(w.c as i64);\n\
  print(w.d as i64);\n\
}\n";

const WIDEN_EXPECTED: &str = "4095\n4095\n1\n-1";

/// 二元运算：U12→U16 直接边让 `U12 + U16` 与 `U16 + U12` 都落在 U16 方法上。
const BINARY_SOURCE: &str = "type U12 = scalar(bits: 12, signed: false, implicit_to: [U16]);\n\
type U16 = scalar(bits: 16, signed: false);\n\
impl U12 { fn add(self, other: U16) -> i32 { return (self as i32) + (other as i32); } }\n\
impl U16 { fn add(self, other: U12) -> i32 { return (self as i32) + (other as i32); } }\n\
fn main() {\n\
  let a: U12 = 4095u12;\n\
  let b: U16 = 1u16;\n\
  print((a + b) as i32);\n\
  print((b + a) as i32);\n\
}\n";

const BINARY_EXPECTED: &str = "4096\n4096";

/// 显式 `as` 先把实参定型为 i32，精确命中 `default(i32)`，不进入 U16 隐式候选。
const AS_PRIORITY_SOURCE: &str = "type U12 = scalar(bits: 12, signed: false, implicit_to: [U16]);\n\
type U16 = scalar(bits: 16, signed: false);\n\
struct P { v: i32 }\n\
impl P {\n\
  fn default(v: i32) { self.v = 1; }\n\
  fn default(v: U16) { self.v = 2; }\n\
}\n\
fn main() {\n\
  let p: P = default(P, 4095u12 as i32);\n\
  print(p.v);\n\
}\n";

const AS_PRIORITY_EXPECTED: &str = "1";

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

fn work_dir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("injex-implicit-{}-{}-{}", tag, std::process::id(), n));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_source(dir: &Path, src: &str) -> PathBuf {
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    file
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{} 失败: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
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

fn assert_error_contains(out: &Output, needles: &[&str], ctx: &str) {
    assert!(!out.status.success(), "{} 应编译错: {:?}", ctx, out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    for needle in needles {
        assert!(stderr.contains(needle), "{} 错误缺少 '{}': {}", ctx, needle, stderr);
    }
    for forbidden in ["LLVM ERROR", "WASM", "校验失败"] {
        assert!(!stderr.contains(forbidden), "{} 错误泄漏后端原文: {}", ctx, stderr);
    }
}

#[test]
fn same_sign_widening_matches_across_all_backends() {
    assert_three(run_all_backends("widen", WIDEN_SOURCE), WIDEN_EXPECTED);
}

#[test]
fn binary_operand_uses_direct_edge_across_all_backends() {
    assert_three(run_all_backends("binary", BINARY_SOURCE), BINARY_EXPECTED);
}

#[test]
fn explicit_as_beats_implicit_candidate_across_all_backends() {
    assert_three(run_all_backends("as_priority", AS_PRIORITY_SOURCE), AS_PRIORITY_EXPECTED);
}

#[test]
fn default_ambiguity_lists_candidate_signatures() {
    let src = "type U12 = scalar(bits: 12, signed: false, implicit_to: [U16, U32]);\n\
               type U16 = scalar(bits: 16, signed: false);\n\
               type U32 = scalar(bits: 32, signed: false);\n\
               struct P { v: i32 }\n\
               impl P { fn default(v: U16) { self.v = 1; } fn default(v: U32) { self.v = 2; } }\n\
               fn main() { let p: P = default(P, 1u12); print(p.v); }\n";
    let out = run_src("ambig_default", src);
    assert_error_contains(
        &out,
        &["匹配多个构造函数", "default(U16)", "default(U32)"],
        "default 隐式边歧义",
    );
}

#[test]
fn binary_ambiguity_lists_candidate_targets() {
    let src = "type U12 = scalar(bits: 12, signed: false, implicit_to: [U16, U32]);\n\
               type U16 = scalar(bits: 16, signed: false, implicit_to: [U32]);\n\
               type U32 = scalar(bits: 32, signed: false);\n\
               impl U16 { fn add(self, other: U12) -> i32 { return 1; } }\n\
               impl U32 { fn add(self, other: U12) -> i32 { return 2; } }\n\
               fn main() { let a: U12 = 1u12; let b: U16 = 1u16; print(a + b); }\n";
    let out = run_src("ambig_binary", src);
    assert_error_contains(
        &out,
        &["自创标量运算歧义", "U16", "U32"],
        "二元运算隐式边歧义",
    );
}

#[test]
fn implicit_edges_are_not_chained() {
    let src = "type U12 = scalar(bits: 12, signed: false, implicit_to: [U16]);\n\
               type U16 = scalar(bits: 16, signed: false, implicit_to: [U32]);\n\
               type U32 = scalar(bits: 32, signed: false);\n\
               struct P { v: U32 }\n\
               impl P { fn default(v: U32) { self.v = v; } }\n\
               fn main() { let p: P = default(P, 1u12); print(p.v as i64); }\n";
    let out = run_src("no_chain", src);
    assert_error_contains(&out, &["无匹配构造函数", "default(U32)"], "不链式转换");
}

#[test]
fn scalar_builtin_drift_is_still_rejected() {
    let src = "type U12 = scalar(bits: 12, signed: false);\n\
               fn main() { let a: U12 = 1u12; print(a + 5); }\n";
    let out = run_src("drift", src);
    assert_error_contains(
        &out,
        &["不支持与内建整型或其他标量隐式混合", "直接 implicit_to 边"],
        "U12 + 5 漂移回归",
    );
}

#[test]
fn declaration_validation_rejects_self_duplicate_and_cross_sign() {
    let cases: &[(&str, &str, &str)] = &[
        (
            "self",
            "type U12 = scalar(bits: 12, signed: false, implicit_to: [U12]);\nfn main() {}\n",
            "自转换",
        ),
        (
            "duplicate",
            "type U12 = scalar(bits: 12, signed: false, implicit_to: [U16, U16]);\n\
             type U16 = scalar(bits: 16, signed: false);\nfn main() {}\n",
            "重复",
        ),
        (
            "cross_sign",
            "type U12 = scalar(bits: 12, signed: false, implicit_to: [I16]);\n\
             type I16 = scalar(bits: 16, signed: true);\nfn main() {}\n",
            "跨越 signed/unsigned 边界",
        ),
        (
            "not_wider",
            "type U16 = scalar(bits: 16, signed: false, implicit_to: [U12]);\n\
             type U12 = scalar(bits: 12, signed: false);\nfn main() {}\n",
            "不是更宽类型",
        ),
        (
            "cycle",
            "type U12 = scalar(bits: 12, signed: false, implicit_to: [U16]);\n\
             type U16 = scalar(bits: 16, signed: false, implicit_to: [U12]);\nfn main() {}\n",
            "implicit_to",
        ),
    ];
    for (tag, src, needle) in cases {
        let out = run_src(tag, src);
        assert_error_contains(&out, &[needle], tag);
    }
}
