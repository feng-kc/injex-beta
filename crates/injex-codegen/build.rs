//! 为 `llvm19-1-no-llvm-linking` 手动链接 LLVM C API 库。
//!
//! - Windows：winget 安装的 LLVM 19 不含 `llvm-config.exe`，因此显式链接
//!   LLVM 安装目录下的单体 `LLVM-C.lib` 及系统库。
//! - Linux（CI）：用 `llvm-config` 定位 libLLVM，链接动态库 `LLVM-19`。

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    if cfg!(target_os = "windows") {
        let llvm_lib_dir = std::env::var("LLVM_LIB_DIR")
            .unwrap_or_else(|_| r"C:\Program Files\LLVM\lib".to_owned());
        println!("cargo:rustc-link-search=native={}", llvm_lib_dir);
        println!("cargo:rustc-link-lib=static=LLVM-C");
        // LLVM C API 依赖的若干 Windows 系统库。
        println!("cargo:rustc-link-lib=dylib=shell32");
        println!("cargo:rustc-link-lib=dylib=advapi32");
        println!("cargo:rustc-link-lib=dylib=user32");
        println!("cargo:rustc-link-lib=dylib=kernel32");
    } else {
        // Linux：优先用 llvm-config（CI 通过 apt 安装 llvm-19-dev）。
        let libdir = std::env::var("LLVM_LIB_DIR").ok().or_else(|| {
            let output = std::process::Command::new("llvm-config-19")
                .arg("--libdir")
                .output()
                .or_else(|_| std::process::Command::new("llvm-config").arg("--libdir").output())
                .ok();
            output
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        });

        if let Some(dir) = libdir {
            println!("cargo:rustc-link-search=native={}", dir);
            if cfg!(target_os = "macos") {
                // Homebrew llvm@19 提供 libLLVM.dylib，不带 "-19" 后缀。
                println!("cargo:rustc-link-lib=dylib=LLVM");
            } else {
                // Ubuntu 的 llvm-19-dev 提供 libLLVM-19.so（带 SONAME）。
                println!("cargo:rustc-link-lib=dylib=LLVM-19");
            }
        } else {
            // 兜底：系统默认库路径中的 libLLVM.so / libLLVM.dylib。
            println!("cargo:rustc-link-lib=dylib=LLVM");
        }
    }
}
