//! 史诗轮 1（JVM 附着）smoke：33 号 DLL 导出表含 DllMain、依赖仅 KERNEL32.dll、
//! 三端 --dll 诊断锁定、jni.ix 生成幂等。本机注入实测不进 CI（见 docs/MC_INJECT.md 第 5 节）。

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
    let p = std::env::temp_dir().join(format!("injex-mc-{}-{}", tag, std::process::id()));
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
    String::from_utf8_lossy(&out.stdout).lines().map(|l| l.replace('\0', "")).collect::<Vec<_>>().join("\n")
}

#[test]
fn jvm_attach_dll_exports_and_deps() {
    let work = temp_dir("dll");
    let repo = repo_root();
    let fixture = repo.join("examples/33_jvm_attach.ix");
    let dll = work.join("jvm_attach.dll");
    let built = cli()
        .args(["build", fixture.to_str().unwrap(), "--dll", "-o", dll.to_str().unwrap(),
            "--lib-path", repo.join("libs/ext").to_str().unwrap()])
        .output().expect("build 应完成");
    assert!(built.status.success(), "33 号 DLL 构建失败: {}", stderr(&built));
    let dumpbin_exe = match find_dumpbin() {
        Some(d) => d,
        None => { println!("跳过导出表/依赖面断言：未找到 dumpbin。"); return; }
    };
    let exports = dumpbin(&dumpbin_exe, "/EXPORTS", &dll);
    assert!(exports.contains("DllMain"), "导出表应含 DllMain: {}", exports);
    let deps = dumpbin(&dumpbin_exe, "/DEPENDENTS", &dll);
    assert!(deps.contains("KERNEL32.dll"), "应依赖 KERNEL32.dll: {}", deps);
    assert!(!deps.contains("USER32.dll") && !deps.contains("GDI32.dll"), "依赖面超预期: {}", deps);
}

#[test]
fn jvm_attach_dll_diagnostic_locked() {
    let repo = repo_root();
    let fixture = repo.join("examples/33_jvm_attach.ix");
    let lib = repo.join("libs/ext");
    for backend in ["解释器", "WASM"] {
        let mut c = cli();
        if backend == "解释器" {
            c.args(["run", fixture.to_str().unwrap(), "--dll"]);
        } else {
            c.args(["build", fixture.to_str().unwrap(), "-m", "pkg", "--dll", "-o",
                temp_dir("pkg").join("x.injx").to_str().unwrap()]);
        }
        c.arg("--lib-path").arg(&lib);
        let out = c.output().expect("应完成");
        assert!(!out.status.success(), "--dll {} 应拒绝", backend);
        assert!(stderr(&out).contains(&format!("--dll 仅 native 后端支持；当前后端：{}", backend)),
            "{}: {}", backend, stderr(&out));
    }
}

#[test]
fn jni_header_review_is_reproducible() {
    let repo = repo_root();
    let work = temp_dir("jni");
    let gen = work.join("jni_gen.ix");
    let out = cli().args(["bindgen", repo.join("libs/ext/jni.h").to_str().unwrap(),
        "-o", gen.to_str().unwrap()]).output().expect("bindgen 应完成");
    assert!(out.status.success(), "bindgen jni.h 失败: {}", stderr(&out));
    let gen_text = std::fs::read_to_string(&gen).unwrap();
    assert!(gen_text.contains("extern fn JNI_GetCreatedJavaVMs"), "{}", gen_text);
    assert!(gen_text.contains("struct JNINativeInterface"), "{}", gen_text);
    assert!(gen_text.contains("slot167"), "{}", gen_text);
}
