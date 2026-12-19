//! filetypes 阶段 5：`toml` .ix 源码库端到端验收。
//!
//! 表头事件行（ttable / tarray-table）作 path 前缀，与 yaml 栈式方案同构；
//! 类型化值解析覆盖整数/浮点/布尔/字面串/日期时间/数组/内联表。三后端逐字节对拍。

use std::path::PathBuf;
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-toml-{}-{}", tag, std::process::id()));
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
    assert!(dir.join("toml.ix").is_file(), "缺少源码库 {}", dir.join("toml.ix").display());
    dir.to_str().unwrap().to_owned()
}

fn three_backends(fixture: &str, name: &str, expected: &str) {
    let work = temp_dir(name);
    let src = work.join(format!("{}.ix", name));
    std::fs::write(&src, fixture).unwrap();
    let src = src.to_str().unwrap();
    let lib = lib_dir();

    let interp = ok(&run_cli(&["run", src, "--lib-path", &lib]), "解释器 run");
    assert_eq!(norm(&interp), expected, "解释器输出错误: {}", interp);

    let pkg = work.join(format!("{}.injx", name));
    ok(
        &run_cli(&["build", src, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", &lib]),
        "build -m pkg",
    );
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime",
    );

    let exe = work.join(format!("{}{}", name, std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&[
            "build", src, "-m", native_build_mode(), "-o", exe.to_str().unwrap(),
            "--lib-path", &lib,
        ]),
        "native build",
    );
    let native = ok(&Command::new(&exe).output().expect("原生产物应可运行"), "native 产物");

    assert_eq!(norm(&wasm), expected, "wasm 输出与解释器不一致: {}", wasm);
    assert_eq!(norm(&native), expected, "native 输出与解释器不一致: {}", native);
}

const FUNCTIONAL_FIXTURE: &str = r##"import "toml";

fn main() {
    let src: string = "t = \"demo\"\n[s]\nh = \"loc\"\np = 8080\nok = true\narr = [1, 2]\n[[a]]\nn = \"x\"\n[[a]]\nn = \"y\"\n";
    let rows: Vec<Vec<string> > = toml::parse(src);
    print(rows.len());
    print(toml::lookup(rows, "$.t"));
    print(toml::lookup(rows, "$.s.h"));
    print(toml::lookup(rows, "$.s.p"));
    print(toml::lookup(rows, "$.s.ok"));
    print(toml::lookup(rows, "$.s.arr"));
    print(toml::lookup(rows, "$.a[0].n"));
    print(toml::lookup(rows, "$.a[1].n"));
    print(toml::write(rows));
}
"##;

const FUNCTIONAL_EXPECTED: &str = "10\n\
                                    \"demo\"\n\
                                    \"loc\"\n\
                                    8080\n\
                                    true\n\
                                    [1,2]\n\
                                    \"x\"\n\
                                    \"y\"\n\
                                    t = \"demo\"\n\
                                    [s]\n\
                                    h = \"loc\"\n\
                                    p = 8080\n\
                                    ok = true\n\
                                    arr = [1,2]\n\
                                    [[a]]\n\
                                    n = \"x\"\n\
                                    [[a]]\n\
                                    n = \"y\"\n\n";

#[test]
fn toml_source_lib_functional_three_backends() {
    three_backends(FUNCTIONAL_FIXTURE, "toml_functional", FUNCTIONAL_EXPECTED);
}

const TYPED_FIXTURE: &str = r##"import "toml";

fn main() {
    let src: string = "v = 1_000\nf = 3.14\nb = false\nlit = 'raw'\ndt = 1979-05-27T07:32:00Z\ninline = { x = 1, y = 2 }\n";
    let rows: Vec<Vec<string> > = toml::parse(src);
    print(rows.len());
    print(toml::lookup(rows, "$.v"));
    print(toml::lookup(rows, "$.f"));
    print(toml::lookup(rows, "$.b"));
    print(toml::lookup(rows, "$.lit"));
    print(toml::lookup(rows, "$.dt"));
    print(toml::lookup(rows, "$.inline"));
    print(toml::write(rows));
}
"##;

const TYPED_EXPECTED: &str = "6\n\
                              1000\n\
                              3.14\n\
                              false\n\
                              \"raw\"\n\
                              \"1979-05-27T07:32:00Z\"\n\
                              {\"x\":1,\"y\":2}\n\
                              v = 1000\n\
                              f = 3.14\n\
                              b = false\n\
                              lit = \"raw\"\n\
                              dt = \"1979-05-27T07:32:00Z\"\n\
                              inline = {\"x\":1,\"y\":2}\n\n";

#[test]
fn toml_typed_values_three_backends() {
    three_backends(TYPED_FIXTURE, "toml_typed", TYPED_EXPECTED);
}
