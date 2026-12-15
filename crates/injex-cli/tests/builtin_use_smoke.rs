//! 内置模块 import 回归：模块系统第一版把 `use` 换成 `import "<名>"` 后，必须继续豁免
//! 内置模块 `symbiosis`（其宿主 API 由 IR/运行时直接提供，没有 `symbiosis.ixlib`）。
//! 同时锁定 `use` 已废弃（当轮即报错、零过渡）。
//!
//! `tests/hello.ix` 含 `import "symbiosis";`，正是 CI 的 native-backends / wasm-backend /
//! macos job 第一步就跑的夹具；本测试用真实 CLI 锁住它不再报“库 symbiosis 未找到”。

use std::path::PathBuf;
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

#[test]
fn import_symbiosis_is_ignored_and_hello_runs() {
    let fixture = repo_root().join("tests").join("hello.ix");
    assert!(fixture.exists(), "缺少夹具 {}", fixture.display());

    // run：解释器路径，输出 big/45。
    let run = Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("run")
        .arg(&fixture)
        .output()
        .expect("运行 injex 二进制应成功");
    let out = String::from_utf8_lossy(&run.stdout);
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "injex run 失败: out={}, err={}", out, err);
    assert_eq!(out.trim_end(), "big\n45", "{}", out);
    assert!(
        !err.contains("symbiosis") || !err.contains("未找到"),
        "内置模块被误当外部库装载: {}",
        err
    );

    // check：静态检查走同一条装载路径，也须成功。
    let check = Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("check")
        .arg(&fixture)
        .output()
        .expect("运行 injex check 应成功");
    let cerr = String::from_utf8_lossy(&check.stderr);
    assert!(
        check.status.success(),
        "injex check 失败: out={}, err={}",
        String::from_utf8_lossy(&check.stdout),
        cerr
    );
}

#[test]
fn use_statement_is_rejected_end_to_end() {
    // 拍板：use 当轮即报错、零过渡；真实 CLI 须拒绝并给出 import 迁移提示。
    let dir = std::env::temp_dir().join(format!("injex-use-rejected-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("legacy.ix");
    std::fs::write(&src, "use symbiosis;\nfn main() { print(\"x\"); }\n").unwrap();

    let run = Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("run")
        .arg(&src)
        .output()
        .expect("运行 injex 二进制应成功");
    let stderr = String::from_utf8_lossy(&run.stderr).into_owned();
    let stdout = String::from_utf8_lossy(&run.stdout).into_owned();
    assert!(
        !run.status.success(),
        "use 应被拒绝: stdout={}, stderr={}",
        stdout,
        stderr
    );
    assert!(
        stderr.contains("use 已废弃") && stderr.contains("import"),
        "错误须提示 use 废弃并指向 import: stdout={}, stderr={}",
        stdout,
        stderr
    );
}
