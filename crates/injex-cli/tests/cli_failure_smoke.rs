//! CLI 失败路径断言：每个子命令至少一条「坏输入 → 中文诊断」（见 docs/TESTING.md 第 3 节）。
//! bindgen / pack-libs / --dll / build 包依赖。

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
    let p = std::env::temp_dir().join(format!("injex-clifail-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn cli() -> Command {
    let home = temp_dir("home");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_injex"));
    cmd.env("HOME", &home).env("USERPROFILE", &home);
    cmd
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

fn assert_fail(out: &Output, marker: &str, ctx: &str) {
    assert!(!out.status.success(), "{} 应失败", ctx);
    assert!(stderr(out).contains(marker), "{} 缺少诊断 '{}': {}", ctx, marker, stderr(out));
}

#[test]
fn bindgen_failure_paths() {
    let work = temp_dir("bindgen");
    for (content, marker) in [
        ("#ifdef WIN32\nint f(void);\n#endif\n", "不支持条件编译预处理指令"),
        ("#define MAX(a, b) a\n", "不支持函数式宏"),
        ("class Foo { int x; };\n", "不支持的 C++ 构造"),
        ("int f(void);\nMyType g(int x);\n", "未映射的 C 类型 'MyType'"),
    ] {
        let h = work.join("bad.h");
        std::fs::write(&h, content).unwrap();
        let out = cli().args(["bindgen", h.to_str().unwrap(), "-o", work.join("bad.ix").to_str().unwrap()])
            .output().expect("bindgen 应完成");
        assert_fail(&out, marker, "bindgen 坏输入");
        assert!(stderr(&out).contains("bad.h:"), "诊断应带行号: {}", stderr(&out));
    }
}

#[test]
fn pack_libs_failure_path() {
    let work = temp_dir("pack");
    let missing_src = work.join("no_such_src");
    let out = cli()
        .args(["pack-libs", "--src", missing_src.to_str().unwrap(), "--out", work.join("out").to_str().unwrap()])
        .output()
        .expect("pack-libs 应完成");
    assert_fail(&out, "源库根目录不存在", "pack-libs 坏输入");
}

#[test]
fn dll_flag_failure_path() {
    let fixture = repo_root().join("examples").join("24_dll.ix");
    for backend in ["解释器", "WASM"] {
        let mut c = cli();
        if backend == "解释器" {
            c.args(["run", fixture.to_str().unwrap(), "--dll"]);
        } else {
            c.args(["build", fixture.to_str().unwrap(), "-m", "pkg", "--dll", "-o",
                temp_dir("dl").join("x.injx").to_str().unwrap()]);
        }
        let out = c.output().expect("应完成");
        assert_fail(&out, &format!("--dll 仅 native 后端支持；当前后端：{}", backend), "--dll 坏后端");
    }
}

#[test]
fn package_dep_failure_paths() {
    let work = temp_dir("pkg");
    let libs = work.join("testlibs");
    std::fs::create_dir_all(libs.join("ext/windows")).unwrap();
    std::fs::write(libs.join("ext/badpkg.ix"), "fn probe() -> i64 { return 0i64; }\n").unwrap();
    std::fs::copy(repo_root().join("libs/ext/windows/fastwinapi.ix"), libs.join("ext/windows/fastwinapi.ix")).unwrap();
    std::fs::copy(repo_root().join("libs/ext/windows/pkg.toml"), libs.join("ext/windows/pkg.toml")).unwrap();
    let consumer = work.join("use_bad.ix");
    std::fs::write(&consumer, "import \"ext/badpkg\";\nfn main() { let x: i64 = badpkg::probe(); print(x); }\n").unwrap();

    std::fs::write(libs.join("ext/pkg.toml"),
        "[package.badpkg]\nversion = \"0.1.0\"\ndependencies = [\"ext/windows/no_such_lib@0.1.0\"]\n").unwrap();
    let missing = cli().args(["check", consumer.to_str().unwrap(), "--lib-path", libs.to_str().unwrap()])
        .output().expect("check 应完成");
    assert_fail(&missing, "的依赖 'ext/windows/no_such_lib' 未找到", "缺依赖");

    std::fs::write(libs.join("ext/pkg.toml"),
        "[package.badpkg]\nversion = \"0.1.0\"\ndependencies = [\"ext/windows/fastwinapi@9.9.9\"]\n").unwrap();
    let mismatch = cli().args(["check", consumer.to_str().unwrap(), "--lib-path", libs.to_str().unwrap()])
        .output().expect("check 应完成");
    assert_fail(&mismatch, "版本不符：需要 9.9.9，实际 0.1.0", "版本不符");
}
