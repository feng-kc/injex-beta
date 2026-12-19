//! filetypes 阶段 3：`json` .ix 源码库端到端验收。
//!
//! 二维 token 行 `Vec<Vec<string>>` 直接复用嵌套 Vec 链式方法推断修复；
//! 功能用例覆盖对象/数组/字符串转义/数字/布尔/null/空容器与重复 key 查找，
//! 三后端逐字节对拍。252/74 边界三端对拍；超长字面量差异另见
//! `string_api_smoke.rs::long_literal_wasm_diff`。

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
    let p = std::env::temp_dir().join(format!("injex-json-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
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
        .args(args)
        .output()
        .expect("运行 injex 二进制应成功")
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{}: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

fn norm(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn lib_dir() -> String {
    let dir = repo_root().join("tests").join("libsrc");
    assert!(dir.join("json.ix").is_file(), "缺少源码库 {}", dir.join("json.ix").display());
    dir.to_str().unwrap().to_owned()
}

const FIXTURE: &str = r##"import "json";

fn main() {
    let src: string = "{ \"name\": \"alice\", \"age\": 30, \"ok\": true, \"nil\": null, \"arr\": [1, \"a\\nb\", {\"k\": \"v\"}], \"empty\": {}, \"list\": [] }";
    let rows: Vec<Vec<string> > = json::parse(src);
    print(rows.len());
    print(json::lookup(rows, "$.name"));
    print(json::lookup(rows, "$.arr[1]"));
    print(json::lookup(rows, "$.arr[2].k"));
    print(json::write(rows));
}
"##;

const EXPECTED: &str = "17\n\
                        \"alice\"\n\
                        \"a\\nb\"\n\
                        \"v\"\n\
                        {\"name\":\"alice\",\"age\":30,\"ok\":true,\"nil\":null,\"arr\":[1,\"a\\nb\",{\"k\":\"v\"}],\"empty\":{},\"list\":[]}\n";

#[test]
fn json_source_lib_functional_three_backends() {
    let work = temp_dir("functional");
    let fixture = work.join("json_case.ix");
    std::fs::write(&fixture, FIXTURE).unwrap();
    let fixture = fixture.to_str().unwrap();
    let lib = lib_dir();

    let interp = ok(&run_cli(&["run", fixture, "--lib-path", &lib]), "解释器 run json_case.ix");
    assert_eq!(norm(&interp), EXPECTED, "解释器 json 输出错误: {}", interp);

    let pkg = work.join("json_case.injx");
    ok(
        &run_cli(&["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", &lib]),
        "build -m pkg",
    );
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime",
    );

    let exe = work.join(format!("json_case{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&[
            "build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap(),
            "--lib-path", &lib,
        ]),
        "native build",
    );
    let native = ok(&Command::new(&exe).output().expect("原生产物应可运行"), "native 产物");

    assert_eq!(norm(&wasm), EXPECTED, "wasm json 输出与解释器不一致: {}", wasm);
    assert_eq!(norm(&native), EXPECTED, "native json 输出与解释器不一致: {}", native);
}

fn write_boundary_fixture(dir: &Path) -> PathBuf {
    let f252 = "a".repeat(252);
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
    let file = dir.join("json_boundary.ix");
    std::fs::write(&file, src).unwrap();
    file
}

const BOUNDARY_EXPECTED: &str = "at252 1\n\
                                 at253 caught-limit\n\
                                 seg74 74\n\
                                 seg75 caught-limit\n\
                                 done\n";

// 还债轮第 4 项：js_fail 必须显式抛 InvalidArgument，消息即内部 tag，
// 不再经 parse_i32 降级为 "parse_i32 无法解析: ..."。三端逐字节对拍。
fn write_malformed_fixture(dir: &Path) -> PathBuf {
    let src = r##"import "json";
fn main() {
    try {
        let rows: Vec<Vec<string> > = json::parse("1 2");
        print("no-catch", rows.len());
    } catch e: InvalidArgument {
        print("caught", e.message);
    }
}
"##;
    let file = dir.join("json_malformed.ix");
    std::fs::write(&file, src).unwrap();
    file
}

#[test]
fn json_malformed_explicit_throw_three_backends() {
    let work = temp_dir("malformed");
    let fixture = write_malformed_fixture(&work);
    let fixture = fixture.to_str().unwrap();
    let lib = lib_dir();

    let interp = ok(
        &run_cli(&["run", fixture, "--lib-path", &lib]),
        "解释器 run json_malformed.ix",
    );
    assert_eq!(norm(&interp), "caught parse-eof\n", "解释器 js_fail 显式抛消息错误");

    let pkg = work.join("json_malformed.injx");
    ok(
        &run_cli(&["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", &lib]),
        "build -m pkg",
    );
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime",
    );
    assert_eq!(norm(&wasm), "caught parse-eof\n", "wasm js_fail 显式抛消息错误");

    let exe = work.join(format!("json_malformed{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&[
            "build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap(),
            "--lib-path", &lib,
        ]),
        "native build",
    );
    let native = ok(&Command::new(&exe).output().expect("原生产物应可运行"), "native 产物");
    assert_eq!(norm(&native), "caught parse-eof\n", "native js_fail 显式抛消息错误");
}

#[test]
fn json_boundaries_three_backends() {
    let work = temp_dir("boundary");
    let fixture = write_boundary_fixture(&work);
    let fixture = fixture.to_str().unwrap();

    let interp = ok(&run_cli(&["run", fixture]), "解释器 run（边界）");
    assert_eq!(norm(&interp), BOUNDARY_EXPECTED, "解释器边界输出错误");

    let pkg = work.join("json_boundary.injx");
    ok(
        &run_cli(&["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()]),
        "build -m pkg（边界）",
    );
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime（边界）",
    );
    assert_eq!(norm(&wasm), norm(&interp), "wasm 边界输出与解释器不一致");

    let exe = work.join(format!("json_boundary{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&["build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap()]),
        "native build（边界）",
    );
    let native = ok(
        &Command::new(&exe).output().expect("原生产物应可运行"),
        "原生产物（边界）",
    );
    assert_eq!(norm(&native), BOUNDARY_EXPECTED, "native 边界输出错误");
}
