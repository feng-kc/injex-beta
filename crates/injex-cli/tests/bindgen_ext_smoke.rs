//! bindgen 扩展验收（ISSUE-37）：新构造支持、位域诊断、四套老产物幂等、31 号 demo 实跑。
//! bindgen 与类型别名是编译期能力，无三端问题；31 号解释/WASM 锁既有 extern fn 诊断。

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
    let p = std::env::temp_dir().join(format!("injex-bext-{}-{}", tag, std::process::id()));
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
    String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n")
}

fn desktop_available() -> bool {
    if !cfg!(target_os = "windows") || std::env::var_os("CI").is_some() {
        return false;
    }
    std::env::var("SESSIONNAME")
        .map(|s| s.contains("Console"))
        .unwrap_or(false)
}

fn find_clang() -> Option<PathBuf> {
    let p = PathBuf::from(r"C:\Program Files\LLVM\bin\clang.exe");
    if p.is_file() { Some(p) } else { None }
}

fn strip_header(s: &str) -> Vec<String> {
    s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("//")).map(str::to_owned).collect()
}

#[test]
fn extension_constructs_and_diagnostics() {
    let work = temp_dir("ext");
    let header = work.join("new.h");
    std::fs::write(&header, r#"
        typedef unsigned int u32;
        typedef u32 DWORD;
        enum E { A = 1, B, C = 0x10 };
        typedef int (*Cmp)(int a, int b);
        int apply(DWORD n, Cmp cmp);
    "#).unwrap();
    let out = work.join("new.ix");
    let gen = cli().args(["bindgen", header.to_str().unwrap(), "-o", out.to_str().unwrap()])
        .output().expect("bindgen 应完成");
    assert!(gen.status.success(), "bindgen 失败: {}", stderr(&gen));
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.contains("const A: i32 = 1;"), "{}", text);
    assert!(text.contains("const B: i32 = 2;"), "{}", text);
    assert!(text.contains("const C: i32 = 16;"), "{}", text);
    assert!(text.contains("type Cmp = fn(i32, i32) -> i32;"), "{}", text);
    assert!(text.contains("extern fn apply(n: u32, cmp: fn(i32, i32) -> i32) -> i32;"), "{}", text);
    assert!(!text.contains("typedef"), "{}", text);

    // 位域诊断点名「位域请手写声明」且带行号
    let bf = work.join("bf.h");
    std::fs::write(&bf, "\nstruct F { int a : 3; };\n").unwrap();
    let bad = cli().args(["bindgen", bf.to_str().unwrap(), "-o", work.join("bf.ix").to_str().unwrap()])
        .output().expect("bindgen 应完成");
    assert!(!bad.status.success());
    let err = stderr(&bad);
    assert!(err.contains("位域请手写声明"), "{}", err);
    assert!(err.contains("bf.h:2:1"), "{}", err);

    // 失败路径回归：条件编译 / 函数式宏 / C++ / 未知类型
    for (content, marker) in [
        ("#ifdef X\nint f(void);\n#endif\n", "不支持条件编译"),
        ("#define F(a) a\n", "不支持函数式宏"),
        ("class C {};\n", "不支持的 C++ 构造"),
        ("int f(void);\nMyType g(int x);\n", "未映射的 C 类型 'MyType'"),
    ] {
        let h = work.join("bad.h");
        std::fs::write(&h, content).unwrap();
        let o = cli().args(["bindgen", h.to_str().unwrap(), "-o", work.join("bad.ix").to_str().unwrap()])
            .output().expect("bindgen 应完成");
        assert!(!o.status.success(), "应失败: {}", content);
        assert!(stderr(&o).contains(marker), "{}: {}", marker, stderr(&o));
    }
}

#[test]
fn existing_artifacts_are_idempotent() {
    let repo = repo_root();
    let work = temp_dir("idem");
    let cases = [
        (repo.join("examples/fastexample.h"), repo.join("examples/fastexample.ix")),
        (repo.join("libs/ext/fastshell32.h"), repo.join("libs/ext/fastshell32.ix")),
        (repo.join("libs/ext/fastgdi.h"), repo.join("libs/ext/fastgdi.ix")),
    ];
    for (idx, (header, committed)) in cases.iter().enumerate() {
        let out = work.join(format!("gen_{}.ix", idx));
        let gen = cli().args(["bindgen", header.to_str().unwrap(), "-o", out.to_str().unwrap()])
            .output().expect("bindgen 应完成");
        assert!(gen.status.success(), "bindgen {} 失败: {}", header.display(), stderr(&gen));
        assert_eq!(
            strip_header(&std::fs::read_to_string(&out).unwrap()),
            strip_header(&std::fs::read_to_string(committed).unwrap()),
            "{} 生成物与提交版不等价",
            header.display()
        );
    }
    // fastwinapi 子集：生成物每条 struct/extern fn 声明在手写 fastwinapi.ix 中语义等价
    let sub = work.join("subset.ix");
    let gen = cli().args(["bindgen", repo.join("examples/fastwinapi_subset.h").to_str().unwrap(),
        "-o", sub.to_str().unwrap()]).output().expect("bindgen 应完成");
    assert!(gen.status.success(), "fastwinapi 子集生成失败: {}", stderr(&gen));
    let hand = norm_decls(&std::fs::read_to_string(repo.join("libs/ext/windows/fastwinapi.ix")).unwrap());
    for decl in norm_decls(&std::fs::read_to_string(&sub).unwrap()) {
        if decl.contains("struct") || decl.contains("externfn") {
            assert!(hand.contains(&decl), "手写版缺少等价声明: {}", decl);
        }
    }
}

/// 去注释/空白/尾逗号，按 `;` 或 `}` 切分逻辑声明，使单行与多行 struct 可比。
fn norm_decls(text: &str) -> Vec<String> {
    let no_comments: String = text.lines()
        .filter(|l| !l.trim().starts_with("//"))
        .collect::<Vec<_>>().join("");
    let compact = no_comments.chars().filter(|c| !c.is_whitespace()).collect::<String>().replace(",}", "}");
    let mut out = Vec::new();
    let mut buf = String::new();
    for ch in compact.chars() {
        if ch == ';' || ch == '}' {
            buf.push(ch);
            out.push(buf.clone());
            buf.clear();
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() { out.push(buf); }
    out
}

#[test]
fn demo_31_behavior_table() {
    let work = temp_dir("demo");
    let repo = repo_root();
    let fixture = repo.join("examples/31_bindgen_ext.ix");
    let fixture = fixture.to_str().unwrap();
    let lib_arg = repo.join("examples").to_str().unwrap().to_owned();

    let ran = cli().args(["run", fixture, "--lib-path", &lib_arg]).output().expect("run 应完成");
    assert!(!ran.status.success(), "解释器应拒绝 extern fn");
    assert!(stderr(&ran).contains("extern fn 仅 native 后端支持"), "{}", stderr(&ran));
    let pkg = work.join("31.injx");
    let built_pkg = cli().args(["build", fixture, "-m", "pkg", "-o", pkg.to_str().unwrap(), "--lib-path", &lib_arg])
        .output().expect("pkg 应完成");
    assert!(!built_pkg.status.success(), "WASM 应拒绝 extern fn");
    assert!(stderr(&built_pkg).contains("extern fn 仅 native 后端支持"), "{}", stderr(&built_pkg));

    if !desktop_available() {
        println!("跳过 native 实跑：当前环境无桌面会话。");
        return;
    }
    let clang = match find_clang() {
        Some(c) => c,
        None => { println!("跳过 native 实跑：未找到 clang。"); return; }
    };
    let built_c = Command::new(clang)
        .args(["-shared", "-Wl,/EXPORT:sort_two", "-o", work.join("fastsort.dll").to_str().unwrap(),
            repo.join("examples/fastsort.c").to_str().unwrap()])
        .output().expect("clang 应运行");
    assert!(built_c.status.success(), "C DLL 编译失败: {}", String::from_utf8_lossy(&built_c.stderr));

    let exe = work.join("bindgen_ext.exe");
    let built = cli().args(["build", fixture, "-m", "exe", "-o", exe.to_str().unwrap(), "--lib-path", &lib_arg])
        .output().expect("exe 应完成");
    assert!(built.status.success(), "native build 失败: {}", stderr(&built));
    let out = Command::new(&exe).current_dir(&work).output().expect("demo 应运行");
    assert!(out.status.success(), "demo 运行失败: {:?}", out);
    let stdout = String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n");
    assert_eq!(stdout.trim_end_matches('\n'), "3\n9", "enum + 函数指针回调结果不一致: {}", stdout);
}
