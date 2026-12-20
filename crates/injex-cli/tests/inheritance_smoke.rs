//! 用户继承轮回归：父链字段平铺、方法继承/覆盖、异常链位图、Copy 语义、default 不继承。
//!
//! 正例均跑 interp / native / wasm 并逐字节比较；负例用 `injex check` 断言编译期诊断。
//! 混合字段模板（i32 + i64 + string + bool 混排）为固定项，覆盖 ISSUE-20/21 的 store 宽度。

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
    let dir = std::env::temp_dir().join(format!("injex-inherit-{}-{}", tag, std::process::id()));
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
    assert_eq!(native, expected, "native 输出错误: {}", native);
    assert_eq!(wasm, expected, "wasm 输出错误: {}", wasm);
}

fn assert_check_fails(tag: &str, src: &str, needles: &[&str]) {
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
    for needle in needles {
        assert!(text.contains(needle), "诊断缺少 '{}': {}", needle, text);
    }
}

const INHERIT_METHODS: &str = r#"
class Base {
    x: i32,
    fn get(self) -> i32 { return self.x; }
}
class Child : Base {
    y: i32,
    fn sum(self) -> i32 { return self.x + self.y; }
}
fn main() {
    let c: Child = Child { x: 3, y: 4 };
    print(c.get());
    print(c.sum());
}
"#;

#[test]
fn inherited_fields_and_methods_match_three_backends() {
    assert_three("fields-methods", INHERIT_METHODS, "3\n7\n");
}

const LAYOUT: &str = r#"
class Base { x: i32, tag: string }
class Child : Base { n: i64, y: i32 }
fn main() {
    print(size_of(Base));
    print(size_of(Child));
    let c: Child = Child { x: 1, tag: "b", n: 2i64, y: 3 };
    print(c.x);
    print(c.tag);
    print(c.n);
    print(c.y);
}
"#;

#[test]
fn flattened_layout_and_field_io_match_three_backends() {
    assert_three("layout", LAYOUT, "8\n24\n1\nb\n2\n3\n");
}

const OVERRIDE: &str = r#"
class Base { x: i32, fn get(self) -> i32 { return self.x; } }
class Child : Base { fn get(self) -> i32 { return self.x + 100; } }
fn main() {
    let b: Base = Base { x: 1 };
    let c: Child = Child { x: 2 };
    print(b.get());
    print(c.get());
}
"#;

#[test]
fn method_override_matches_three_backends() {
    assert_three("override", OVERRIDE, "1\n102\n");
}

const OPERATOR: &str = r#"
class Base { x: i32, fn add(self, other: Base) -> Base { return Base { x: self.x + other.x }; } }
class Child : Base { y: i32 }
fn main() {
    let a: Child = Child { x: 1, y: 0 };
    let b: Child = Child { x: 2, y: 0 };
    let c: Base = a + b;
    print(c.x);
}
"#;

#[test]
fn inherited_operator_method_matches_three_backends() {
    assert_three("operator", OPERATOR, "3\n");
}

const ERROR_CHAIN: &str = r#"
class A : Error { a: i32 }
class B : A { b: i32 }
class C : B { c: i32 }
fn main() {
    try {
        throw C { message: "boom", a: 1, b: 2, c: 3 };
    } catch e: C {
        print("C:" + to_string(e.c));
    } catch e: B {
        print("B");
    } catch e: A {
        print("A");
    } catch e: Error {
        print("Error");
    }
}
"#;

#[test]
fn user_error_chain_catch_matches_three_backends() {
    assert_three("error-chain", ERROR_CHAIN, "C:3\n");
}

const ERROR_CTOR: &str = r#"
class Boom : Error { code: i32 }
class Loud : Boom {
    extra: i32,
    fn default(code: i32) {
        self.message = "loud";
        self.code = code;
        self.extra = code + 1;
    }
}
fn main() {
    try {
        throw default(Loud, 7);
    } catch e: Boom {
        print(e.message + ":" + to_string(e.code));
    }
}
"#;

#[test]
fn error_subclass_default_matches_three_backends() {
    assert_three("error-ctor", ERROR_CTOR, "loud:7\n");
}

const ANCESTOR_CTOR: &str = r#"
class Base { x: i32, name: string }
class Child : Base {
    y: i32,
    fn default(n: i32) {
        let b: Base = default(Base, n);
        self.x = b.x;
        self.name = b.name;
        self.y = n + 10;
    }
}
impl Base {
    fn default(x: i32) {
        self.x = x;
        self.name = "base";
    }
}
fn main() {
    let c: Child = default(Child, 5);
    print(c.x);
    print(c.name);
    print(c.y);
}
"#;

#[test]
fn child_default_uses_ancestor_default_matches_three_backends() {
    assert_three("ancestor-ctor", ANCESTOR_CTOR, "5\nbase\n15\n");
}

const NO_DEFAULT: &str = r#"
class Base { x: i32 }
class Child : Base { y: i32 }
fn main() {
    let c: Child = Child { x: 1, y: 2 };
    print(c.x + c.y);
}
"#;

#[test]
fn literal_construction_without_default_matches_three_backends() {
    assert_three("no-default", NO_DEFAULT, "3\n");
}

const COPY: &str = r#"
class Base { x: i32 }
class Child : Base { y: i32 }
fn bump(c: Child) -> Child {
    c.x = c.x + 1;
    c.y = c.y + 1;
    return c;
}
fn main() {
    let c: Child = Child { x: 1, y: 2 };
    let d: Child = bump(c);
    print(c.x);
    print(c.y);
    print(d.x);
    print(d.y);
}
"#;

#[test]
fn copy_semantics_cover_ancestor_fields_matches_three_backends() {
    assert_three("copy", COPY, "1\n2\n2\n3\n");
}

const OVERLOADS: &str = r#"
class Base { x: i32 }
class Child : Base {
    y: i32,
    fn default(n: i32) { self.x = n; self.y = 1; }
    fn default(s: string) { self.x = 2; self.y = 2; }
}
impl Base {
    fn default(n: i32) { self.x = n; }
}
fn main() {
    print(default(Child, 5).x);
    print(default(Child, "s").y);
}
"#;

#[test]
fn child_default_overloads_do_not_inherit_matches_three_backends() {
    assert_three("overloads", OVERLOADS, "5\n2\n");
}

/// 混合字段模板固定项：i32 + i64 + string + bool 混排，含祖先字段与 i64 写入。
const MIXED_TEMPLATE: &str = r#"
class MixBase { m: i32 }
class Mix : MixBase { a: i32, b: i64, c: string, d: bool }
fn main() {
    print(size_of(Mix));
    let v: Mix = Mix { m: 1, a: 2, b: 3i64, c: "x", d: true };
    print(v.m);
    print(v.a);
    print(v.b);
    print(v.c);
    print(v.d);
    v.b = 9i64;
    print(v.b);
}
"#;

#[test]
fn mixed_fields_template_matches_three_backends() {
    assert_three("mixed-template", MIXED_TEMPLATE, "24\n1\n2\n3\nx\ntrue\n9\n");
}

#[test]
fn multiple_parents_and_non_inheritable_parents_are_rejected() {
    assert_check_fails(
        "multi-parent",
        "class A {} class B {} class C : A, B {} fn main() {}",
        &["只支持单继承"],
    );
    assert_check_fails(
        "handle-parent",
        "class C : Handle {} fn main() {}",
        &["不可继承"],
    );
    assert_check_fails(
        "process-parent",
        "class C : Process {} fn main() {}",
        &["不可继承"],
    );
}

#[test]
fn inheritance_cycle_is_rejected() {
    assert_check_fails(
        "cycle",
        "class A : B {} class B : A {} fn main() {}",
        &["继承环"],
    );
}

#[test]
fn field_shadowing_is_rejected() {
    assert_check_fails(
        "shadow",
        "class A { x: i32 } class B : A { x: i32 } fn main() {}",
        &["字段遮蔽"],
    );
}

#[test]
fn override_signature_mismatch_names_parent_signature() {
    assert_check_fails(
        "override-mismatch",
        "class A { fn get(self, n: i32) -> i32 { return n; } } class B : A { fn get(self, s: string) -> i32 { return 1; } } fn main() {}",
        &["覆盖", "父类原签名", "fn get(self, i32) -> i32", "第 2 个参数"],
    );
}

#[test]
fn child_default_missing_parent_field_is_rejected() {
    assert_check_fails(
        "missing-parent-field",
        "class A { x: i32 } class B : A { y: i32, fn default(y: i32) { self.y = y; } } fn main() {}",
        &["缺少", "x"],
    );
}

#[test]
fn default_zero_match_hints_parent_not_participating() {
    assert_check_fails(
        "zero-match-parent",
        "class A { x: i32 } impl A { fn default(n: i32) { self.x = n; } } class B : A { y: i32, fn default(s: string) { self.y = 1; self.x = 2; } } fn main() { let b: B = default(B, 1); }",
        &["无匹配构造函数", "候选", "default(string)", "父类构造函数不参与匹配"],
    );
}

#[test]
fn implicit_up_and_down_cast_are_rejected() {
    assert_check_fails(
        "upcast",
        "class A { x: i32 } class B : A { y: i32 } fn main() { let b: B = B { x: 1, y: 2 }; let a: A = b; }",
        &["无隐式转换"],
    );
    assert_check_fails(
        "downcast",
        "class A { x: i32 } class B : A { y: i32 } fn main() { let a: A = A { x: 1 }; let b: B = a; }",
        &["无隐式转换"],
    );
    assert_check_fails(
        "func-arg-upcast",
        "class A { x: i32 } class B : A { y: i32 } fn take(a: A) {} fn main() { let b: B = B { x: 1, y: 2 }; take(b); }",
        &["无隐式转换"],
    );
}

#[test]
fn constructor_dispatch_syntax_is_rejected() {
    assert_check_fails(
        "ctor-dot",
        "class A { x: i32 } class B : A { y: i32, fn default() { self.x = 1; self.y = 2; } } fn main() { let b: B = B::default(); }",
        &["构造函数须用"],
    );
}

#[test]
fn self_construction_in_child_default_is_rejected() {
    assert_check_fails(
        "self-ctor-child",
        "class A { x: i32 } class B : A { y: i32, fn default() { let b: B = B { x: 1, y: 2 }; self.x = b.x; self.y = b.y; } } fn main() {}",
        &["自身类型"],
    );
}
