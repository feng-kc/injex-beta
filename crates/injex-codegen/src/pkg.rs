//! `.injx` 包格式：一个 ZIP 归档，包含：
//!   - `manifest.json`：包元数据（格式版本、目标、入口）
//!   - `main.wasm`：由 WASM 后端生成的 wasm32-wasi 模块
//!
//! manifest 使用手写 JSON（避免为两个 crate 引入 serde 依赖）。

use std::io::{Cursor, Write};

use zip::write::{FileOptions, ZipWriter};
use zip::{CompressionMethod, DateTime};

use injex_ir::Module as IxModule;

use crate::{emit_wasm, CodegenError};

/// 包内 manifest 文件名。
pub const MANIFEST_NAME: &str = "manifest.json";
/// 包内 WASM 模块文件名。
pub const WASM_NAME: &str = "main.wasm";
/// 当前包格式版本。
pub const FORMAT_VERSION: u32 = 1;

fn err(msg: impl Into<String>) -> CodegenError {
    CodegenError { message: msg.into() }
}

/// 生成 `.injx` 清单 JSON。
pub fn make_manifest(entry: &str) -> String {
    format!(
        "{{\n  \"format\": \"injx\",\n  \"version\": {},\n  \"target\": \"wasm32-wasi\",\n  \"entry\": \"{}\"\n}}\n",
        FORMAT_VERSION, entry
    )
}

/// 将 IxIR 模块打包为 `.injx` 字节。
pub fn build_package(ix: &IxModule, entry: &str) -> Result<Vec<u8>, CodegenError> {
    let wasm = emit_wasm(ix)?;
    let manifest = make_manifest(entry);

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip: ZipWriter<&mut Cursor<Vec<u8>>> = ZipWriter::new(&mut cursor);
        let options: FileOptions<'_, ()> = FileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::default());

        zip.start_file(MANIFEST_NAME, options)
            .map_err(|e| err(format!("写入 manifest 失败: {}", e)))?;
        zip.write_all(manifest.as_bytes())
            .map_err(|e| err(format!("写入 manifest 失败: {}", e)))?;

        zip.start_file(WASM_NAME, options)
            .map_err(|e| err(format!("写入 wasm 失败: {}", e)))?;
        zip.write_all(&wasm)
            .map_err(|e| err(format!("写入 wasm 失败: {}", e)))?;

        zip.finish()
            .map_err(|e| err(format!("完成打包失败: {}", e)))?;
    }
    Ok(cursor.into_inner())
}

/// 将 IxIR 模块打包写入文件。
pub fn write_package(ix: &IxModule, entry: &str, path: &std::path::Path) -> Result<(), CodegenError> {
    let bytes = build_package(ix, entry)?;
    std::fs::write(path, bytes)
        .map_err(|e| err(format!("写入包文件 '{}' 失败: {}", path.display(), e)))
}
