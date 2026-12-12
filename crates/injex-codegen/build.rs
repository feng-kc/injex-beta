//! 为 `llvm19-1-no-llvm-linking` 手动链接 LLVM C API 库。
//!
//! winget 安装的 LLVM 19 不含 `llvm-config.exe`，llvm-sys 无法自动发现库，
//! 因此这里显式链接 LLVM 安装目录下的单体 `LLVM-C.lib`。

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let llvm_lib_dir = std::env::var("LLVM_LIB_DIR")
        .unwrap_or_else(|_| r"C:\Program Files\LLVM\lib".to_owned());

    println!("cargo:rustc-link-search=native={}", llvm_lib_dir);
    println!("cargo:rustc-link-lib=static=LLVM-C");

    // LLVM C API 依赖的若干系统库。
    println!("cargo:rustc-link-lib=dylib=shell32");
    println!("cargo:rustc-link-lib=dylib=advapi32");
    println!("cargo:rustc-link-lib=dylib=user32");
    println!("cargo:rustc-link-lib=dylib=kernel32");
}
