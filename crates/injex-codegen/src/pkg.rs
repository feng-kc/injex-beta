//! `.injx` 包格式（见 docs/INJX_FORMAT.md）：ZIP 容器，包含
//!   - `manifest.toml`：包元数据与声明式权限（[injex]/[package]/[permissions]）
//!   - `code/main.wasm`：由 WASM 后端生成的 wasm32-wasi 模块
//!
//! manifest 手写 TOML，避免为两个 crate 引入 toml/serde 依赖。

use std::io::{Cursor, Write};

use zip::write::{FileOptions, ZipWriter};
use zip::{CompressionMethod, DateTime};

use injex_ir::Module as IxModule;
use injex_std::{PermissionSet, TargetOs};

use crate::{emit_wasm, CodegenError};

/// 包内 manifest 文件名。
pub const MANIFEST_NAME: &str = "manifest.toml";
/// 包内 WASM 模块路径。
pub const WASM_NAME: &str = "code/main.wasm";
/// manifest 格式版本（对应 docs/INJX_FORMAT.md 的 `[injex].version`）。
pub const FORMAT_VERSION: &str = "0.1";

fn err(msg: impl Into<String>) -> CodegenError {
    CodegenError { message: msg.into() }
}

/// 生成符合 INJX_FORMAT.md 的 manifest.toml。
///
/// 权限默认全部 false；`target_os` 写入 `[target] os`，`any` 表示不限制。
pub fn make_manifest(
    name: &str,
    entry: &str,
    permissions: &PermissionSet,
    target_os: TargetOs,
) -> String {
    format!(
        "[injex]\nversion = \"{}\"\nentry = \"{}\"\n\n\
         [package]\nname = \"{}\"\nauthors = []\n\n\
         [target]\nos = \"{}\"\n\n\
         [permissions]\nprocess_read = {}\ninject = {}\nnetwork = {}\n",
        FORMAT_VERSION,
        entry,
        name,
        target_os.as_str(),
        permissions.process_read,
        permissions.inject,
        permissions.network
    )
}

/// 将 IxIR 模块打包为 `.injx` 字节。
pub fn build_package(
    ix: &IxModule,
    name: &str,
    entry: &str,
    permissions: &PermissionSet,
    target_os: TargetOs,
) -> Result<Vec<u8>, CodegenError> {
    let wasm = emit_wasm(ix)?;
    let manifest = make_manifest(name, entry, permissions, target_os);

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
pub fn write_package(
    ix: &IxModule,
    name: &str,
    entry: &str,
    permissions: &PermissionSet,
    target_os: TargetOs,
    path: &std::path::Path,
) -> Result<(), CodegenError> {
    let bytes = build_package(ix, name, entry, permissions, target_os)?;
    std::fs::write(path, bytes)
        .map_err(|e| err(format!("写入包文件 '{}' 失败: {}", path.display(), e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_contains_target_os() {
        let m = make_manifest("demo", "main", &PermissionSet::deny_all(), TargetOs::Windows);
        assert!(m.contains("[target]\nos = \"windows\""), "{}", m);
        assert!(m.contains("[permissions]\nprocess_read = false"), "{}", m);
    }

    #[test]
    fn manifest_defaults_to_any_os() {
        let m = make_manifest("demo", "main", &PermissionSet::deny_all(), TargetOs::Any);
        assert!(m.contains("os = \"any\""), "{}", m);
    }
}
