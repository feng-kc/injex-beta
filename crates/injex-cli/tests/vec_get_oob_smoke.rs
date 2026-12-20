//! `Vec<string>` 越界三端一致性验收。
//!
//! 拍板语义：越界抛可 catch 的 `InvalidArgument`，不静默读脏内存。
//! 本测试只断言 catch 分支与正常元素读取，不绑定异常消息文本。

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
    assert!(out.status.success(), "{}: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn runtime_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_injex"))
        .parent()
        .unwrap()
        .join(format!("injex-runtime{}", std::env::consts::EXE_SUFFIX))
}

/// 原生后端按宿主平台选择构建模式：`-m exe` 产出 MSVC COFF 对象，只能在 Windows 链接。
fn native_build_mode() -> &'static str {
    match std::env::consts::OS {
        "windows" => "exe",
        "macos" => "macho",
        _ => "elf",
    }
}

const EXPECTED: &str = "caught-vec-oob\ncaught-neg-oob\na\ndone\n";

#[test]
fn vec_get_oob_matches_across_backends() {
    let fixture = repo_root().join("tests").join("vec_get_oob.ix");
    assert!(fixture.is_file(), "缺少夹具 {}", fixture.display());
    let fixture = fixture.to_str().unwrap();

    let interp = ok(&run_cli(&["run", fixture]), "解释器 run vec_get_oob.ix");
    assert_eq!(normalize(&interp), EXPECTED, "解释器输出错误: {}", interp);

    let dir = std::env::temp_dir().join(format!("injex-vec-get-oob-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let pkg = dir.join("vec_get_oob.injx");
    let build_pkg = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("生成 wasm 包应成功");
    ok(&build_pkg, "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime",
    );

    let exe = dir.join(format!("vec_get_oob{}", std::env::consts::EXE_SUFFIX));
    let build_native = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("生成 native 产物应成功");
    ok(&build_native, "native build");
    let native = ok(
        &Command::new(&exe).output().expect("native 产物应运行"),
        "native 产物",
    );

    assert_eq!(normalize(&wasm), EXPECTED, "wasm 输出与解释器不一致");
    assert_eq!(normalize(&native), EXPECTED, "native 输出与解释器不一致");
}

#[test]
fn vec_index_must_be_i32_not_i64() {
    let dir = std::env::temp_dir().join(format!("injex-vec-index-type-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("main.ix");
    std::fs::write(
        &file,
        "fn main() {\n  let xs: Vec<i64> = [7i64];\n  let v: i64 = xs.get(0i64);\n  print(v);\n}\n",
    )
    .unwrap();
    let src = file.to_str().unwrap();

    let cases: [(&str, Vec<&str>); 3] = [
        ("run", vec!["run", src]),
        ("native build", vec!["build", src, "-m", native_build_mode(), "-o", "unused"]),
        ("wasm build", vec!["build", src, "-m", "pkg", "-o", "unused.injx"]),
    ];
    for (ctx, args) in cases {
        let out = run_cli(&args);
        assert!(!out.status.success(), "{} 应拒绝 i64 下标: {:?}", ctx, out);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Vec 下标必须是 i32，发现 i64；元素类型与下标类型无关"),
            "{} 缺少 IR 层中文诊断: {}",
            ctx,
            stderr
        );
        assert!(
            !stderr.contains("请写 0"),
            "{} 不得夹带手工修正建议: {}",
            ctx,
            stderr
        );
        assert!(
            !stderr.contains("LLVM 模块校验失败"),
            "{} 不得暴露 LLVM 校验原文: {}",
            ctx,
            stderr
        );
    }

    // u8 下标同样拒绝：避免 IR 插入解释器看不到的提升，保持三端同源。
    std::fs::write(
        &file,
        "fn main() {\n  let xs: Vec<i64> = [7i64];\n  print(xs.get(0u8));\n}\n",
    )
    .unwrap();
    let out = run_cli(&["run", src]);
    assert!(!out.status.success(), "u8 下标也应编译错: {:?}", out);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Vec 下标必须是 i32，发现 u8；元素类型与下标类型无关"),
        "u8 下标诊断: {}",
        stderr
    );
    assert!(!stderr.contains("请写 0"), "u8 不得夹带手工修正建议: {}", stderr);
    assert!(!stderr.contains("LLVM 模块校验失败"), "不得暴露 LLVM 校验原文: {}", stderr);
}

/// ISSUE-25 原案闭环：playground 默认求和程序统一使用 i32（裸字面量默认 i32、
/// len() 返回 i32、Vec 下标必须 i32），三后端都输出 10。
#[test]
fn corrected_sum_program_outputs_ten_across_backends() {
    const SUM_SOURCE: &str = "fn main() {\n\
  let xs: Vec<i32> = [1, 2, 3];\n\
  xs.push(4);\n\
  let sum: i32 = 0;\n\
  let i: i32 = 0;\n\
  while i < xs.len() {\n\
    let v: i32 = xs.get(i);\n\
    sum = sum + v;\n\
    i = i + 1;\n\
  }\n\
  print(sum);\n\
}\n";
    const SUM_EXPECTED: &str = "10\n";

    let dir = std::env::temp_dir().join(format!("injex-sum-i32-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("sum.ix");
    std::fs::write(&file, SUM_SOURCE).unwrap();
    let src = file.to_str().unwrap();

    let interp = ok(&run_cli(&["run", src]), "解释器 run");
    assert_eq!(normalize(&interp), SUM_EXPECTED, "解释器求和错误: {}", interp);

    let exe = dir.join(format!("sum{}", std::env::consts::EXE_SUFFIX));
    let build_native = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", src, "-m", native_build_mode(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("native build 应成功");
    ok(&build_native, "native build");
    let native = ok(&Command::new(&exe).output().expect("native 产物应运行"), "native 产物");
    assert_eq!(normalize(&native), SUM_EXPECTED, "原生求和错误: {}", native);

    let pkg = dir.join("sum.injx");
    let build_pkg = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", src, "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("pkg build 应成功");
    ok(&build_pkg, "pkg build");
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "wasm runtime",
    );
    assert_eq!(normalize(&wasm), SUM_EXPECTED, "WASM 求和错误: {}", wasm);
}
