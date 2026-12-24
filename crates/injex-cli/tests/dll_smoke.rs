//! DLL 后端双向 smoke：出 DLL（导出表只含 #[export] pub fn）+ 进 DLL（LoadLibrary/GetProcAddress）。
//! 解释器 / WASM 断言 --dll 诊断文本；导出表符号用 dumpbin 校验。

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
    let p = std::env::temp_dir().join(format!("injex-dll-{}-{}", tag, std::process::id()));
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

fn assert_dll_rejected(out: &Output, backend: &str) {
    assert!(!out.status.success(), "{} 应拒绝 --dll", backend);
    let text = stderr(out);
    assert!(text.contains("--dll 仅 native 后端支持"), "{}: {}", backend, text);
    assert!(text.contains(backend), "{}: {}", backend, text);
    assert!(!text.contains("LLVM ERROR"), "{}: {}", backend, text);
}

fn find_dumpbin() -> Option<PathBuf> {
    use std::path::Path;
    let base = Path::new(r"D:\VSBuildTools\VC\Tools\MSVC");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(base)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    versions.sort();
    for ver in versions.iter().rev() {
        let candidate = ver.join("bin").join("Hostx64").join("x64").join("dumpbin.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[test]
fn dll_backend_roundtrip() {
    let work = temp_dir("e2e");
    let dll_src = repo_root().join("examples").join("24_dll.ix");
    let host_src = repo_root().join("examples").join("24_dll_host.ix");
    let dll = work.join("add.dll");

    let ran = cli().args(["run", dll_src.to_str().unwrap(), "--dll"]).output().expect("run 应完成");
    assert_dll_rejected(&ran, "解释器");

    let checked = cli().args(["check", dll_src.to_str().unwrap(), "--dll"]).output().expect("check 应完成");
    assert_dll_rejected(&checked, "解释器");

    let pkg = work.join("add.injx");
    let pkg_build = cli()
        .args(["build", dll_src.to_str().unwrap(), "-m", "pkg", "--dll", "-o", pkg.to_str().unwrap()])
        .output()
        .expect("pkg build 应完成");
    assert_dll_rejected(&pkg_build, "WASM");

    if !cfg!(target_os = "windows") {
        println!("跳过 native DLL 实跑：仅 Windows native 支持。");
        return;
    }

    let built_dll = cli()
        .args(["build", dll_src.to_str().unwrap(), "--dll", "-o", dll.to_str().unwrap()])
        .output()
        .expect("dll build 应完成");
    assert!(built_dll.status.success(), "dll build 失败: {}", stderr(&built_dll));
    assert!(dll.is_file(), "未生成 {}", dll.display());

    if let Some(dumpbin) = find_dumpbin() {
        let out = Command::new(dumpbin)
            .arg("/EXPORTS")
            .arg(&dll)
            .output()
            .expect("dumpbin 应运行");
        let text = String::from_utf8_lossy(&out.stdout);
        // ISSUE-36 拆半后默认入口 DllMain 也进入导出表：仅 DllMain + 用户 #[export] 函数。
        assert!(text.contains("2 number of functions"), "导出表应只含 DllMain + add: {}", text);
        assert!(text.lines().any(|l| l.trim_end().ends_with(" DllMain")), "导出表缺少 DllMain: {}", text);
        assert!(text.lines().any(|l| l.trim_end().ends_with(" add")), "导出表缺少 add: {}", text);
        assert!(!text.contains("helper"), "私有 helper 不应出现在导出表: {}", text);
    }

    let host = work.join(format!("dll_host{}", std::env::consts::EXE_SUFFIX));
    let built_host = cli()
        .args(["build", host_src.to_str().unwrap(), "-m", "exe", "-o", host.to_str().unwrap()])
        .output()
        .expect("host build 应完成");
    assert!(built_host.status.success(), "host build 失败: {}", stderr(&built_host));
    let out = Command::new(&host).current_dir(&work).output().expect("host 应运行");
    assert!(out.status.success(), "host 运行失败: {:?}", out);
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42", "DLL 调用返回值不一致");
}
