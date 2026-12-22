//! 库系统节 5 端到端：全局缓存写入与失效。
//!
//! 用真实 CLI 验证四类必需行为：
//!   1. `build --lib` 自动写入 `~/.injex/cache/<name>-<version>/`，`use` 复用且免重建；
//!   2. 源码摘要变化 → 失效并从记录中的源路径重建覆盖；
//!   3. `.ixlib` 损坏 → 静默跳过并自愈重建；
//!   4. `--lib-path` 显式路径压过全局缓存。
//!
//! HOME / USERPROFILE 被重定向到临时目录，测试不污染真实用户缓存。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!(
        "injex-s5-e2e-{}-{}-{}",
        tag,
        std::process::id(),
        n
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

struct Fixture {
    base: PathBuf,
    home: PathBuf,
    work: PathBuf,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let base = temp_dir(tag);
        let home = base.join("home");
        let work = base.join("work");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&work).unwrap();
        Self { base, home, work }
    }

    fn cli(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_injex"))
            .args(args)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .output()
            .expect("运行 injex 二进制应成功")
    }

    fn cache_dir(&self) -> PathBuf {
        self.home.join(".injex").join("cache").join("mylib-0.1")
    }

    fn record(&self) -> PathBuf {
        self.cache_dir().join("record.toml")
    }

    fn cached_lib(&self) -> PathBuf {
        self.cache_dir().join("mylib.ixlib")
    }

    /// 写一份名为 `mylib.ix` 的库源（文件名即库名）；`dir` 决定它属于哪个测试角色。
    fn write_source(&self, dir: &Path, value: i32) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let src = dir.join("mylib.ix");
        fs::write(
            &src,
            format!("macro_rules! pick {{ () => {{ {} }} }}\n", value),
        )
        .unwrap();
        src
    }

    fn consumer(&self) -> PathBuf {
        let file = self.work.join("consumer.ix");
        fs::write(
            &file,
            "import \"mylib\";\nfn main() { print(mylib::pick!()); }\n",
        )
        .unwrap();
        file
    }

    fn build(&self, src: &Path, out: &Path) {
        fs::create_dir_all(out.parent().unwrap()).unwrap();
        let result = self.cli(&[
            "build",
            "--lib",
            src.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
        ]);
        assert_ok(&result, "build --lib");
        assert!(out.is_file(), "未生成 {}", out.display());
    }

    fn run(&self, consumer: &Path, extra: &[&str]) -> Output {
        let mut args = vec!["run", consumer.to_str().unwrap()];
        args.extend_from_slice(extra);
        self.cli(&args)
    }
}

fn assert_ok(output: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "{} 失败: stdout={}, stderr={}",
        ctx,
        stdout,
        stderr
    );
    stdout
}

#[test]
fn cache_write_then_reuse_without_rebuild() {
    let f = Fixture::new("reuse");
    let src = f.write_source(&f.base.join("src"), 1);
    let consumer = f.consumer();
    f.build(&src, &f.base.join("out").join("mylib.ixlib"));

    assert!(f.cached_lib().is_file(), "build --lib 未写缓存 .ixlib");
    assert!(f.record().is_file(), "build --lib 未写缓存记录");
    let before = fs::metadata(f.record()).unwrap().modified().unwrap();

    let run = f.run(&consumer, &["--verbose"]);
    let stdout = assert_ok(&run, "injex run（缓存复用）");
    assert_eq!(stdout.trim(), "1", "缓存内容错误: {}", stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("已装载库 'mylib'") && stderr.contains(".injex"),
        "未从全局缓存装载: stderr={}",
        stderr
    );
    assert!(
        !stderr.contains("已失效，正在从"),
        "源码未变却触发了重建: stderr={}",
        stderr
    );
    let after = fs::metadata(f.record()).unwrap().modified().unwrap();
    assert_eq!(before, after, "复用缓存却重写了 record.toml");
}

#[test]
fn source_hash_change_invalidates_and_rebuilds() {
    let f = Fixture::new("changed");
    let src = f.write_source(&f.base.join("src"), 1);
    let consumer = f.consumer();
    f.build(&src, &f.base.join("out").join("mylib.ixlib"));
    let first = assert_ok(&f.run(&consumer, &[]), "首次 run");
    assert_eq!(first.trim(), "1");

    // 仅改源码内容，路径不变；摘要变化须触发失效重建并覆盖缓存。
    f.write_source(&f.base.join("src"), 2);
    let run = f.run(&consumer, &["--verbose"]);
    let stdout = assert_ok(&run, "源码变更后 run");
    assert_eq!(stdout.trim(), "2", "仍在使用旧缓存: {}", stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("已失效，正在从"),
        "源码变更未触发重建: stderr={}",
        stderr
    );

    // 重建后再次运行应稳定命中新缓存，不再重复重建。
    let again = f.run(&consumer, &["--verbose"]);
    let stdout2 = assert_ok(&again, "重建后再次 run");
    assert_eq!(stdout2.trim(), "2");
    assert!(!String::from_utf8_lossy(&again.stderr).contains("已失效，正在从"));
}

#[test]
fn corrupted_cache_self_heals_without_failing() {
    let f = Fixture::new("corrupt");
    let src = f.write_source(&f.base.join("src"), 1);
    let consumer = f.consumer();
    f.build(&src, &f.base.join("out").join("mylib.ixlib"));
    assert_ok(&f.run(&consumer, &[]), "损坏前 run");

    fs::write(f.cached_lib(), b"not a zip").unwrap();
    let run = f.run(&consumer, &["--verbose"]);
    let stdout = assert_ok(&run, "缓存损坏后 run");
    assert_eq!(stdout.trim(), "1", "损坏缓存未被自愈: {}", stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("已失效，正在从"),
        "损坏缓存未触发自愈重建: stderr={}",
        stderr
    );
    assert_ne!(
        fs::read(f.cached_lib()).unwrap(),
        b"not a zip",
        "缓存未被覆盖"
    );
}

#[test]
fn explicit_lib_path_beats_global_cache() {
    let f = Fixture::new("priority");
    // 先用显式目录的 v2 构建（缓存此时为 v2）。
    let explicit_src = f.write_source(&f.base.join("explicit-src"), 2);
    let explicit_dir = f.base.join("explicit");
    f.build(&explicit_src, &explicit_dir.join("mylib.ixlib"));

    // 再用工作目录的 v1 构建，使缓存变为 v1；显式目录仍保留 v2。
    let work_src = f.write_source(&f.base.join("work-src"), 1);
    f.build(&work_src, &f.base.join("out").join("mylib.ixlib"));
    let consumer = f.consumer();

    let run = f.run(
        &consumer,
        &["--lib-path", explicit_dir.to_str().unwrap(), "--verbose"],
    );
    let stdout = assert_ok(&run, "带 --lib-path 的 run");
    assert_eq!(stdout.trim(), "2", "--lib-path 未压过缓存: {}", stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("explicit"),
        "verbose 未显示显式路径来源: stderr={}",
        stderr
    );
    assert!(
        !stderr.contains("已失效，正在从"),
        "存在更高优先级候选时不应重建缓存: stderr={}",
        stderr
    );
}
