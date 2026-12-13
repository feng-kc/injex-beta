//! 库系统节 3 端到端冒烟：库导出宏 + 消费者 use + 调用点展开 + 类型推断正确。
//!
//! fixture 用节 2 的格式工具 `build_library` 构造（不手改二进制），CLI 以真实二进制
//! 运行 `tests/lib_macro_export.ix`，断言输出 `1\n42` 且 verbose 日志可见库名与来源路径。

use std::path::{Path, PathBuf};
use std::process::Command;

use injex_codegen::{
    build_library, ExportedMacro, ExportedRule, LibraryInput, MacroModel, SrcPos,
};
use injex_lexer::{Position, Token, TokenKind};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn write_empty_vec_library(dir: &Path) -> PathBuf {
    // 与 `macro_rules! empty_vec { () => { [] } }` 等价：
    // take_group 去掉最外层括号，故 pattern 为空、template 为 `[` `]`。
    let m = ExportedMacro {
        name: "mylib::empty_vec".to_owned(),
        pos: SrcPos::new(0, Position::new(3, 1)),
        rules: vec![ExportedRule {
            pos: SrcPos::new(0, Position::new(4, 1)),
            pattern: vec![],
            template: vec![
                Token { kind: TokenKind::LBracket, pos: Position::new(4, 16) },
                Token { kind: TokenKind::RBracket, pos: Position::new(4, 17) },
            ],
        }],
    };
    let inputs: Vec<String> = Vec::new();
    let input = LibraryInput {
        name: "mylib",
        macro_model: MacroModel::Full,
        macros: &[m],
        exports: &inputs,
        defined_permissions: &inputs,
        exported_permissions: &inputs,
        source_files: &["src/lib.ix".to_owned()],
    };
    let bytes = build_library(&input).expect("构造 mylib.ixlib 应成功");
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join("mylib.ixlib");
    std::fs::write(&path, bytes).unwrap();
    path
}

fn temp_dir(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("injex-s3-e2e-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn lib_macro_export_end_to_end() {
    let root = repo_root();
    let lib_dir = temp_dir("lib");
    let lib_path = write_empty_vec_library(&lib_dir);
    let fixture = root.join("tests").join("lib_macro_export.ix");
    assert!(fixture.exists(), "缺少验收夹具 {}", fixture.display());

    let out = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["run"])
        .arg(&fixture)
        .args(["--lib-path"])
        .arg(&lib_dir)
        .arg("--verbose")
        .output()
        .expect("运行 injex 二进制应成功");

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
    // 防御：fixture 确实来自工具构造的 .ixlib，未手改二进制。
    assert!(lib_path.exists());
}
