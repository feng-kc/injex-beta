//! Injex v0.5 L1 转译器：将受限 C / Python 子集转为 Injex 源码。
//!
//! 两个语言前端各自独立，但都产出统一的 [`TransNode`] 中间表示，再由
//! [`emit`] 降级为 `.ix` 文本。不可转译语法一律生成 TODO 注释并计入报告，
//! 绝不静默丢弃。

mod ast;
mod c;
mod emit;
mod python;
mod report;

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

pub use ast::{BinaryOp, Param, Position, TransNode, TransNodeKind};

/// 转译语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    /// C 的 L1 子集。
    C,
    /// Python 的 L1 子集。
    Python,
}

impl Language {
    /// 按文件扩展名推断语言。
    pub fn from_path(path: &Path) -> Option<Self> {
        match path.extension().and_then(|ext| ext.to_str()) {
            Some("c") => Some(Language::C),
            Some("py") => Some(Language::Python),
            _ => None,
        }
    }

    /// CLI 展示名。
    pub fn as_str(self) -> &'static str {
        match self {
            Language::C => "c",
            Language::Python => "python",
        }
    }
}

/// 转译错误，统一使用 `文件:行:列: 消息` 格式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranspileError {
    /// 文件名（可选，单源文件转译时附加）。
    pub file: Option<String>,
    /// 源位置。
    pub pos: Position,
    /// 错误描述。
    pub message: String,
}

impl TranspileError {
    /// 构造不带文件名的错误。
    pub fn new(pos: Position, message: impl Into<String>) -> Self {
        Self {
            file: None,
            pos,
            message: message.into(),
        }
    }

    /// 附加文件名。
    pub fn with_file(mut self, path: &Path) -> Self {
        self.file = Some(path.display().to_string());
        self
    }
}

impl fmt::Display for TranspileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.file {
            Some(file) => write!(f, "{}:{}: {}", file, self.pos, self.message),
            None => write!(f, "{}: {}", self.pos, self.message),
        }
    }
}

impl std::error::Error for TranspileError {}

/// 转译结果类型。
pub type Result<T> = std::result::Result<T, TranspileError>;

/// TODO 明细。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoDetail {
    /// 源行号。
    pub line: usize,
    /// 原代码。
    pub text: String,
}

/// 单文件统计。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileStats {
    /// 成功转译的语句数。
    pub success: usize,
    /// TODO 数。
    pub todos: usize,
    /// 完全放弃的文件/片段数。
    pub abandoned: usize,
    /// TODO 明细。
    pub todo_details: Vec<TodoDetail>,
}

impl FileStats {
    fn add_todo(&mut self, line: usize, text: &str) {
        self.todos += 1;
        self.todo_details.push(TodoDetail {
            line,
            text: text.to_owned(),
        });
    }
}

/// 单文件转译结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranspileResult {
    /// 生成的 Injex 源码。
    pub code: String,
    /// 统计信息。
    pub stats: FileStats,
}

/// 批量转译结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirReport {
    /// 各文件报告。
    pub entries: Vec<report::FileReport>,
    /// `report.md` 路径。
    pub report_path: PathBuf,
}

/// 转译源文本。
pub fn transpile_source(source: &str, lang: Language) -> Result<TranspileResult> {
    let nodes = match lang {
        Language::C => c::parse(source)?,
        Language::Python => python::parse(source)?,
    };
    let (code, success) = emit::emit_program(&nodes);
    let mut stats = FileStats {
        success,
        ..FileStats::default()
    };
    collect_todos(&nodes, &mut stats);
    Ok(TranspileResult { code, stats })
}

/// 转译单个文件。`lang` 为 `None` 时按扩展名推断。
pub fn transpile_file(path: &Path, lang: Option<Language>) -> Result<TranspileResult> {
    let lang = lang
        .or_else(|| Language::from_path(path))
        .ok_or_else(|| TranspileError::new(Position::default(), "无法从扩展名推断语言，请显式指定 --lang"))?;
    let source = fs::read_to_string(path)
        .map_err(|e| {
            TranspileError::new(Position::default(), format!("读取文件失败: {}", e))
                .with_file(path)
        })?;
    transpile_source(&source, lang).map_err(|e| e.with_file(path))
}

/// 批量转译目录（递归），输出目录保留相对路径并生成 `report.md`。
pub fn transpile_dir(input: &Path, output: &Path, lang: Language) -> Result<DirReport> {
    let mut files = Vec::new();
    collect_files(input, lang, &mut files)?;
    files.sort();

    let mut entries = Vec::new();
    for input_file in files {
        let rel = input_file.strip_prefix(input).unwrap_or(&input_file);
        let mut output_file = output.join(rel);
        output_file.set_extension("ix");
        let result = transpile_file(&input_file, Some(lang))?;
        fs::create_dir_all(
            output_file
                .parent()
                .unwrap_or_else(|| Path::new(".")),
        )
        .map_err(|e| {
            TranspileError::new(
                Position::default(),
                format!("创建输出目录失败: {}", e),
            )
        })?;
        fs::write(&output_file, &result.code).map_err(|e| {
            TranspileError::new(
                Position::default(),
                format!("写入 '{}' 失败: {}", output_file.display(), e),
            )
            .with_file(&input_file)
        })?;
        entries.push(report::FileReport {
            source: input_file.display().to_string(),
            output: output_file.display().to_string(),
            stats: result.stats,
        });
    }

    let report_path = output.join("report.md");
    fs::create_dir_all(output).map_err(|e| {
        TranspileError::new(Position::default(), format!("创建输出目录失败: {}", e))
    })?;
    fs::write(&report_path, report::render(&entries)).map_err(|e| {
        TranspileError::new(
            Position::default(),
            format!("写入 '{}' 失败: {}", report_path.display(), e),
        )
    })?;
    Ok(DirReport { entries, report_path })
}

fn collect_files(dir: &Path, lang: Language, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = fs::read_dir(dir).map_err(|e| {
        TranspileError::new(
            Position::default(),
            format!("读取目录 '{}' 失败: {}", dir.display(), e),
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| {
            TranspileError::new(Position::default(), format!("读取目录项失败: {}", e))
        })?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, lang, out)?;
        } else if Language::from_path(&path) == Some(lang) {
            out.push(path);
        }
    }
    Ok(())
}

fn collect_todos(nodes: &[TransNode], stats: &mut FileStats) {
    for node in nodes {
        match &node.kind {
            TransNodeKind::Todo { line, text } => stats.add_todo(*line, text),
            TransNodeKind::Function { body, .. } | TransNodeKind::While { body, .. } => {
                collect_todos(body, stats)
            }
            TransNodeKind::If {
                then_body,
                else_body,
                ..
            } => {
                collect_todos(then_body, stats);
                collect_todos(else_body, stats);
            }
            TransNodeKind::Var { init: Some(expr), .. }
            | TransNodeKind::Assign { value: expr, .. }
            | TransNodeKind::Expr(expr)
            | TransNodeKind::Unary { expr, .. }
            | TransNodeKind::Return { value: Some(expr), .. } => {
                collect_todos(std::slice::from_ref(expr.as_ref()), stats)
            }
            TransNodeKind::Binary { lhs, rhs, .. } => {
                collect_todos(std::slice::from_ref(lhs.as_ref()), stats);
                collect_todos(std::slice::from_ref(rhs.as_ref()), stats);
            }
            TransNodeKind::Call { args, .. } | TransNodeKind::VecLiteral { items: args, .. } => {
                collect_todos(args, stats)
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_types_and_function_mapping() {
        let src = r#"
int add(int a, int b) { return a + b; }
long main() {
    long x = 42L;
    char c = 'a';
    printf("%d\n", add(1, 2));
    return 0L;
}
"#;
        let out = transpile_source(src, Language::C).unwrap();
        assert!(out.code.contains("fn add(a: i32, b: i32) -> i32"));
        assert!(out.code.contains("fn main() -> i64"));
        assert!(out.code.contains("let x: i64 = 42i64;"));
        assert!(out.code.contains("let c: u8 = 97;"));
        assert!(out.code.contains("print(add(1, 2));"));
        assert_eq!(out.stats.todos, 0);
    }

    #[test]
    fn c_for_loop_lowers_to_while() {
        let src = "int main() { for (int i = 0; i < 3; i++) { printf(\"%d\\n\", i); } return 0; }";
        let out = transpile_source(src, Language::C).unwrap();
        assert!(out.code.contains("let i: i32 = 0;"), "{}", out.code);
        assert!(out.code.contains("while (i < 3)"), "{}", out.code);
        assert!(out.code.contains("i = (i + 1);"), "{}", out.code);
        assert_eq!(out.stats.todos, 0);
    }

    #[test]
    fn c_unsupported_emits_todo_and_stats() {
        let src = "int main() { double r = 1.5; printf(\"%f\\n\", r); return 0; }";
        let out = transpile_source(src, Language::C).unwrap();
        assert!(out.code.contains("TODO(transpile)"), "{}", out.code);
        assert!(out.code.contains("浮点字面量"), "{}", out.code);
        assert_eq!(out.stats.todos, 2);
        assert_eq!(out.stats.todo_details.len(), 2);
        assert_eq!(out.stats.todo_details[0].line, 1);
    }

    #[test]
    fn python_function_if_and_for_mapping() {
        let src = r#"
def add(a: int, b: int) -> int:
    return a + b

def main():
    x = 42
    if x > 10:
        print("big")
    for i in range(3):
        print(add(x, i))
"#;
        let out = transpile_source(src, Language::Python).unwrap();
        assert!(out.code.contains("fn add(a: i32, b: i32) -> i32"));
        assert!(out.code.contains("fn main()"));
        assert!(out.code.contains("let x: i32 = 42;"));
        assert!(out.code.contains("if (x > 10)"), "{}", out.code);
        assert!(out.code.contains("let i: i32 = 0;"), "{}", out.code);
        assert!(out.code.contains("while (i < 3)"), "{}", out.code);
        assert_eq!(out.stats.todos, 0);
    }

    #[test]
    fn python_reassign_uses_assign_not_let() {
        let src = "def main():\n    x = 1\n    x = x + 1\n";
        let out = transpile_source(src, Language::Python).unwrap();
        assert!(out.code.contains("let x: i32 = 1;"), "{}", out.code);
        assert!(out.code.contains("x = (x + 1);"), "{}", out.code);
        assert_eq!(out.code.matches("let x:").count(), 1);
    }

    #[test]
    fn python_unsupported_emits_todo_and_stats() {
        let src = "def main():\n    class X:\n        pass\n    import os\n    print(\"ok\")\n";
        let out = transpile_source(src, Language::Python).unwrap();
        assert!(out.code.contains("TODO(transpile)"), "{}", out.code);
        assert!(out.stats.todos >= 2, "todos={}", out.stats.todos);
        assert_eq!(out.stats.todo_details.len(), out.stats.todos);
    }

    #[test]
    fn language_inference_and_errors() {
        assert_eq!(Language::from_path(Path::new("a.c")), Some(Language::C));
        assert_eq!(Language::from_path(Path::new("a.py")), Some(Language::Python));
        assert_eq!(Language::from_path(Path::new("a.txt")), None);
        let err = transpile_source("int main() { int x = ; }", Language::C).unwrap_err();
        assert!(!err.to_string().is_empty());
    }
}
