//! 库系统节 4 端到端：库源码经 `injex build --lib` 真实 CLI 打包为 `.ixlib`，
//! 消费者 `use` 后调用点展开 + 类型推断；同时覆盖双定位、local-wins、
//! “未导出符号”与“无可执行代码”四类跨库链接语义。
//!
//! fixture `tests/libsrc/mylib.ix` 是唯一的库源真相来源（不再用 API 手搓 token 流）。
//! CLI 以真实二进制运行消费者，verbose 日志走 stderr，不污染 stdout 程序输出。

use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-s4-e2e-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// 节 5 起 `build --lib` 会写全局缓存；把子进程的 HOME 重定向到临时目录，
/// 避免测试污染真实用户目录（也不在 C 盘留构建产物）。
fn e2e_home() -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-s4-e2e-home-{}", std::process::id()));
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// 用真实 CLI 把 `tests/libsrc/mylib.ix` 打包为 `<dir>/mylib.ixlib`。
fn build_library_via_cli(dir: &Path) -> PathBuf {
    let src = repo_root().join("tests").join("libsrc").join("mylib.ix");
    assert!(src.exists(), "缺少库源夹具 {}", src.display());
    let out = dir.join("mylib.ixlib");
    let result = Command::new(env!("CARGO_BIN_EXE_injex"))
        .env("HOME", e2e_home())
        .env("USERPROFILE", e2e_home())
        .arg("build")
        .arg("--lib")
        .arg(&src)
        .arg("-o")
        .arg(&out)
        .output()
        .expect("运行 injex build --lib 应成功");
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        result.status.success(),
        "build --lib 失败: stdout={}, stderr={}",
        stdout,
        stderr
    );
    assert!(out.is_file(), "未生成 {}", out.display());
    out
}

/// 把内联消费者源码写到独立临时目录并返回路径。
fn write_consumer(tag: &str, src: &str) -> PathBuf {
    let dir = temp_dir(tag);
    let file = dir.join(format!("{}.ix", tag));
    std::fs::write(&file, src).unwrap();
    file
}

fn run_cli(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .env("HOME", e2e_home())
        .env("USERPROFILE", e2e_home())
        .args(args)
        .output()
        .expect("运行 injex 二进制应成功")
}

#[test]
fn lib_macro_export_end_to_end() {
    let lib_dir = temp_dir("lib");
    let lib_path = build_library_via_cli(&lib_dir);
    let fixture = repo_root().join("tests").join("lib_macro_export.ix");
    assert!(fixture.exists(), "缺少验收夹具 {}", fixture.display());

    let out = run_cli(&[
        "run",
        fixture.to_str().unwrap(),
        "--lib-path",
        lib_dir.to_str().unwrap(),
        "--verbose",
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "injex run 失败: stdout={}, stderr={}",
        stdout,
        stderr
    );
    assert_eq!(stdout.trim_end(), "1\n42", "展开与类型推断输出错误: {}", stdout);
    assert!(
        stderr.contains("已装载库 'mylib'") && stderr.contains("mylib.ixlib"),
        "verbose 日志未含库名/来源路径: stderr={}",
        stderr
    );
    assert!(lib_path.exists());
}

#[test]
fn lib_ir_error_carries_call_site_and_library_rule_location() {
    // 无期望类型上下文：宏展开产生的 [] 在 IR lowering 报错，须同时给出
    // 消费者调用点（AppError::Located 的文件前缀 + 宏调用链）与库内规则位置。
    let lib_dir = temp_dir("double_loc_lib");
    build_library_via_cli(&lib_dir);
    let consumer = write_consumer(
        "double_loc",
        "import \"mylib\";\nfn main() {\n    mylib::empty_vec!();\n}\n",
    );
    let pkg = lib_dir.join("out.injx");
    let out = run_cli(&[
        "build",
        consumer.to_str().unwrap(),
        "-m",
        "pkg",
        "-o",
        pkg.to_str().unwrap(),
        "--lib-path",
        lib_dir.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "无上下文空 Vec 应报错: stderr={}", stderr);
    assert!(stderr.contains("无法推断空 Vec 的元素类型"), "{}", stderr);
    assert!(stderr.contains("宏调用链"), "{}", stderr);
    assert!(stderr.contains("库内规则位置"), "{}", stderr);
    assert!(stderr.contains("mylib/mylib.ix"), "{}", stderr);
}

#[test]
fn lib_local_wins_shadow_log_goes_to_stderr_only() {
    // 本地 fn helper 与库 mylib::helper 同名：只打印遮蔽日志到 stderr，
    // 不进错误流；程序正常输出本地 helper 的返回值。
    let lib_dir = temp_dir("shadow_lib");
    build_library_via_cli(&lib_dir);
    let consumer = write_consumer(
        "shadow",
        "import \"mylib\";\nfn helper() -> i32 { return 7; }\nfn main() { print(helper()); }\n",
    );
    let out = run_cli(&[
        "run",
        consumer.to_str().unwrap(),
        "--lib-path",
        lib_dir.to_str().unwrap(),
        "--verbose",
    ]);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout={}, stderr={}", stdout, stderr);
    assert_eq!(stdout.trim_end(), "7", "{}", stdout);
    assert!(
        stderr.contains("本地 fn helper 遮蔽了库 mylib::helper"),
        "遮蔽日志缺失或走错流: stderr={}",
        stderr
    );
}

#[test]
fn lib_rejects_undefined_qualified_symbol() {
    let lib_dir = temp_dir("undef_lib");
    build_library_via_cli(&lib_dir);
    let consumer = write_consumer(
        "undef",
        "import \"mylib\";\nfn main() { mylib::nope(); }\n",
    );
    let out = run_cli(&[
        "run",
        consumer.to_str().unwrap(),
        "--lib-path",
        lib_dir.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "未导出符号应报错: stderr={}", stderr);
    assert!(
        stderr.contains("库 'mylib' 未导出符号 'nope'"),
        "{}",
        stderr
    );
}

#[test]
fn lib_rejects_call_to_library_function_body() {
    // 符号解析成功但 .ixlib 不含可执行代码：明确报错，不静默降级为“未定义函数”。
    let lib_dir = temp_dir("nocode_lib");
    build_library_via_cli(&lib_dir);
    let consumer = write_consumer(
        "nocode",
        "import \"mylib\";\nfn main() { print(mylib::helper()); }\n",
    );
    let out = run_cli(&[
        "run",
        consumer.to_str().unwrap(),
        "--lib-path",
        lib_dir.to_str().unwrap(),
    ]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "真实函数调用应报错: stderr={}", stderr);
    assert!(
        stderr.contains("库符号 'mylib::helper' 已解析但 .ixlib 不含可执行代码"),
        "{}",
        stderr
    );
}
