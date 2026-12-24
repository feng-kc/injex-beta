//! 诊断文本快照：逐字锁定 18 与 22~30 号在解释器 / WASM 的输出与诊断，
//! 防文案漂移。窗口 / GDI / DLL 仅 native 实跑，其余面三端诊断锁定（见 docs/TESTING.md）。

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
    let p = std::env::temp_dir().join(format!("injex-snapshot-{}-{}", tag, std::process::id()));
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

fn norm(s: &[u8]) -> String {
    String::from_utf8_lossy(s).replace("\r\n", "\n").trim_end_matches('\n').to_owned()
}

fn fixture(name: &str) -> String {
    repo_root().join("examples").join(name).to_str().unwrap().to_owned()
}

fn libs() -> Vec<String> {
    vec![
        repo_root().join("libs").to_str().unwrap().to_owned(),
        repo_root().join("libs/ext").to_str().unwrap().to_owned(),
    ]
}

fn run_interp(file: &str) -> Output {
    let mut c = cli();
    c.arg("run").arg(fixture(file));
    for l in libs() { c.arg("--lib-path").arg(l); }
    c.output().expect("run 应完成")
}

fn build_pkg(file: &str) -> Output {
    let out = temp_dir("pkg").join("snap.injx");
    let mut c = cli();
    c.args(["build", &fixture(file), "-m", "pkg", "-o", out.to_str().unwrap()]);
    for l in libs() { c.arg("--lib-path").arg(l); }
    c.output().expect("pkg build 应完成")
}

/// 构造带具体文件路径的期望诊断（与编译器 `file:line:col` 格式一致）。
fn expect_extern(file: &str, symbols: &str, backend: &str) -> String {
    format!("{}:1:1: IR 错误: extern fn 仅 native 后端支持：{}；当前后端：{}",
        fixture(file), symbols, backend)
}

const FASTWINAPI_SYMS: &str = "GetModuleHandleA, RegisterClassExA, CreateWindowExA, DestroyWindow, ShowWindow, UpdateWindow, GetMessageA, TranslateMessage, DispatchMessageA, PostQuitMessage, PostMessageA, DefWindowProcA, SendMessageA, InvalidateRect, GetClientRect, MessageBoxA, RegisterClassExW, CreateWindowExW, GetMessageW, TranslateMessage, DispatchMessageW, MessageBoxW, MultiByteToWideChar, WideCharToMultiByte, GlobalAlloc, GlobalFree";

#[test]
fn withdrawal_warning_snapshot_18() {
    let warning = "injex: 警告: WinApi 原语 'ffi_winapi_available' 仅 Windows native exe 支持，已取消调用";
    let interp = run_interp("18_winapi_probe.ix");
    assert_eq!(norm(&interp.stdout), "false\nskipped", "18 解释器 stdout 漂移");
    assert_eq!(norm(&interp.stderr), warning, "18 解释器警告漂移");
    let pkg = build_pkg("18_winapi_probe.ix");
    assert!(pkg.status.success(), "18 pkg 应成功");
    let warning = "injex: 警告: WinApi 原语 'ffi_winapi_available' 仅 Windows native exe 支持，已取消调用";
    assert_eq!(norm(&pkg.stderr), warning, "18 WASM 警告漂移");
    assert!(norm(&pkg.stdout).starts_with("injex: 已生成 "), "18 WASM 应生成产物: {}", norm(&pkg.stdout));
}

#[test]
fn diagnostic_snapshot_22_to_30() {
    // 22 / 23 / 30：fastwinapi 声明面（22 额外含 demo 自声明 ExitProcess）
    let syms_22 = format!("{}, ExitProcess", FASTWINAPI_SYMS);
    let cases: Vec<(&str, &str)> = vec![
        ("22_window.ix", &syms_22),
        ("23_wide_probe.ix", FASTWINAPI_SYMS),
        ("24_dll_host.ix", "LoadLibraryA, GetProcAddress, FreeLibrary"),
        ("25_fnval.ix", "函数值仅 native 后端支持"),
        ("26_callback_ctx.ix", "EnumWindows"),
        ("27_bindgen.ix", "add_pair, sub_pair, LoadLibraryA, GetProcAddress, FreeLibrary"),
        ("28_shellexecute.ix", "ShellExecuteA, ShellExecuteExA"),
        ("29_gditext.ix", "BeginPaint, EndPaint, GetDC, ReleaseDC, TextOutA, GetModuleHandleA, RegisterClassExA, CreateWindowExA, ShowWindow, UpdateWindow, GetMessageA, TranslateMessage, DispatchMessageA, DestroyWindow, PostQuitMessage, PostMessageA, DefWindowProcA"),
        ("30_package_dep.ix", FASTWINAPI_SYMS),
    ];

    for (file, marker) in cases {
        let interp = run_interp(file);
        let wasm = build_pkg(file);
        assert!(!interp.status.success(), "{} 解释器应拒绝", file);
        assert!(!wasm.status.success(), "{} WASM 应拒绝", file);
        if file == "25_fnval.ix" {
            // 函数值诊断格式不同（解释器运行时 / WASM 代码生成），逐字锁定
            assert_eq!(norm(&interp.stderr), format!("{}:14:42: 运行时错误: {}", fixture(file), marker), "25 解释器");
            assert_eq!(norm(&wasm.stderr), format!("injex: 错误: 代码生成错误: {}", marker), "25 WASM");
        } else {
            assert_eq!(norm(&interp.stderr), expect_extern(file, marker, "解释器"), "{} 解释器", file);
            assert_eq!(norm(&wasm.stderr), expect_extern(file, marker, "WASM"), "{} WASM", file);
        }
        assert_eq!(norm(&interp.stdout), "", "{} 解释器 stdout 应为空", file);
        assert_eq!(norm(&wasm.stdout), "", "{} WASM stdout 应为空", file);
    }
}

#[test]
fn dll_flag_diagnostic_snapshot() {
    for backend in ["解释器", "WASM"] {
        let out = temp_dir("dl").join("snap.injx");
        let mut c = cli();
        if backend == "解释器" {
            c.args(["run", &fixture("24_dll.ix"), "--dll"]);
        } else {
            c.args(["build", &fixture("24_dll.ix"), "-m", "pkg", "--dll", "-o", out.to_str().unwrap()]);
        }
        for l in libs() { c.arg("--lib-path").arg(l); }
        let output = c.output().expect("应完成");
        assert!(!output.status.success(), "--dll {} 应拒绝", backend);
        assert_eq!(norm(&output.stderr),
            format!("{}:1:1: IR 错误: --dll 仅 native 后端支持；当前后端：{}", fixture("24_dll.ix"), backend),
            "--dll {} 快照漂移", backend);
    }
}
