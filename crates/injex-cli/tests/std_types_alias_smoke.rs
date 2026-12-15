//! std_types 别名回归（A 方案：IR 零改动，直接映射到现有类型）。
//!
//! 5 个映射：int→i32、unsigned_int→i64、float→f64、double→f64、char→u8。
//! - 可用类型（int/unsigned_int/char）：别名声明与原生声明的变量双向赋值，无转换。
//! - float/double：f64 在语言里"预留未实现"，别名映射正确性用"使用即报既有 f64 未实现诊断"
//!   来锁定——若别名没映射到 F64 而落到别的类型，诊断会不同。
//! - unsigned_int 仅名字语义：别名层不做无符号范围校验，负数赋值也不因 "unsigned" 名字报错。

use std::path::PathBuf;
use std::process::{Command, Output};

fn home() -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-alias-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn run_source(tag: &str, src: &str) -> Output {
    let dir = std::env::temp_dir().join(format!("injex-alias-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .env("HOME", home())
        .env("USERPROFILE", home())
        .arg("run")
        .arg(&file)
        .output()
        .expect("运行 injex 二进制应成功")
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{}: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

#[test]
fn int_alias_bidirectional_assignment() {
    let src = "fn main() {\n\
                 let a: int = 42;\n\
                 let b: i32 = a;\n\
                 let c: int = b;\n\
                 print(c);\n\
               }\n";
    assert_eq!(ok(&run_source("int", src), "int↔i32").trim(), "42");
}

#[test]
fn unsigned_int_alias_bidirectional_assignment() {
    // 用 i64 字面量后缀（现有 i64 规则）；验证别名与 i64 双向赋值无转换。
    let src = "fn main() {\n\
                 let a: unsigned_int = 5i64;\n\
                 let b: i64 = a;\n\
                 let c: unsigned_int = b;\n\
                 print(c);\n\
               }\n";
    assert_eq!(ok(&run_source("uint", src), "unsigned_int↔i64").trim(), "5");
}

#[test]
fn char_alias_bidirectional_assignment() {
    let src = "fn main() {\n\
                 let a: char = 65;\n\
                 let b: u8 = a;\n\
                 let c: char = b;\n\
                 print(c);\n\
               }\n";
    assert_eq!(ok(&run_source("char", src), "char↔u8").trim(), "65");
}

#[test]
fn float_and_double_aliases_map_to_f64() {
    // f64 预留未实现：别名若正确映射到 F64，使用时应触发既有"f64 尚未实现"诊断。
    for (tag, ty) in [("float", "float"), ("double", "double")] {
        let src = format!("fn main() {{ let x: {} = 1; print(x); }}\n", ty);
        let out = run_source(tag, &src);
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success(), "{} 应触发既有 f64 未实现诊断", ty);
        assert!(
            stderr.contains("f64")
                && (stderr.contains("不支持") || stderr.contains("尚未实现")),
            "{} 应报 f64 不支持/尚未实现（证明映射到 F64）: {}",
            ty,
            stderr
        );
    }
}

#[test]
fn unsigned_int_has_no_runtime_unsigned_check() {
    // 别名边界：名字叫 unsigned 但别名层不做无符号校验——负数/零/正数赋值均应通过。
    let src = "fn main() {\n\
                 let a: unsigned_int = 0i64;\n\
                 let b: unsigned_int = 2147483647i64;\n\
                 let c: unsigned_int = -5i64;\n\
                 print(a);\n\
                 print(b);\n\
                 print(c);\n\
               }\n";
    let out = ok(&run_source("uint-range", src), "unsigned_int 无符号校验边界");
    assert_eq!(out.trim(), "0\n2147483647\n-5");
}
