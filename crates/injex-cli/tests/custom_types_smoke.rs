//! 自定义类型第一版端到端：白名单运算符脱糖 + 槽位向量字段顺序。
//!
//! 运算符仅映射 `add/sub/mul/div/eq/lt/gt/neg/index`，仅左侧 dispatch；
//! 错误文案必须给出“请写 p + 1”这类用户写法，而不是内部修饰名。

use std::fs;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn run_source(tag: &str, src: &str, extra: &[&str]) -> Output {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("injex-custom-{}-{}-{}", tag, std::process::id(), n));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("case.ix");
    fs::write(&file, src).unwrap();
    let mut args = vec!["run", file.to_str().unwrap()];
    args.extend_from_slice(extra);
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(&args)
        .output()
        .expect("运行 injex 应成功")
}

fn runtime_bin() -> std::path::PathBuf {
    let cli = std::path::PathBuf::from(env!("CARGO_BIN_EXE_injex"));
    cli.parent()
        .unwrap()
        .join(format!("injex-runtime{}", std::env::consts::EXE_SUFFIX))
}

/// 原生后端构建模式与文件扩展名按宿主平台选择：
/// `-m exe` 产出 MSVC COFF 对象，只能在 Windows 链接；Linux 用 `-m elf`、macOS 用 `-m macho`。
fn native_build_mode() -> &'static str {
    match std::env::consts::OS {
        "windows" => "exe",
        "macos" => "macho",
        _ => "elf",
    }
}

fn native_exe_name(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join(format!("case{}", std::env::consts::EXE_SUFFIX))
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{} 失败: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

const OVERLOAD_SOURCE: &str = r#"
struct Point { x: i32, y: i32 }
impl Point {
    fn add(self, other: Point) -> Point {
        return Point { x: self.x + other.x, y: self.y + other.y };
    }
    fn sub(self, other: i32) -> i32 { return self.x - other; }
    fn mul(self, other: i32) -> i32 { return self.x * other; }
    fn div(self, other: i32) -> i32 { return self.x / other; }
    fn eq(self, other: i32) -> bool { return self.x == other; }
    fn lt(self, other: i32) -> bool { return self.x < other; }
    fn gt(self, other: i32) -> bool { return self.x > other; }
    fn neg(self) -> i32 { return 0 - self.x; }
    fn index(self, i: i32) -> i32 { return self.x + i; }
}
fn main() {
    let p: Point = Point { x: 10, y: 3 };
    let q: Point = Point { x: 1, y: 2 };
    let r: Point = p + q;
    print(r.x);
    print(p - 4);
    print(p * 2);
    print(p / 2);
    print(p == 10);
    print(p < 11);
    print(p > 9);
    print(-p);
    print(p[5]);
}
"#;

#[test]
fn whitelist_operators_dispatch_to_left_side_methods() {
    let out = ok(&run_source("overload", OVERLOAD_SOURCE, &[]), "运算符正例");
    assert_eq!(
        out.trim(),
        "11\n6\n20\n5\ntrue\ntrue\ntrue\n-10\n15",
        "运算符脱糖结果错误: {}",
        out
    );
}

#[test]
fn overloads_work_in_native_and_package_backends() {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("injex-overload-backends-{}-{}", std::process::id(), n));
    fs::create_dir_all(&dir).unwrap();
    let src = dir.join("case.ix");
    fs::write(&src, OVERLOAD_SOURCE).unwrap();

    let exe = native_exe_name(&dir);
    let build_exe = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", src.to_str().unwrap(), "-m", native_build_mode(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("原生后端 build 应成功");
    ok(&build_exe, "原生后端 build");
    let native_out = ok(&Command::new(&exe).output().expect("原生产物应运行"), "原生产物");

    let pkg = dir.join("case.injx");
    let build_pkg = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", src.to_str().unwrap(), "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("build -m pkg 应成功");
    ok(&build_pkg, "build -m pkg");
    let package_out = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "injx 包",
    );

    let expected = "11\n6\n20\n5\ntrue\ntrue\ntrue\n-10\n15";
    let norm = |s: &str| s.replace("\r\n", "\n");
    assert_eq!(norm(native_out.trim()), expected, "原生运算符输出错误: {}", native_out);
    assert_eq!(norm(package_out.trim()), expected, "WASM 包运算符输出错误: {}", package_out);
}

#[test]
fn nested_struct_uses_declaration_order_slots() {
    let src = "struct Inner { a: i32 }\n\
               struct Outer { x: i32, inner: Inner }\n\
               fn main() {\n\
                 let o: Outer = Outer { x: 1, inner: Inner { a: 2 } };\n\
                 print(o.x);\n\
                 print(o.inner.a);\n\
                 o.x = 9;\n\
                 o.inner.a = 7;\n\
                 print(o.x);\n\
                 print(o.inner.a);\n\
               }\n";
    let out = ok(&run_source("nested", src, &[]), "嵌套 struct");
    assert_eq!(out.trim(), "1\n2\n9\n7", "槽位字段映射错误: {}", out);
}

/// 每个白名单运算符都要给出“请写 …”诊断，且不暴露内部修饰名。
#[test]
fn each_operator_error_teaches_user_facing_syntax() {
    let cases: &[(&str, &str, &str)] = &[
        ("add", "1 + p", "请写 p + 1"),
        ("sub", "1 - p", "请写 p - 1"),
        ("mul", "1 * p", "请写 p * 1"),
        ("div", "1 / p", "请写 p / 1"),
        ("eq", "1 == p", "请写 p == 1"),
        ("lt", "1 < p", "请写 p < 1"),
        ("gt", "1 > p", "请写 p > 1"),
        ("neg", "-p", "请写 -p"),
        ("index", "p[0]", "请写 p[0]"),
    ];
    for (tag, expr, hint) in cases {
        // neg / index 不需要方法即可触发“请写 …”；二元运算则定义方法但把自定义类型放右侧。
        let methods = if *tag == "neg" || *tag == "index" {
            ""
        } else {
            match *tag {
                "add" => "impl P { fn add(self, o: i32) -> i32 { return o; } }\n",
                "sub" => "impl P { fn sub(self, o: i32) -> i32 { return o; } }\n",
                "mul" => "impl P { fn mul(self, o: i32) -> i32 { return o; } }\n",
                "div" => "impl P { fn div(self, o: i32) -> i32 { return o; } }\n",
                "eq" => "impl P { fn eq(self, o: i32) -> bool { return self.x == o; } }\n",
                "lt" => "impl P { fn lt(self, o: i32) -> bool { return self.x < o; } }\n",
                "gt" => "impl P { fn gt(self, o: i32) -> bool { return self.x > o; } }\n",
                _ => unreachable!(),
            }
        };
        let src = format!(
            "struct P {{ x: i32 }}\n{}fn main() {{\n    let p: P = P {{ x: 1 }};\n    print({});\n}}\n",
            methods, expr
        );
        let out = run_source(tag, &src, &[]);
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success(), "{} 应报错: stderr={}", tag, stderr);
        assert!(stderr.contains(hint), "{} 缺少用户写法提示: stderr={}", tag, stderr);
        assert!(
            !stderr.contains("__impl_"),
            "{} 泄露了内部修饰名: stderr={}",
            tag,
            stderr
        );
    }
}

#[test]
fn non_whitelisted_operators_are_not_mapped() {
    // `!=` 不在白名单：即便定义了 `ne` 方法也不得被运算符调用。
    // 默认相等语义下 struct(P) 与 i32 不相等，故输出 true；若误映射则为 false。
    let src = "struct P { x: i32 }\n\
               impl P { fn ne(self, o: i32) -> bool { return false; } }\n\
               fn main() { let p: P = P { x: 1 }; print(p != 1); }\n";
    let out = run_source("not_whitelisted", src, &[]);
    let stdout = ok(&out, "白名单外运算符");
    assert_eq!(stdout.trim(), "true", "白名单外运算符被错误映射: {}", stdout);
}
