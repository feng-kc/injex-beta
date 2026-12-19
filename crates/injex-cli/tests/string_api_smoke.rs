//! 字符串内建端到端验收。
//!
//! 语义按 `docs/STRING_API_DESIGN.md` 用户拍板：纯字节、越界可 catch、
//! to_string(f64) 固定 6 位与 print 对齐。`tests/string_api.ix` 覆盖完整 14 个内建
//! （含 Vec 返回，待 wasm Vec ABI 拍板）；`tests/string_api_scalar.ix` 覆盖 15 个
//! 标量 callee，解释器 / native / wasm 三后端逐字节对拍。
//! Windows CRT 会把 native 的 `\n` 写成 `\r\n`，比较前统一归一化换行。

use std::path::PathBuf;
use std::process::{Command, Output};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("crates/injex-cli 的上一级应为仓库根")
        .to_path_buf()
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("injex-string-slot-256-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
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

fn normalize(s: &str) -> String {
    s.replace("\r\n", "\n")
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
                        caught-empty-sep\n\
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

const SCALAR_EXPECTED: &str = "5\n\
                               101\n\
                               ell\n\
                               2\n\
                               -1\n\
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
                               caught-oob\n\
                               done\n";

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

#[test]
fn string_builtins_scalar_match_across_backends() {
    let fixture = repo_root().join("tests").join("string_api_scalar.ix");
    assert!(fixture.is_file(), "缺少夹具 {}", fixture.display());
    let fixture = fixture.to_str().unwrap();

    let interp = ok(
        &run_cli(&["run", fixture]),
        "解释器 run string_api_scalar.ix",
    );
    assert_eq!(
        normalize(&interp),
        SCALAR_EXPECTED,
        "解释器标量输出错误: {}",
        interp
    );

    let dir = std::env::temp_dir().join(format!("injex-string-scalar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let pkg = dir.join("scalar.injx");
    let build_pkg = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("生成 wasm 包应成功");
    ok(&build_pkg, "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin())
            .arg(&pkg)
            .output()
            .expect("injx 包应可运行"),
        "wasm runtime",
    );

    let exe = dir.join(format!("scalar{}", std::env::consts::EXE_SUFFIX));
    let build_native = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("生成 native 产物应成功");
    ok(&build_native, "native build");
    let native = ok(
        &Command::new(&exe).output().expect("native 产物应运行"),
        "native 产物",
    );

    let interp = normalize(&interp);
    assert_eq!(normalize(&wasm), interp, "wasm 输出与解释器不一致");
    assert_eq!(normalize(&native), interp, "native 输出与解释器不一致");
}

#[test]
fn string_builtins_vec_match_across_backends() {
    let fixture = repo_root().join("tests").join("string_api.ix");
    assert!(fixture.is_file(), "缺少夹具 {}", fixture.display());
    let fixture = fixture.to_str().unwrap();

    let interp = ok(
        &run_cli(&["run", fixture]),
        "解释器 run string_api.ix（含 Vec 返回）",
    );
    assert_eq!(normalize(&interp), EXPECTED, "解释器完整夹具输出错误");

    let dir = std::env::temp_dir().join(format!("injex-string-vec-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let pkg = dir.join("full.injx");
    let build_pkg = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("生成 wasm 包应成功");
    ok(&build_pkg, "build -m pkg");
    let wasm = ok(
        &Command::new(runtime_bin())
            .arg(&pkg)
            .output()
            .expect("injx 包应可运行"),
        "wasm runtime（含 Vec 返回）",
    );

    let exe = dir.join(format!("full{}", std::env::consts::EXE_SUFFIX));
    let build_native = Command::new(env!("CARGO_BIN_EXE_injex"))
        .args(["build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap()])
        .output()
        .expect("生成 native 产物应成功");
    ok(&build_native, "native build（含 Vec 返回）");
    let native = ok(
        &Command::new(&exe).output().expect("native 产物应可运行"),
        "native（含 Vec 返回）",
    );

    let interp = normalize(&interp);
    assert_eq!(normalize(&wasm), interp, "wasm Vec 返回输出与解释器不一致");
    assert_eq!(normalize(&native), interp, "native Vec 返回输出与解释器不一致");
}

const SLOT_256_EXPECTED: &str = "at125 125\n\
                                 at250 250\n\
                                 at253 caught-limit\n\
                                 done\n";

#[test]
fn string_slot_256_bounds_three_backends() {
    let dir = temp_dir("bounds");
    let src = r#"fn main() {
    try {
        let v: Vec<u8> = [];
        let i: i32 = 0;
        while i < 125 {
            v.push(i32_to_u8(65));
            i = i + 1;
        }
        let s: string = str_from_bytes(v);
        print("at125", strlen(s));
    } catch e: InvalidArgument {
        print("at125", "caught-limit");
    }
    try {
        let v: Vec<u8> = [];
        let i: i32 = 0;
        while i < 250 {
            v.push(i32_to_u8(65));
            i = i + 1;
        }
        let s: string = str_from_bytes(v);
        print("at250", strlen(s));
    } catch e: InvalidArgument {
        print("at250", "caught-limit");
    }
    try {
        let v: Vec<u8> = [];
        let i: i32 = 0;
        while i < 253 {
            v.push(i32_to_u8(65));
            i = i + 1;
        }
        let s: string = str_from_bytes(v);
        print("at253", strlen(s));
    } catch e: InvalidArgument {
        print("at253", "caught-limit");
    }
    print("done");
}
"#;
    let fixture = dir.join("bounds.ix");
    std::fs::write(&fixture, src).unwrap();
    let fixture = fixture.to_str().unwrap();

    let interp = ok(
        &run_cli(&["run", fixture]),
        "解释器 run string slot 256 边界",
    );
    assert_eq!(normalize(&interp), SLOT_256_EXPECTED, "解释器边界输出错误");

    let pkg = dir.join("bounds.injx");
    ok(
        &run_cli(&["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()]),
        "build -m pkg（string slot 256 边界）",
    );
    let wasm = ok(
        &Command::new(runtime_bin()).arg(&pkg).output().expect("injx 包应可运行"),
        "wasm runtime（string slot 256 边界）",
    );
    assert_eq!(normalize(&wasm), normalize(&interp), "wasm 边界输出错误");

    let exe = dir.join(format!("bounds{}", std::env::consts::EXE_SUFFIX));
    ok(
        &run_cli(&["build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap()]),
        "native build（string slot 256 边界）",
    );
    let native = ok(
        &Command::new(&exe).output().expect("native 产物应运行"),
        "native（string slot 256 边界）",
    );
    assert_eq!(normalize(&native), normalize(&interp), "native 边界输出错误");
}

#[test]
fn long_literal_wasm_diff() {
    let dir = temp_dir("longlit");
    for n in [295usize, 297usize] {
        let literal = "a".repeat(n);
        let src = format!(
            "fn main() {{\n    let x: string = \"{}\";\n    print(strlen(x));\n}}\n",
            literal
        );
        let fixture = dir.join(format!("long{}.ix", n));
        std::fs::write(&fixture, &src).unwrap();
        let fixture = fixture.to_str().unwrap();

        let interp = ok(
            &run_cli(&["run", fixture]),
            &format!("解释器 run {}B 字面量", n),
        );
        assert_eq!(normalize(&interp), format!("{}\n", n), "解释器长字面量输出错误");

        let exe = dir.join(format!("long{}{}", n, std::env::consts::EXE_SUFFIX));
        ok(
            &run_cli(&["build", fixture, "-m", native_build_mode(), "-o", exe.to_str().unwrap()]),
            &format!("native build {}B 字面量", n),
        );
        let native = ok(
            &Command::new(&exe).output().expect("native 产物应运行"),
            &format!("native {}B 字面量", n),
        );
        assert_eq!(normalize(&native), format!("{}\n", n), "native 长字面量输出错误");

        let pkg = dir.join(format!("long{}.injx", n));
        ok(
            &run_cli(&["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap()]),
            &format!("build -m pkg {}B 字面量", n),
        );
        let wasm = Command::new(runtime_bin())
            .arg(&pkg)
            .output()
            .expect("injx 包应可运行");
        assert!(!wasm.status.success(), "wasm 不应接受 {}B 字面量", n);
        let stderr = String::from_utf8_lossy(&wasm.stderr);
        assert!(
            stderr.contains("InvalidArgument"),
            "wasm 长字面量应抛 InvalidArgument: {}",
            stderr
        );
    }
}
