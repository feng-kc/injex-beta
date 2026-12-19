//! filetypes 阶段 4：`yaml` .ix 源码库端到端验收。
//!
//! 缩进栈直出扁平 token 行 `Vec<Vec<string>>`，与 json 同构；功能用例覆盖嵌套映射、
//! 块序列、序列内联对象、标量/空容器与 lookup/write 回环；锚点/引用/合并键按
//! ISSUE-13 显式抛 InvalidArgument。三后端逐字节对拍。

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
    let p = std::env::temp_dir().join(format!("injex-yaml-{}-{}", tag, std::process::id()));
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
    assert!(dir.join("yaml.ix").is_file(), "缺少源码库 {}", dir.join("yaml.ix").display());
    dir.to_str().unwrap().to_owned()
}

const FIXTURE: &str = r##"import "yaml";

fn main() {
    let src: string = "name: alice\naddr:\n  city: paris\ntags:\n  - red\npeople:\n  - name: bob\n    age: 25\n";
    let rows: Vec<Vec<string> > = yaml::parse(src);
    print(rows.len());
    print(yaml::lookup(rows, "$.name"));
    print(yaml::lookup(rows, "$.addr.city"));
    print(yaml::lookup(rows, "$.tags[0]"));
    print(yaml::lookup(rows, "$.people[0].name"));
    print(yaml::write(rows));
}
"##;

const EXPECTED: &str = "15\n\
                        \"alice\"\n\
                        \"paris\"\n\
                        \"red\"\n\
                        \"bob\"\n\
                        {\"name\":\"alice\",\"addr\":{\"city\":\"paris\"},\"tags\":[\"red\"],\"people\":[{\"name\":\"bob\",\"age\":25}]}\n";

#[test]
fn yaml_source_lib_functional_three_backends() {
    let work = temp_dir("functional");
    let fixture = work.join("yaml_case.ix");
    std::fs::write(&fixture, FIXTURE).unwrap();
    let fixture = fixture.to_str().unwrap();
    let lib = lib_dir();

    let interp = ok(&run_cli(&["run", fixture, "--lib-path", &lib]), "解释器 run yaml_case.ix");
    assert_eq!(norm(&interp), EXPECTED, "解释器 yaml 输出错误: {}", interp);

    let pkg = work.join("yaml_case.injx");
    ok(
        &run_cli(&["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", &lib]),
        "build -m pkg",
    );
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime",
    );

    let exe = work.join(format!("yaml_case{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&[
            "build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap(),
            "--lib-path", &lib,
        ]),
        "native build",
    );
    let native = ok(&Command::new(&exe).output().expect("原生产物应可运行"), "native 产物");

    assert_eq!(norm(&wasm), EXPECTED, "wasm yaml 输出与解释器不一致: {}", wasm);
    assert_eq!(norm(&native), EXPECTED, "native yaml 输出与解释器不一致: {}", native);
}

// ISSUE-13：锚点/引用/合并键本期不支持，显式抛可 catch 的 InvalidArgument。
const ANCHOR_FIXTURE: &str = r##"import "yaml";

fn probe(label: string, src: string) {
    try {
        let rows: Vec<Vec<string> > = yaml::parse(src);
        print(label, "parsed", rows.len());
    } catch e: InvalidArgument {
        print(label, "caught-invalid-argument");
    }
}

fn main() {
    probe("amp", "base: &anchor value\nref: *anchor\n");
    probe("star", "ref: *anchor\n");
    probe("merge", "<<: *base\na: 1\n");
    probe("seq_amp", "tags:\n  - &a red\n");
    probe("ok", "a: 1\nb: 2\n");
}
"##;

const ANCHOR_EXPECTED: &str = "amp caught-invalid-argument\n\
                               star caught-invalid-argument\n\
                               merge caught-invalid-argument\n\
                               seq_amp caught-invalid-argument\n\
                               ok parsed 4\n";

#[test]
fn yaml_anchor_rejected_three_backends() {
    let work = temp_dir("anchor");
    let fixture = work.join("yaml_anchor.ix");
    std::fs::write(&fixture, ANCHOR_FIXTURE).unwrap();
    let fixture = fixture.to_str().unwrap();
    let lib = lib_dir();

    let interp = ok(&run_cli(&["run", fixture, "--lib-path", &lib]), "解释器 run yaml_anchor.ix");
    assert_eq!(norm(&interp), ANCHOR_EXPECTED, "解释器锚点用例输出错误: {}", interp);

    let pkg = work.join("yaml_anchor.injx");
    ok(
        &run_cli(&["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", &lib]),
        "build -m pkg（锚点）",
    );
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime（锚点）",
    );

    let exe = work.join(format!("yaml_anchor{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&[
            "build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap(),
            "--lib-path", &lib,
        ]),
        "native build（锚点）",
    );
    let native = ok(&Command::new(&exe).output().expect("原生产物应可运行"), "native 产物（锚点）");

    assert_eq!(norm(&wasm), ANCHOR_EXPECTED, "wasm 锚点用例输出与解释器不一致: {}", wasm);
    assert_eq!(norm(&native), ANCHOR_EXPECTED, "native 锚点用例输出与解释器不一致: {}", native);
}
