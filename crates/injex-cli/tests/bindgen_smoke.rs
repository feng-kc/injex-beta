//! 绑定生成器 smoke：生成物编译、demo 实跑、非法输入诊断、fastwinapi 子集语义等价对拍。
//! bindgen 是编译期工具，与运行时后端无关；22/24/25/26 号回归由各自 smoke 覆盖。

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
    let p = std::env::temp_dir().join(format!("injex-bindgen-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn cli() -> Command {
    let home = temp_dir("home");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_injex"));
    cmd.env("HOME", &home).env("USERPROFILE", &home);
    cmd
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn find_clang() -> Option<PathBuf> {
    let p = PathBuf::from(r"C:\Program Files\LLVM\bin\clang.exe");
    if p.is_file() { Some(p) } else { None }
}

/// 归一化声明集合：去注释/空白/尾逗号，按 `;` 或 `}` 切分逻辑声明，
/// 使单行与多行 struct 写法可比。
fn norm_decls(text: &str) -> Vec<String> {
    let no_comments: String = text
        .lines()
        .filter(|l| !l.trim().starts_with("//"))
        .collect::<Vec<_>>()
        .join("");
    let compact = no_comments
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .replace(",}", "}");
    let mut out = Vec::new();
    let mut buf = String::new();
    for ch in compact.chars() {
        if ch == ';' || ch == '}' {
            buf.push(ch);
            if !buf.is_empty() {
                out.push(buf.clone());
            }
            buf.clear();
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        out.push(buf);
    }
    out
}

#[test]
fn bindgen_generation_and_demo() {
    let work = temp_dir("e2e");
    let examples = repo_root().join("examples");
    let header = examples.join("fastexample.h");
    let generated = work.join("fastexample.ix");

    let gen = cli()
        .args(["bindgen", header.to_str().unwrap(), "-o", generated.to_str().unwrap()])
        .output()
        .expect("bindgen 应完成");
    assert!(gen.status.success(), "bindgen 失败: {}", stderr(&gen));
    let gen_text = std::fs::read_to_string(&generated).unwrap();
    // 与手写等价参考声明逐条语义等价（忽略空白与生成头注释）
    let hand = std::fs::read_to_string(examples.join("fastexample_hand.ix")).unwrap();
    assert_eq!(norm_decls(&gen_text), norm_decls(&hand), "生成物与手写声明不等价");

    // 生成物可作为源码库编译通过
    let consumer = work.join("consumer.ix");
    std::fs::write(&consumer, "import \"fastexample\";\nfn main() { let s: i32 = fastexample::SCALE; print(s); }\n").unwrap();
    let checked = cli()
        .args(["check", consumer.to_str().unwrap(), "--lib-path", work.to_str().unwrap()])
        .output()
        .expect("check 应完成");
    assert!(checked.status.success(), "生成物编译失败: {}", stderr(&checked));

    // 非法输入中文诊断
    for (content, marker) in [
        ("#ifdef WIN32\nint f(void);\n#endif\n", "不支持条件编译"),
        ("#define MAX(a, b) ((a)>(b)?(a):(b))\n", "不支持函数式宏"),
        ("class Foo { int x; };\n", "不支持的 C++ 构造"),
        ("int f(void);\nMyType g(int x);\n", "未映射的 C 类型 'MyType'"),
    ] {
        let bad = work.join("bad.h");
        std::fs::write(&bad, content).unwrap();
        let out = cli().args(["bindgen", bad.to_str().unwrap(), "-o", work.join("bad.ix").to_str().unwrap()])
            .output().expect("bindgen 应完成");
        assert!(!out.status.success(), "非法输入应失败: {}", content);
        let err = stderr(&out);
        assert!(err.contains(marker), "缺少诊断 '{}': {}", marker, err);
        assert!(err.contains("bad.h:1:1") || err.contains("bad.h:2:1"), "诊断应带行号: {}", err);
    }

    if !cfg!(target_os = "windows") {
        println!("跳过 native 实跑：仅 Windows native 支持。");
        return;
    }
    let clang = match find_clang() {
        Some(c) => c,
        None => { println!("跳过 native 实跑：未找到 clang。"); return; }
    };
    let c_src = examples.join("fastexample.c");
    let c_dll = work.join("fastexample.dll");
    let built_c = Command::new(clang)
        .args(["-shared", "-Wl,/EXPORT:add_pair", "-Wl,/EXPORT:sub_pair", "-o", c_dll.to_str().unwrap(), c_src.to_str().unwrap()])
        .output()
        .expect("clang 应运行");
    assert!(built_c.status.success(), "C DLL 编译失败: {}", String::from_utf8_lossy(&built_c.stderr));

    let demo = examples.join("27_bindgen.ix");
    let exe = work.join("bindgen_demo.exe");
    let built = cli()
        .args(["build", demo.to_str().unwrap(), "-m", "exe", "-o", exe.to_str().unwrap(), "--lib-path", examples.to_str().unwrap()])
        .output()
        .expect("demo build 应完成");
    assert!(built.status.success(), "demo build 失败: {}", stderr(&built));
    let out = Command::new(&exe).current_dir(&work).output().expect("demo 应运行");
    assert!(out.status.success(), "demo 运行失败: {:?}", out);
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert_eq!(stdout.trim_end_matches('\n'), "3\n15\n18\n42\n-8", "生成声明调用结果不一致");
}

#[test]
fn fastwinapi_subset_semantic_equivalence() {
    let work = temp_dir("subset");
    let examples = repo_root().join("examples");
    let header = examples.join("fastwinapi_subset.h");
    let generated = work.join("subset.ix");

    let gen = cli()
        .args(["bindgen", header.to_str().unwrap(), "-o", generated.to_str().unwrap()])
        .output()
        .expect("bindgen 应完成");
    assert!(gen.status.success(), "bindgen 失败: {}", stderr(&gen));
    let gen_text = std::fs::read_to_string(&generated).unwrap();
    let hand = std::fs::read_to_string(repo_root().join("libs/ext/windows/fastwinapi.ix")).unwrap();

    // 生成物的 struct 与 extern fn 声明都在手写 fastwinapi.ix 中语义等价出现
    // （#define 常量 WM_CLOSE/WM_USER 在手写版以魔数内联，不参与此对拍）
    let hand_norm = norm_decls(&hand);
    let decls: Vec<_> = norm_decls(&gen_text)
        .into_iter()
        .filter(|d| d.contains("struct") || d.contains("externfn"))
        .collect();
    assert!(decls.len() >= 6, "子集声明过少: {:?}", decls);
    for decl in decls {
        assert!(hand_norm.contains(&decl), "fastwinapi 手写版缺少等价声明: {}", decl);
    }
}
