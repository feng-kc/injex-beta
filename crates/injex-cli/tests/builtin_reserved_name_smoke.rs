//! 内置模块保留名加固（模块系统前置）：
//! 1. `build --lib` 不得造出名为 `symbiosis` 的 .ixlib——该库永远不会被 `use` 装载，
//!    构建期必须直接报错并指明“内置保留名”。
//! 2. `import "symbiosis";` 行为不变（语法接受、运行时忽略），共享常量改造不得破坏既有语义。
//!
//! 名单由 injex_ir::BUILTIN_MODULES 单一维护；保留名校验与装载侧豁免共用同一集合。

use std::path::PathBuf;
use std::process::Command;

fn temp_home(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-builtin-rsv-{}-{}", tag, std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn cli(args: &[&std::ffi::OsStr], home: &PathBuf) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .env("HOME", home)
        .env("USERPROFILE", home)
        .args(args)
        .output()
        .expect("运行 injex 二进制应成功")
}

#[test]
fn build_lib_rejects_builtin_reserved_name() {
    let home = temp_home("reject");
    let dir = temp_home("reject-src");
    // 库名取自 file_stem，故源文件必须叫 symbiosis.ix。
    let src = dir.join("symbiosis.ix");
    std::fs::write(&src, "fn foo() -> i32 { return 1; }\n").unwrap();
    let out = dir.join("symbiosis.ixlib");

    let result = cli(
        &[
            std::ffi::OsStr::new("build"),
            std::ffi::OsStr::new("--lib"),
            src.as_os_str(),
            std::ffi::OsStr::new("-o"),
            out.as_os_str(),
        ],
        &home,
    );
    let err = String::from_utf8_lossy(&result.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&result.stdout).into_owned();
    assert!(
        !result.status.success(),
        "内置保留名应被拒绝: stdout={}, stderr={}",
        stdout,
        err
    );
    assert!(
        err.contains("内置") && err.contains("保留名"),
        "错误文案须指明“内置保留名”: stdout={}, stderr={}",
        stdout,
        err
    );
    assert!(
        !out.exists(),
        "被拒绝时不应生成 .ixlib 死库: {}",
        out.display()
    );
}

#[test]
fn build_lib_rejects_builtin_api_namespace_names() {
    // host/inject/net/mem 是内置 API 命名空间前缀，造出的库会与宿主 API 路径冲突，
    // 构建期必须一并拒绝（与内置模块同为保留名）。
    let home = temp_home("reject-api");
    for name in ["host", "inject", "net", "mem"] {
        let dir = temp_home(&format!("reject-api-{}", name));
        let src = dir.join(format!("{}.ix", name));
        std::fs::write(&src, "fn foo() -> i32 { return 1; }\n").unwrap();
        let out = dir.join(format!("{}.ixlib", name));

        let result = cli(
            &[
                std::ffi::OsStr::new("build"),
                std::ffi::OsStr::new("--lib"),
                src.as_os_str(),
                std::ffi::OsStr::new("-o"),
                out.as_os_str(),
            ],
            &home,
        );
        let err = String::from_utf8_lossy(&result.stderr).into_owned();
        assert!(
            !result.status.success(),
            "内置 API 前缀 '{}' 应被拒绝: stderr={}",
            name,
            err
        );
        assert!(
            err.contains("保留名"),
            "错误文案须指明保留名（{}）: stderr={}",
            name,
            err
        );
        assert!(!out.exists(), "被拒绝时不应生成 {} 死库", name);
    }
}

#[test]
fn non_reserved_library_name_still_builds() {
    // 反例：非保留名照常构建，确认校验没有误伤普通库。
    let home = temp_home("allow");
    let dir = temp_home("allow-src");
    let src = dir.join("mylib.ix");
    std::fs::write(&src, "fn foo() -> i32 { return 1; }\n").unwrap();
    let out = dir.join("mylib.ixlib");

    let result = cli(
        &[
            std::ffi::OsStr::new("build"),
            std::ffi::OsStr::new("--lib"),
            src.as_os_str(),
            std::ffi::OsStr::new("-o"),
            out.as_os_str(),
        ],
        &home,
    );
    assert!(
        result.status.success(),
        "普通库名应可构建: stderr={}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(out.is_file(), "未生成 {}", out.display());
}

#[test]
fn import_symbiosis_remains_ignored_after_shared_constant_change() {
    // 共享常量改造后，`import "symbiosis";` 仍须“语法接受、运行时忽略”，不找 .ixlib。
    let home = temp_home("import");
    let dir = temp_home("import-src");
    let src = dir.join("main.ix");
    std::fs::write(
        &src,
        "import \"symbiosis\";\nfn main() { print(\"ok\"); }\n",
    )
    .unwrap();

    let result = cli(&[std::ffi::OsStr::new("run"), src.as_os_str()], &home);
    let out = String::from_utf8_lossy(&result.stdout).into_owned();
    let err = String::from_utf8_lossy(&result.stderr).into_owned();
    assert!(
        result.status.success(),
        "import symbiosis 应被忽略: stdout={}, stderr={}",
        out,
        err
    );
    assert_eq!(out.trim_end(), "ok", "stdout={}", out);
    assert!(
        !err.contains("未找到"),
        "不应去磁盘找 symbiosis.ixlib: stderr={}",
        err
    );
}

#[test]
fn std_is_builtin_import_ignored_and_reserved_for_build() {
    // std 已在 BUILTIN_MODULES 登记：import "std" 语法接受、运行时忽略，不找 .ixlib；
    // 构建期造同名库须被保留名校验拒绝（与装载侧共用集合）。
    let home = temp_home("std-builtin");
    let dir = temp_home("std-builtin-src");

    // 1) import "std" 被忽略。
    let main = dir.join("main.ix");
    std::fs::write(&main, "import \"std\";\nfn main() { print(\"ok\"); }\n").unwrap();
    let run = cli(&[std::ffi::OsStr::new("run"), main.as_os_str()], &home);
    let out = String::from_utf8_lossy(&run.stdout);
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success(),
        "import std 应被忽略: stdout={}, stderr={}",
        out,
        err
    );
    assert_eq!(out.trim_end(), "ok", "stdout={}", out);
    assert!(!err.contains("未找到"), "不应去磁盘找 std.ixlib: stderr={}", err);

    // 2) build --lib 造 std 库被拒。
    let libsrc = dir.join("std.ix");
    std::fs::write(&libsrc, "fn foo() -> i32 { return 1; }\n").unwrap();
    let libout = dir.join("std.ixlib");
    let build = cli(
        &[
            std::ffi::OsStr::new("build"),
            std::ffi::OsStr::new("--lib"),
            libsrc.as_os_str(),
            std::ffi::OsStr::new("-o"),
            libout.as_os_str(),
        ],
        &home,
    );
    let berr = String::from_utf8_lossy(&build.stderr).into_owned();
    assert!(
        !build.status.success(),
        "std 作为内置保留名应拒绝构建: stderr={}",
        berr
    );
    assert!(berr.contains("保留名"), "错误须指明保留名: stderr={}", berr);
    assert!(!libout.exists(), "不应生成 std.ixlib 死库");
}
