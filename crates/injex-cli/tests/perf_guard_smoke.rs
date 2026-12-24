//! 性能护城河（轻量）：代表性编译负载总耗时上界断言，防回归式劣化。
//! 基线（本机 3 次中位）：check 01~07 共 ~500ms；上界取 2000ms（宽松，抗 CI 抖动）。

use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

/// 宽松上界（毫秒）：基线约 500ms，留足硬件/调度余量，只拦数量级劣化。
const MAX_CHECK_BATCH_MS: u128 = 2000;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

#[test]
fn compiler_batch_within_budget() {
    let home = std::env::temp_dir().join(format!("injex-perf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let examples = repo_root().join("examples");
    let start = Instant::now();
    for n in ["01", "02", "03", "04", "05", "06", "07"] {
        let file = std::fs::read_dir(&examples).unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.file_name().and_then(|s| s.to_str()).map(|s| s.starts_with(n)).unwrap_or(false))
            .expect("示例文件应存在");
        let out = Command::new(env!("CARGO_BIN_EXE_injex"))
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .args(["check", file.to_str().unwrap()])
            .output()
            .expect("check 应完成");
        assert!(out.status.success(), "示例 {} check 失败", n);
    }
    let elapsed = start.elapsed().as_millis();
    assert!(
        elapsed <= MAX_CHECK_BATCH_MS,
        "编译负载耗时 {}ms 超过护城河上界 {}ms（基线约 500ms）",
        elapsed,
        MAX_CHECK_BATCH_MS
    );
}
