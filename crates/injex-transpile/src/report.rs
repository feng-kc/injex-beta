//! 批量转译报告生成。

use crate::FileStats;

/// 单文件报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileReport {
    /// 源文件路径。
    pub source: String,
    /// 输出文件路径。
    pub output: String,
    /// 统计信息。
    pub stats: FileStats,
}

fn escape_cell(text: &str) -> String {
    text.replace('|', "\\|").replace('\n', " ")
}

/// 渲染 `report.md`。
pub fn render(entries: &[FileReport]) -> String {
    let mut out = String::new();
    out.push_str("# Injex 转译报告\n\n");
    out.push_str("| 源文件 | 输出 | 成功语句 | TODO | 放弃 |\n");
    out.push_str("| --- | --- | ---: | ---: | ---: |\n");

    let mut success = 0usize;
    let mut todos = 0usize;
    let mut abandoned = 0usize;
    for entry in entries {
        success += entry.stats.success;
        todos += entry.stats.todos;
        abandoned += entry.stats.abandoned;
        out.push_str(&format!(
            "| {} | {} | {} | {} | {} |\n",
            escape_cell(&entry.source),
            escape_cell(&entry.output),
            entry.stats.success,
            entry.stats.todos,
            entry.stats.abandoned
        ));
    }
    out.push_str(&format!(
        "| **合计** | - | **{}** | **{}** | **{}** |\n\n",
        success, todos, abandoned
    ));

    out.push_str("## TODO 明细\n\n");
    if entries.iter().all(|entry| entry.stats.todo_details.is_empty()) {
        out.push_str("无 TODO。\n");
        return out;
    }
    for entry in entries {
        if entry.stats.todo_details.is_empty() {
            continue;
        }
        out.push_str(&format!("### {}\n\n", escape_cell(&entry.source)));
        out.push_str("| 源行号 | 原代码 |\n| ---: | --- |\n");
        for detail in &entry.stats.todo_details {
            out.push_str(&format!(
                "| {} | `{}` |\n",
                detail.line,
                escape_cell(&detail.text)
            ));
        }
        out.push('\n');
    }
    out
}
