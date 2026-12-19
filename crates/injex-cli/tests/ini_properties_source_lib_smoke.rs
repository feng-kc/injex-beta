//! filetypes 阶段 2：`ini` / `properties` .ix 源码库端到端验收。
//!
//! 覆盖用户拍板项：
//! - 重复键：后者覆盖前者（properties 与 ini 均断言）；
//! - 空值；值中含 `=` / `:`（首个分隔符切分，其后原样保留）；注释行（`#` / `;`）；
//! - 124/125 字节与 148/149 段边界：解释器/native 对拍并断言超限抛 `InvalidArgument`；
//! - 读写回环：解释器 / native / WASM 三端逐字节对拍。
//!
//! wasm 不参与超长字面量边界对拍：`docs/LIB_DESIGN.md` 已登记的
//! “wasm 超长字符串字面量编译期截断”语义限制，待堆分配 string 轮解除。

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
    let p = std::env::temp_dir().join(format!("injex-iniprops-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn e2e_home() -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-iniprops-home-{}", std::process::id()));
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
    for lib in ["properties.ix", "ini.ix"] {
        assert!(
            dir.join(lib).is_file(),
            "缺少源码库 {}",
            dir.join(lib).display()
        );
    }
    dir.to_str().unwrap().to_owned()
}

/// 三端跑同一夹具并返回 (interp, native, wasm) 的归一化输出。
fn three_backends(dir: &Path, fixture: &Path, tag: &str, lib: &str) -> (String, String, String) {
    let fixture = fixture.to_str().unwrap();

    let interp = norm(&ok(
        &run_cli(&["run", fixture, "--lib-path", lib]),
        &format!("解释器 run（{}）", tag),
    ));

    let pkg = dir.join(format!("{}.injx", tag));
    ok(
        &run_cli(&[
            "build",
            fixture,
            "-m",
            "pkg",
            "-o",
            pkg.to_str().unwrap(),
            "--lib-path",
            lib,
        ]),
        &format!("build -m pkg（{}）", tag),
    );
    let wasm = norm(&ok(
        &Command::new(runtime_bin())
            .arg(&pkg)
            .output()
            .expect("injx 包应可运行"),
        &format!("injx 包（{}）", tag),
    ));

    let exe = dir.join(format!("{}{}", tag, std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&[
            "build",
            fixture,
            "-m",
            native_build_mode(),
            "-o",
            exe.to_str().unwrap(),
            "--lib-path",
            lib,
        ]),
        &format!("native build（{}）", tag),
    );
    let native = norm(&ok(
        &Command::new(&exe).output().expect("原生产物应可运行"),
        &format!("原生产物（{}）", tag),
    ));

    (interp, native, wasm)
}

const PROPERTIES_FIXTURE: &str = r##"import "properties";

fn main() {
    let src: string = "# comment\nname = alice\nurl=http://a=b:c\nempty=\nname = bob\n;tail\n";
    let pairs: Vec<string> = properties::parse(src);
    print(pairs.len());
    print(pairs.get(0), pairs.get(1));
    print(properties::lookup(src, "name"));
    print(properties::lookup(src, "url"));
    print(strlen(properties::lookup(src, "empty")));
    print(properties::write(pairs));
}
"##;

const PROPERTIES_EXPECTED: &str = "8\n\
                                    name alice\n\
                                    bob\n\
                                    http://a=b:c\n\
                                    0\n\
                                    name=alice\n\
                                    url=http://a=b:c\n\
                                    empty=\n\
                                    name=bob\n\
                                    \n";

#[test]
fn properties_three_backends() {
    let work = temp_dir("properties");
    let fixture = work.join("properties_case.ix");
    std::fs::write(&fixture, PROPERTIES_FIXTURE).unwrap();
    let lib = lib_dir();

    let (interp, native, wasm) = three_backends(&work, &fixture, "properties_case", &lib);
    assert_eq!(interp, PROPERTIES_EXPECTED, "解释器 properties 输出错误");
    assert_eq!(native, interp, "native properties 输出与解释器不一致");
    assert_eq!(wasm, interp, "wasm properties 输出与解释器不一致");
}

const INI_FIXTURE: &str = r##"import "ini";

fn main() {
    let src: string = "# top\n[db]\nhost=localhost\nport:5432\n[db]\nhost=127.0.0.1\nempty=\n[web]\nroute=/a=b:c\n";
    let triples: Vec<string> = ini::parse(src);
    print(triples.len());
    print(ini::lookup(src, "db", "host"));
    print(ini::lookup(src, "db", "port"));
    print(ini::lookup(src, "db", "empty"));
    print(ini::lookup(src, "web", "route"));
    print(ini::write(triples));
}
"##;

const INI_EXPECTED: &str = "15\n\
                            127.0.0.1\n\
                            5432\n\
                            \n\
                            /a=b:c\n\
                            [db]\n\
                            host=localhost\n\
                            port=5432\n\
                            host=127.0.0.1\n\
                            empty=\n\
                            [web]\n\
                            route=/a=b:c\n\
                            \n";

#[test]
fn ini_three_backends() {
    let work = temp_dir("ini");
    let fixture = work.join("ini_case.ix");
    std::fs::write(&fixture, INI_FIXTURE).unwrap();
    let lib = lib_dir();

    let (interp, native, wasm) = three_backends(&work, &fixture, "ini_case", &lib);
    assert_eq!(interp, INI_EXPECTED, "解释器 ini 输出错误");
    assert_eq!(native, interp, "native ini 输出与解释器不一致");
    assert_eq!(wasm, interp, "wasm ini 输出与解释器不一致");
}

fn write_boundary_fixture(dir: &Path) -> PathBuf {
    let f124 = "a".repeat(124);
    let f125 = "b".repeat(125);
    let seg148 = (0..148).map(|_| "x").collect::<Vec<_>>().join("\\n");
    let seg149 = (0..149).map(|_| "y").collect::<Vec<_>>().join("\\n");
    let src = format!(
        r#"fn main() {{
    try {{
        let x: Vec<string> = str_split("{f124}", ",");
        print("at124", x.len());
    }} catch e: InvalidArgument {{
        print("at124", "caught-limit");
    }}
    try {{
        let x: Vec<string> = str_split("{f125}", ",");
        print("at125", x.len());
    }} catch e: InvalidArgument {{
        print("at125", "caught-limit");
    }}
    try {{
        let x: Vec<string> = str_split("{seg148}", "\n");
        print("seg148", x.len());
    }} catch e: InvalidArgument {{
        print("seg148", "caught-limit");
    }}
    try {{
        let x: Vec<string> = str_split("{seg149}", "\n");
        print("seg149", x.len());
    }} catch e: InvalidArgument {{
        print("seg149", "caught-limit");
    }}
    print("done");
}}
"#
    );
    let file = dir.join("iniprops_boundary.ix");
    std::fs::write(&file, src).unwrap();
    file
}

const BOUNDARY_EXPECTED: &str = "at124 1\n\
                                 at125 caught-limit\n\
                                 seg148 148\n\
                                 seg149 caught-limit\n\
                                 done\n";

#[test]
fn ini_properties_boundaries_interp_native() {
    let work = temp_dir("boundary");
    let fixture = write_boundary_fixture(&work);
    let fixture = fixture.to_str().unwrap();

    let interp = ok(&run_cli(&["run", fixture]), "解释器 run（边界）");
    assert_eq!(norm(&interp), BOUNDARY_EXPECTED, "解释器边界输出错误");

    let exe = work.join(format!("iniprops_boundary{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&[
            "build",
            fixture,
            "-m",
            native_build_mode(),
            "-o",
            exe.to_str().unwrap(),
        ]),
        "native build（边界）",
    );
    let native = ok(
        &Command::new(&exe).output().expect("原生产物应可运行"),
        "原生产物（边界）",
    );
    assert_eq!(norm(&native), BOUNDARY_EXPECTED, "native 边界输出错误");
}
