//! class 内联方法 + default 构造函数轮回归：三端逐字节对拍 + 编译期负例。
//!
//! 覆盖：内联方法脱糖、self 按值、关联函数、class/struct 别名、运算符白名单、
//! 异常类内联方法与 default（含平铺 message）、混合字段布局、default 重载精确匹配、
//! 字面量与 default 并存，以及字段完整性/自构造/重载歧义的编译期诊断。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
    let dir = std::env::temp_dir().join(format!("injex-class-{}-{}", tag, std::process::id()));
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

fn norm(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn run_three(dir: &Path, file: &Path) -> (String, String, String) {
    let interp = ok(
        &Command::new(env!("CARGO_BIN_EXE_injex"))
            .args(["run", file.to_str().unwrap()])
            .output()
            .expect("injex run"),
        "解释器",
    );

    let exe = dir.join(format!("main{}", std::env::consts::EXE_SUFFIX));
    ok(
        &Command::new(env!("CARGO_BIN_EXE_injex"))
            .args([
                "build",
                file.to_str().unwrap(),
                "-m",
                native_build_mode(),
                "-o",
                exe.to_str().unwrap(),
            ])
            .output()
            .expect("native build"),
        "native build",
    );
    let native = ok(&Command::new(&exe).output().expect("原生产物应运行"), "native 产物");

    let pkg = dir.join("main.injx");
    ok(
        &Command::new(env!("CARGO_BIN_EXE_injex"))
            .args(["build", file.to_str().unwrap(), "-m", "pkg", "-o", pkg.to_str().unwrap()])
            .output()
            .expect("pkg build"),
        "build -m pkg",
    );
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "wasm runtime",
    );

    (norm(&interp), norm(&native), norm(&wasm))
}

fn assert_three(tag: &str, src: &str, expected: &str) {
    let dir = work_dir(tag);
    let file = write_source(&dir, src);
    let (interp, native, wasm) = run_three(&dir, &file);
    assert_eq!(interp, expected, "解释器输出错误: {}", interp);
    assert_eq!(native, expected, "native 输出与期望不一致: {}", native);
    assert_eq!(wasm, expected, "wasm 输出与期望不一致: {}", wasm);
}

fn assert_check_fails(tag: &str, src: &str, expected: &[&str]) {
    let dir = work_dir(tag);
    let file = write_source(&dir, src);
    let out = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["check", file.to_str().unwrap()])
        .output()
        .expect("injex check");
    assert!(!out.status.success(), "负例不应通过 check: {}", src);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    for needle in expected {
        assert!(text.contains(needle), "诊断缺少 '{}': {}", needle, text);
    }
}

const INLINE_DEFAULT: &str = r#"
class Point {
    x: i32,
    y: i32,
    fn sum(self) -> i32 { return self.x + self.y; }
    fn bump(self) -> Point { self.x = self.x + 1; return self; }
    fn make(dx: i32) -> Point {
        return Point { x: dx, y: dx };
    }
    fn default(x: i32, y: i32) {
        self.x = x;
        self.y = y;
    }
}
fn main() {
    let p: Point = default(Point, 1, 2);
    print(p.sum());
    let q: Point = p.bump();
    print(p.x);
    print(q.x);
    let r: Point = Point::make(5);
    print(r.sum());
    let lit: Point = Point { x: 7, y: 8 };
    print(lit.sum());
}
"#;

#[test]
fn inline_methods_and_default_match_three_backends() {
    assert_three("inline-default", INLINE_DEFAULT, "3\n1\n2\n10\n15\n");
}

const OPERATOR_AND_CLASS_ALIAS: &str = r#"
class CPoint { x: i32 }
struct SPoint { x: i32 }
impl CPoint {
    fn default(x: i32) { self.x = x; }
    fn add(self, other: CPoint) -> CPoint { return CPoint { x: self.x + other.x }; }
    fn eq(self, other: CPoint) -> bool { return self.x == other.x; }
}
impl SPoint {
    fn default(x: i32) { self.x = x; }
    fn add(self, other: SPoint) -> SPoint { return SPoint { x: self.x + other.x }; }
}
fn main() {
    let a: CPoint = default(CPoint, 1);
    let b: CPoint = default(CPoint, 2);
    let c: CPoint = a + b;
    if c == default(CPoint, 3) { print("eq"); }
    let s: SPoint = default(SPoint, 4);
    let t: SPoint = default(SPoint, 5);
    print((s + t).x);
    print(size_of(CPoint));
    print(size_of(SPoint));
}
"#;

#[test]
fn operator_dispatch_and_class_alias_match_three_backends() {
    assert_three("operator-alias", OPERATOR_AND_CLASS_ALIAS, "eq\n9\n8\n8\n");
}

const ERROR_DEFAULT: &str = r#"
class Boom : Error {
    code: i32,
    fn default(code: i32) {
        self.message = "boom";
        self.code = code;
    }
    fn describe(self) -> string { return self.message + ":" + to_string(self.code); }
}
fn main() {
    try {
        throw default(Boom, 7);
    } catch e: Boom {
        print(e.describe());
    }
}
"#;

#[test]
fn exception_class_default_and_inline_method_match_three_backends() {
    assert_three("error-default", ERROR_DEFAULT, "boom:7\n");
}

const OVERLOADS: &str = r#"
struct P { v: i32 }
impl P {
    fn default(n: i32) { self.v = n; }
    fn default(s: string) { self.v = 2; }
    fn default(n: i64) { self.v = 7; }
}
fn main() {
    print(default(P, 1).v);
    print(default(P, "abc").v);
    print(default(P, 9i64).v);
}
"#;

#[test]
fn default_overloads_match_three_backends() {
    assert_three("overloads", OVERLOADS, "1\n2\n7\n");
}

const CTOR_THROW: &str = r#"
struct P { v: i32 }
impl P {
    fn default(n: i32) {
        if n < 0 {
            throw InvalidArgument { message: "negative" };
        }
        self.v = n;
    }
}
fn main() {
    try {
        let p: P = default(P, -1);
        print(p.v);
    } catch e: InvalidArgument {
        print("caught:" + e.message);
    }
    let q: P = default(P, 5);
    print(q.v);
}
"#;

#[test]
fn default_ctor_throw_and_catch_match_three_backends() {
    assert_three("ctor-throw", CTOR_THROW, "caught:negative\n5\n");
}

const MIXED_FIELDS: &str = r#"
class Mix { a: i32, b: string, c: i64, d: Vec<string> }
fn main() {
    let m: Mix = Mix { a: 1, b: "x", c: 2i64, d: ["p", "q"] };
    print(size_of(Mix));
    print(m.a);
    print(m.b);
    print(m.c);
    print(m.d.len());
    print(m.d.get(1));
}
"#;

#[test]
fn mixed_fields_class_layout_matches_three_backends() {
    assert_three("mixed-fields", MIXED_FIELDS, "24\n1\nx\n2\n2\nq\n");
}

#[test]
fn default_ctor_missing_field_is_compile_error() {
    assert_check_fails(
        "missing-field",
        "struct P { x: i32, y: i32 } impl P { fn default(x: i32) { self.x = x; } } fn main() {}",
        &["缺少", "y"],
    );
}

#[test]
fn default_ctor_self_construction_is_compile_error() {
    assert_check_fails(
        "self-ctor",
        "struct P { x: i32 } impl P { fn default() { let p: P = P { x: 1 }; self.x = p.x; } } fn main() {}",
        &["自身类型"],
    );
}

#[test]
fn default_ctor_overload_mismatch_lists_candidates() {
    assert_check_fails(
        "overload-mismatch",
        "struct P { v: i32 } impl P { fn default(n: i32) { self.v = n; } fn default(s: string) { self.v = 1; } } fn main() { let p: P = default(P, true); }",
        &["候选", "default(i32)", "default(string)"],
    );
}

#[test]
fn default_ctor_rejects_return_type_and_duplicate_signature() {
    assert_check_fails(
        "ctor-return-type",
        "struct P { v: i32 } impl P { fn default() -> P { self.v = 1; } } fn main() {}",
        &["返回类型"],
    );
    assert_check_fails(
        "ctor-duplicate-signature",
        "struct P { v: i32 } impl P { fn default() { self.v = 1; } fn default() { self.v = 2; } } fn main() {}",
        &["签名重复"],
    );
}
