//! 包管理格式 smoke：一层依赖解析、缺依赖/版本不符中文诊断、清单打包防误收、
//! 零配置 22~29 号回归与解释/WASM 诊断文本锁。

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
    let p = std::env::temp_dir().join(format!("injex-package-{}-{}", tag, std::process::id()));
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
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn desktop_available() -> bool {
    if !cfg!(target_os = "windows") || std::env::var_os("CI").is_some() {
        return false;
    }
    std::env::var("SESSIONNAME")
        .map(|s| s.contains("Console"))
        .unwrap_or(false)
}

#[test]
fn package_dependency_and_diagnostics() {
    let work = temp_dir("e2e");
    let repo = repo_root();
    let libs = repo.join("libs");
    let fixture = repo.join("examples").join("30_package_dep.ix");
    let fixture = fixture.to_str().unwrap();
    let lib_arg = libs.to_str().unwrap();

    // 解释 / WASM 维持既有 extern fn 诊断（库加载是编译期，无新面）
    let ran = cli().args(["run", fixture, "--lib-path", lib_arg]).output().expect("run 应完成");
    assert!(!ran.status.success(), "解释器应拒绝 extern fn");
    assert!(stderr(&ran).contains("extern fn 仅 native 后端支持"), "{}", stderr(&ran));
    let pkg = work.join("30.injx");
    let built_pkg = cli()
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", lib_arg])
        .output()
        .expect("pkg build 应完成");
    assert!(!built_pkg.status.success(), "WASM 应拒绝 extern fn");
    assert!(stderr(&built_pkg).contains("extern fn 仅 native 后端支持"), "{}", stderr(&built_pkg));

    // 清单打包：只收 .ix 与 pkg.toml，排除 .h
    let packed = work.join("pkglibs");
    let pack = cli()
        .args(["pack-libs", "--src", lib_arg, "--out", packed.to_str().unwrap()])
        .output()
        .expect("pack-libs 应完成");
    assert!(pack.status.success(), "pack-libs 失败: {}", stderr(&pack));
    assert!(packed.join("ext/pkg.toml").is_file());
    assert!(packed.join("ext/fastdemo.ix").is_file());
    assert!(packed.join("ext/windows/fastwinapi.ix").is_file());
    assert!(!packed.join("ext/fastgdi.h").exists(), "头文件不应进入打包清单");
    assert!(!packed.join("ext/fastshell32.h").exists(), "头文件不应进入打包清单");
    assert!(packed.join("macro/math.ix").is_file(), "零配置宏库应被收录");

    // 打包后的库树同样可解析两层依赖
    if desktop_available() {
        let exe = work.join("pkgdep.exe");
        let built = cli()
            .args(["build", fixture, "-m", "exe", "-o", exe.to_str().unwrap(), "--lib-path", packed.to_str().unwrap()])
            .output()
            .expect("exe build 应完成");
        assert!(built.status.success(), "native build 失败: {}", stderr(&built));
        let out = Command::new(&exe).output().expect("原生产物应运行");
        assert!(out.status.success(), "原生产物失败: {:?}", out);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "dep_ok");
    }

    // 缺依赖 / 版本不符中文诊断
    let test_libs = work.join("testlibs");
    std::fs::create_dir_all(test_libs.join("ext/windows")).unwrap();
    std::fs::write(test_libs.join("ext/badpkg.ix"), "fn probe() -> i64 { return 0i64; }\n").unwrap();
    std::fs::copy(libs.join("ext/windows/fastwinapi.ix"), test_libs.join("ext/windows/fastwinapi.ix")).unwrap();
    std::fs::copy(libs.join("ext/windows/pkg.toml"), test_libs.join("ext/windows/pkg.toml")).unwrap();
    let consumer = work.join("use_bad.ix");
    std::fs::write(&consumer, "import \"ext/badpkg\";\nfn main() { let x: i64 = badpkg::probe(); print(x); }\n").unwrap();

    std::fs::write(test_libs.join("ext/pkg.toml"),
        "[package.badpkg]\nversion = \"0.1.0\"\ndependencies = [\"ext/windows/no_such_lib@0.1.0\"]\n").unwrap();
    let missing = cli().args(["check", consumer.to_str().unwrap(), "--lib-path", test_libs.to_str().unwrap()])
        .output().expect("check 应完成");
    assert!(!missing.status.success(), "缺依赖应失败");
    assert!(stderr(&missing).contains("的依赖 'ext/windows/no_such_lib' 未找到"), "{}", stderr(&missing));

    std::fs::write(test_libs.join("ext/pkg.toml"),
        "[package.badpkg]\nversion = \"0.1.0\"\ndependencies = [\"ext/windows/fastwinapi@9.9.9\"]\n").unwrap();
    let mismatch = cli().args(["check", consumer.to_str().unwrap(), "--lib-path", test_libs.to_str().unwrap()])
        .output().expect("check 应完成");
    assert!(!mismatch.status.success(), "版本不符应失败");
    let err = stderr(&mismatch);
    assert!(err.contains("版本不符：需要 9.9.9，实际 0.1.0"), "{}", err);
}
