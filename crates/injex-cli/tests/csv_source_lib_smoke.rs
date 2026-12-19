//! filetypes 阶段 1：`csv` .ix 源码库端到端验收。
//!
//! 覆盖：
//! 1. 递归下降解析（引号字段、"" 转义、CRLF）与 write 回环 —— 三端逐字节对拍；
//! 2. 252/253 字节字段边界与固定结果区 74/75 段边界 —— 三端对拍，
//!    超限走可 catch 的 `InvalidArgument`，不静默截断。
//!
//! 旧 295/297B 分段字面量已被 74/75 段（147/149B）夹具取代；295/297B 字面量
//! 本身超过 252B 槽，wasm 侧会在函数入口抛 `InvalidArgument`，解释器/native 仍
//! 按长字面量继续运行，该差异见 `string_api_smoke.rs::long_literal_wasm_diff`。

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-csv-lib-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn e2e_home() -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-csv-lib-home-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn runtime_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_injex"))
        .parent()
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

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .env("HOME", e2e_home())
        .env("USERPROFILE", e2e_home())
        .args(args)
        .output()
        .expect("运行 injex 二进制应成功")
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        out.status.success(),
        "{}: stdout={}, stderr={}",
        ctx,
        stdout,
        stderr
    );
    stdout
}

fn norm(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn lib_dir() -> String {
    let dir = repo_root().join("tests").join("libsrc");
    assert!(
        dir.join("csv.ix").is_file(),
        "缺少源码库 {}",
        dir.join("csv.ix").display()
    );
    dir.to_str().unwrap().to_owned()
}

const FUNCTIONAL: &str = r#"import "csv";

fn main() {
    let src: string = "a,b\r\n\"x,y\",z\n";
    let fields: Vec<string> = csv::parse(src);
    print(fields.len());
    print(fields.get(0), fields.get(1), fields.get(2), fields.get(3));
    print(csv::nrows(src));
    print(csv::field_at(src, 2, 1, 0));
    let out: string = csv::write(fields, 2);
    print(out);
}
"#;

const FUNCTIONAL_EXPECTED: &str = "4\n\
                                    a b x,y z\n\
                                    2\n\
                                    x,y\n\
                                    a,b\n\
                                    \"x,y\",z\n";

#[test]
fn csv_source_lib_functional_three_backends() {
    let work = temp_dir("functional");
    let fixture = work.join("csv_functional.ix");
    std::fs::write(&fixture, FUNCTIONAL).unwrap();
    let lib = lib_dir();
    let fixture = fixture.to_str().unwrap();

    let interp = ok(
        &run_cli(&["run", fixture, "--lib-path", &lib]),
        "解释器 run（csv 功能）",
    );
    assert_eq!(
        norm(&interp),
        FUNCTIONAL_EXPECTED,
        "解释器 csv 功能输出错误: {}",
        interp
    );

    let pkg = work.join("csv_functional.injx");
    ok(
        &run_cli(&[
            "build",
            fixture,
            "-m",
            "pkg",
            "-o",
            pkg.to_str().unwrap(),
            "--lib-path",
            &lib,
        ]),
        "build -m pkg（csv 功能）",
    );
    let wasm = ok(
        &Command::new(runtime_bin())
            .arg(&pkg)
            .output()
            .expect("injx 包应可运行"),
        "injx 包（csv 功能）",
    );

    let exe = work.join(format!("csv_functional{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&[
            "build",
            fixture,
            "-m",
            native_build_mode(),
            "-o",
            exe.to_str().unwrap(),
            "--lib-path",
            &lib,
        ]),
        "native build（csv 功能）",
    );
    let native = ok(
        &Command::new(&exe).output().expect("原生产物应可运行"),
        "原生产物（csv 功能）",
    );

    let interp = norm(&interp);
    assert_eq!(norm(&wasm), interp, "wasm csv 功能输出与解释器不一致");
    assert_eq!(norm(&native), interp, "native csv 功能输出与解释器不一致");
}

fn write_boundary_fixture(dir: &Path) -> PathBuf {
    let f252 = "a".repeat(252);
    // 74 段正好压线；75 段越界。用逐行单字段，避免整行超过 252 字节的字符串槽限制。
    let seg74 = (0..74).map(|_| "x").collect::<Vec<_>>().join("\\n");
    let seg75 = (0..75).map(|_| "y").collect::<Vec<_>>().join("\\n");

    let src = format!(
        r#"fn main() {{
    try {{
        let x: Vec<string> = str_split("{f252}", ",");
        print("at252", x.len());
    }} catch e: InvalidArgument {{
        print("at252", "caught-limit");
    }}
    try {{
        let v: Vec<u8> = [];
        let i: i32 = 0;
        while i < 253 {{
            v.push(i32_to_u8(98));
            i = i + 1;
        }}
        let x: Vec<string> = str_split(str_from_bytes(v), ",");
        print("at253", x.len());
    }} catch e: InvalidArgument {{
        print("at253", "caught-limit");
    }}
    try {{
        let x: Vec<string> = str_split("{seg74}", "\n");
        print("seg74", x.len());
    }} catch e: InvalidArgument {{
        print("seg74", "caught-limit");
    }}
    try {{
        let x: Vec<string> = str_split("{seg75}", "\n");
        print("seg75", x.len());
    }} catch e: InvalidArgument {{
        print("seg75", "caught-limit");
    }}
    print("done");
}}
"#
    );
    let file = dir.join("csv_boundary.ix");
    std::fs::write(&file, src).unwrap();
    file
}

const BOUNDARY_EXPECTED: &str = "at252 1\n\
                                 at253 caught-limit\n\
                                 seg74 74\n\
                                 seg75 caught-limit\n\
                                 done\n";

#[test]
fn csv_boundaries_three_backends() {
    let work = temp_dir("boundary");
    let fixture = write_boundary_fixture(&work);
    let fixture = fixture.to_str().unwrap();

    let interp = ok(&run_cli(&["run", fixture]), "解释器 run（csv 边界）");
    assert_eq!(
        norm(&interp),
        BOUNDARY_EXPECTED,
        "解释器边界输出错误: {}",
        interp
    );

    let pkg = work.join("csv_boundary.injx");
    ok(
        &run_cli(&[
            "build",
            fixture,
            "-m",
            "pkg",
            "-o",
            pkg.to_str().unwrap(),
        ]),
        "build -m pkg（csv 边界）",
    );
    let wasm = ok(
        &Command::new(runtime_bin())
            .arg(&pkg)
            .output()
            .expect("injx 包应可运行"),
        "injx 包（csv 边界）",
    );
    assert_eq!(
        norm(&wasm),
        norm(&interp),
        "wasm 边界输出与解释器不一致: {}",
        wasm
    );

    let exe = work.join(format!("csv_boundary{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&[
            "build",
            fixture,
            "-m",
            native_build_mode(),
            "-o",
            exe.to_str().unwrap(),
        ]),
        "native build（csv 边界）",
    );
    let native = ok(
        &Command::new(&exe).output().expect("原生产物应可运行"),
        "原生产物（csv 边界）",
    );
    assert_eq!(
        norm(&native),
        BOUNDARY_EXPECTED,
        "native 边界输出错误: {}",
        native
    );
}
