//! filetypes 阶段 6（收官）：`html` .ix 源码库端到端验收。
//!
//! 属性以 kind=s@attr 编进扁平主序，元素 e{/e}/e/，文本 s，CDATA/注释/声明各自 kind；
//! 覆盖嵌套、同名兄弟下标、自闭合、实体解码、属性读取与 write 回环。三后端逐字节对拍。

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
    let p = std::env::temp_dir().join(format!("injex-html-{}-{}", tag, std::process::id()));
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
    assert!(dir.join("html.ix").is_file(), "缺少源码库 {}", dir.join("html.ix").display());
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

// 覆盖：嵌套元素、属性（引号）、文本、同名兄弟 [i] 下标、自闭合、实体解码、
// CDATA、注释、属性读取与 write 回环。源 81 字节，write 输出 81 字节，均在 wasm 124 字节槽内。
const FIXTURE: &str = r##"import "html";

fn main() {
    let src: string = "<r a=\"1&amp;2\"><p id=\"x\">hi</p><p>b&lt;c</p><br/><![CDATA[raw<&]]><!--note--></r>";
    let rows: Vec<Vec<string> > = html::parse(src);
    print(rows.len());
    print(html::attr(rows, "$.r", "a"));
    print(html::lookup(rows, "$.r.p"));
    print(html::attr(rows, "$.r.p", "id"));
    print(html::lookup(rows, "$.r.p[1]"));
    print(html::write(rows));
}
"##;

const EXPECTED: &str = "13\n\
                        \"1&2\"\n\
                        \"hi\"\n\
                        \"x\"\n\
                        \"b<c\"\n\
                        <r a=\"1&amp;2\"><p id=\"x\">hi</p><p>b&lt;c</p><br/><![CDATA[raw<&]]><!--note--></r>\n";

#[test]
fn html_source_lib_functional_three_backends() {
    three_backends(FIXTURE, "html_functional", EXPECTED);
}

// XML 侧：声明、DOCTYPE 跳过、自闭合、嵌套下标、无引号属性，验证同一库覆盖 XML。
const XML_FIXTURE: &str = r##"import "html";

fn main() {
    let src: string = "<?xml version=\"1.0\"?><!DOCTYPE r><r><n v=ok/><n>v</n></r>";
    let rows: Vec<Vec<string> > = html::parse(src);
    print(rows.len());
    print(html::attr(rows, "$.r.n", "v"));
    print(html::lookup(rows, "$.r.n[1]"));
    print(html::write(rows));
}
"##;

const XML_EXPECTED: &str = "8\n\
                            \"ok\"\n\
                            \"v\"\n\
                            <?xml version=\"1.0\"?><r><n v=\"ok\"/><n>v</n></r>\n";

#[test]
fn html_xml_subset_three_backends() {
    three_backends(XML_FIXTURE, "html_xml", XML_EXPECTED);
}
