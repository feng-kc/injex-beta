//! LLVM target 初始化辅助符号的空实现。
//!
//! winget 的 LLVM 19 是 DLL 共享库构建，`LLVM-C.dll` 不导出
//! `LLVM_InitializeAll*` / `LLVM_InitializeNative*` 这些便利 wrapper（它们
//! 本应由各 target 组件静态库提供）。inkwell 的 rlib 引用了这些符号，
//! 但 Injex codegen 只调用 `Target::initialize_x86()`（其 X86 专属符号在
//! LLVM-C.lib 中可用），从不调用这些便利函数，因此提供空实现以满足链接。
//!
//! 如果未来调用了这些函数，它们不会真正初始化 target——请勿在 codegen
//! 之外依赖它们。

macro_rules! llvm_init_stub {
    ($($name:ident),* $(,)?) => {
        $(
            #[no_mangle]
            pub extern "C" fn $name() {}
        )*
    };
}

llvm_init_stub!(
    LLVM_InitializeAllTargets,
    LLVM_InitializeAllTargetInfos,
    LLVM_InitializeAllTargetMCs,
    LLVM_InitializeAllAsmParsers,
    LLVM_InitializeAllAsmPrinters,
    LLVM_InitializeAllDisassemblers,
    LLVM_InitializeNativeTarget,
    LLVM_InitializeNativeAsmParser,
    LLVM_InitializeNativeAsmPrinter,
    LLVM_InitializeNativeDisassembler,
);
