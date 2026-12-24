//! DllMain 注入实战 smoke（ISSUE-36 拆半）：导出表含 DllMain、默认入口回归、
//! 依赖面仅 KERNEL32.dll、签名诊断、--dll 三端诊断锁定。
//! 本机注入实测（CreateProcess + 远程线程）不进 CI，手测记录见 docs/BACKEND.md。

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
    let p = std::env::temp_dir().join(format!("injex-dllmain-{}-{}", tag, std::process::id()));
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

fn find_dumpbin() -> Option<PathBuf> {
    let root = PathBuf::from(r"D:\VSBuildTools\VC\Tools\MSVC");
    let mut versions: Vec<_> = std::fs::read_dir(&root).ok()?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    versions.sort();
    versions.pop().map(|v| v.join("bin/Hostx64/x64/dumpbin.exe")).filter(|p| p.is_file())
}

fn dumpbin(exe: &PathBuf, flag: &str, dll: &PathBuf) -> String {
    let out = Command::new(exe).arg(flag).arg(dll).output().expect("dumpbin 应运行");
    let text = String::from_utf8_lossy(&out.stdout);
    // dumpbin 输出可能含非 UTF-8 字节，转成可见 ASCII 行
    text.lines().map(|l| l.replace('\0', "")).collect::<Vec<_>>().join("\n")
}

#[test]
fn dllmain_export_default_and_deps() {
    let work = temp_dir("dll");
    let repo = repo_root();
    let dumpbin_exe = match find_dumpbin() {
        Some(d) => d,
        None => { println!("跳过导出表/依赖面断言：未找到 dumpbin。"); return; }
    };

    // 1) 用户自定义 DllMain 替换默认入口
    let user = repo.join("examples/32_inject.ix");
    let dll = work.join("inject32.dll");
    let built = cli().args(["build", user.to_str().unwrap(), "--dll", "-o", dll.to_str().unwrap()])
        .output().expect("build 应完成");
    assert!(built.status.success(), "32 号 DLL 构建失败: {}", stderr(&built));
    let exports = dumpbin(&dumpbin_exe, "/EXPORTS", &dll);
    assert!(exports.contains("DllMain"), "导出表应含 DllMain: {}", exports);
    assert!(exports.contains("injected_ping"), "导出表应含 injected_ping: {}", exports);
    let deps = dumpbin(&dumpbin_exe, "/DEPENDENTS", &dll);
    assert!(deps.contains("KERNEL32.dll"), "应依赖 KERNEL32.dll: {}", deps);
    assert!(!deps.contains("USER32.dll") && !deps.contains("GDI32.dll") && !deps.contains("SHELL32.dll"),
        "依赖面超预期: {}", deps);

    // 2) 无用户 DllMain 的默认入口回归
    let default_src = repo.join("examples/24_dll.ix");
    let default_dll = work.join("default.dll");
    let built = cli().args(["build", default_src.to_str().unwrap(), "--dll", "-o", default_dll.to_str().unwrap()])
        .output().expect("build 应完成");
    assert!(built.status.success(), "默认 DLL 构建失败: {}", stderr(&built));
    let exports = dumpbin(&dumpbin_exe, "/EXPORTS", &default_dll);
    assert!(exports.contains("DllMain"), "默认入口 DLL 导出表也应含 DllMain: {}", exports);
    assert!(exports.contains("add"), "默认 DLL 应导出 add: {}", exports);
    let deps = dumpbin(&dumpbin_exe, "/DEPENDENTS", &default_dll);
    assert!(deps.contains("KERNEL32.dll"), "默认 DLL 应依赖 KERNEL32.dll: {}", deps);
    assert!(!deps.contains("USER32.dll") && !deps.contains("GDI32.dll"), "依赖面超预期: {}", deps);
}

#[test]
fn dllmain_signature_diagnostic() {
    let work = temp_dir("sig");
    let bad = work.join("bad.ix");
    std::fs::write(&bad, "#[export]\npub fn DllMain(a: i32) -> i32 { return 1; }\n").unwrap();
    let out = cli().args(["build", bad.to_str().unwrap(), "--dll", "-o", work.join("bad.dll").to_str().unwrap()])
        .output().expect("build 应完成");
    assert!(!out.status.success(), "签名不符应失败");
    assert!(stderr(&out).contains("DllMain 签名须为 fn(i64, u32, i64) -> i32"), "{}", stderr(&out));
}

#[test]
fn dll_flag_diagnostic_locked() {
    let repo = repo_root();
    let fixture = repo.join("examples/32_inject.ix");
    for backend in ["解释器", "WASM"] {
        let mut c = cli();
        if backend == "解释器" {
            c.args(["run", fixture.to_str().unwrap(), "--dll"]);
        } else {
            c.args(["build", fixture.to_str().unwrap(), "-m", "pkg", "--dll", "-o",
                temp_dir("pkg").join("x.injx").to_str().unwrap()]);
        }
        let out = c.output().expect("应完成");
        assert!(!out.status.success(), "--dll {} 应拒绝", backend);
        assert!(stderr(&out).contains(&format!("--dll 仅 native 后端支持；当前后端：{}", backend)),
            "{}: {}", backend, stderr(&out));
    }
}
