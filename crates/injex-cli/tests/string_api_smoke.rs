//! 字符串内建端到端验收（分步：本文件先验证解释器，三后端对拍在实施②追加）。
//!
//! 语义按 `docs/STRING_API_DESIGN.md` 用户拍板：纯字节、越界可 catch、
//! to_string(f64) 固定 6 位与 print 对齐。夹具 `tests/string_api.ix` 覆盖 14 个内建。

use std::path::PathBuf;
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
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
    assert!(
        out.status.success(),
        "{}: stdout={}, stderr={}",
        ctx,
        stdout,
        stderr
    );
    stdout
}

const EXPECTED: &str = "5\n\
                        101\n\
                        ell\n\
                        2\n\
                        -1\n\
                        a b c\n\
                        hi\n\
                        -42\n\
                        9000000000\n\
                        1.500000\n\
                        7\n\
                        9000000000\n\
                        65\n\
                        2.500000\n\
                        true\n\
                        a\\nb\n\
                        a\n\
                        b\n\
                        2\n\
                        65 66\n\
                        caught-oob\n\
                        done\n";

#[test]
fn string_builtins_interpreter() {
    let fixture = repo_root().join("tests").join("string_api.ix");
    assert!(fixture.is_file(), "缺少夹具 {}", fixture.display());
    let out = run_cli(&["run", fixture.to_str().unwrap()]);
    let stdout = ok(&out, "解释器 run string_api.ix");
    assert_eq!(stdout, EXPECTED, "解释器输出错误: {}", stdout);
}
