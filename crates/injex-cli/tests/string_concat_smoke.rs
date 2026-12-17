//! 字符串拼接回归：字面量 / 变量 / 函数返回 / 链式 __fmt__ 三后端一致。
//! 混合类型拼接应在 lowering 阶段给出清晰错误，不能 panic。

use std::path::PathBuf;
use std::process::{Command, Output};

const SOURCE: &str = "struct P { name: string }\n\
impl P { fn __fmt__(self) -> string { return \"P(\" + self.name + \")\"; } }\n\
fn cat(a: string, b: string) -> string { return a + b; }\n\
fn main() {\n\
  print(\"a\" + \"b\");\n\
  let s: string = \"ab\";\n\
  print(s + \"cd\");\n\
  print(\"x\" + s);\n\
  print(cat(\"m\", \"n\"));\n\
  print(P { name: \"x\" });\n\
}\n";

const EXPECTED: &str = "ab\nabcd\nxab\nmn\nP(x)";

fn runtime_bin() -> PathBuf {
    let cli = PathBuf::from(env!("CARGO_BIN_EXE_injex"));
    cli.parent()
        .unwrap()
        .join(format!("injex-runtime{}", std::env::consts::EXE_SUFFIX))
}

fn native_build_mode() -> &'static str {
    match std::env::consts::OS {
        "windows" => "exe",
        "macos" => "macho",
        _ => "elf",
    }
}

fn ok(out: &Output, ctx: &str) -> String {
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{} 失败: stdout={}, stderr={}", ctx, stdout, stderr);
    stdout
}

fn write_source(dir: &std::path::Path, src: &str) -> PathBuf {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let file = dir.join("main.ix");
    std::fs::write(&file, src).unwrap();
    file
}

fn run_src(tag: &str, src: &str) -> Output {
    let dir = std::env::temp_dir().join(format!("injex-strcat-{}-{}", tag, std::process::id()));
    let file = write_source(&dir, src);
    Command::new(env!("CARGO_BIN_EXE_injex"))
        .arg("run")
        .arg(&file)
        .output()
        .expect("运行 injex 应成功")
}

fn assert_three_backends(tag: &str, src: &str, expected: &str) {
    let interpreted = ok(&run_src(tag, src), "解释器");
    assert_eq!(interpreted.trim(), expected, "解释器输出错误: {}", interpreted);

    let dir = std::env::temp_dir().join(format!("injex-strcat-backends-{}-{}", tag, std::process::id()));
    let file = write_source(&dir, src);

    let exe = dir.join(format!("main{}", std::env::consts::EXE_SUFFIX));
    let build_native = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args([
            "build",
            file.to_str().unwrap(),
            "-m",
            native_build_mode(),
            "-o",
            exe.to_str().unwrap(),
        ])
        .output()
        .expect("原生后端 build 应成功");
    ok(&build_native, "原生后端 build");
    let native = ok(&Command::new(&exe).output().expect("原生产物应运行"), "原生产物");

    let pkg = dir.join("main.injx");
    let build_pkg = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", file.to_str().unwrap(), "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("build -m pkg 应成功");
    ok(&build_pkg, "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应运行"),
        "injx 包",
    );

    let norm = |s: &str| s.replace("\r\n", "\n");
    assert_eq!(norm(native.trim()), expected, "原生后端输出错误: {}", native);
    assert_eq!(norm(wasm.trim()), expected, "WASM 包输出错误: {}", wasm);
}

#[test]
fn string_concat_matches_across_interp_native_and_wasm() {
    assert_three_backends("concat", SOURCE, EXPECTED);
}

#[test]
fn mixed_string_and_int_concat_is_rejected_without_panic() {
    let src = "fn main() { print(\"a\" + 1); }\n";
    let out = run_src("bad_type", src);
    assert!(!out.status.success(), "混合类型拼接应报错: {:?}", out);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let msg = format!("{}{}", stdout, stderr);
    assert!(!msg.contains("panicked"), "不应 panic: {}", msg);
    assert!(
        msg.contains("不支持") && msg.contains("string") && msg.contains("i32"),
        "错误应说明 string 与 i32 不能相加，实际: {}",
        msg
    );
}
