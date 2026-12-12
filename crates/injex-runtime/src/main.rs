//! injex-runtime —— `.injx` 包运行时（基于 wasmtime + WASI preview1）。
//!
//! 读取 ZIP 包，提取 `main.wasm` 与 `manifest.json`，用 WASI 提供 stdout，
//! 调用清单中 `entry` 指定的导出函数（默认 `main`）。

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{anyhow, Context, Result};
use wasmtime::{Engine, Linker, Module, Store};
use wasmtime_wasi::p1::{add_to_linker_sync, WasiP1Ctx};
use wasmtime_wasi::WasiCtxBuilder;
use zip::ZipArchive;

const MANIFEST_NAME: &str = "manifest.toml";
const WASM_NAME: &str = "code/main.wasm";

struct HostState {
    wasi: WasiP1Ctx,
}

/// 将 wasmtime::Error（不实现 std::error::Error）转成 anyhow 错误。
fn werr(context: impl std::fmt::Display, err: wasmtime::Error) -> anyhow::Error {
    anyhow!("{}: {:#}", context, err)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("injex-runtime: 错误: {:#}", err);
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<ExitCode> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        return Err(anyhow!("用法: injex-runtime <app.injx>"));
    }
    let path = PathBuf::from(&args[1]);

    let file = File::open(&path)
        .with_context(|| format!("打开包 '{}' 失败", path.display()))?;
    let mut archive = ZipArchive::new(file)
        .with_context(|| format!("'{}' 不是有效的 .injx 包", path.display()))?;

    let manifest = read_entry(&mut archive, MANIFEST_NAME)?;
    let wasm_bytes = read_entry_bytes(&mut archive, WASM_NAME)?;

    let entry = parse_entry(&manifest).unwrap_or_else(|| "main".to_owned());

    let engine = Engine::default();
    let module = Module::from_binary(&engine, &wasm_bytes)
        .map_err(|e| werr("编译 wasm 模块失败", e))?;

    let mut linker = Linker::new(&engine);
    add_to_linker_sync(&mut linker, |state: &mut HostState| &mut state.wasi)
        .map_err(|e| werr("注册 WASI 失败", e))?;

    let mut builder = WasiCtxBuilder::new();
    builder.inherit_stdio().inherit_args();
    let wasi = builder.build_p1();
    let mut store = Store::new(&engine, HostState { wasi });

    let instance = linker
        .instantiate(&mut store, &module)
        .map_err(|e| werr("实例化 wasm 模块失败", e))?;

    let func = instance
        .get_typed_func::<(), i32>(&mut store, &entry)
        .map_err(|e| werr(format!("找不到入口函数 '{}'（应为 () -> i32）", entry), e))?;

    let _ = func
        .call(&mut store, ())
        .map_err(|e| werr("执行入口函数失败", e))?;
    Ok(ExitCode::SUCCESS)
}

fn read_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<String> {
    let mut file = archive
        .by_name(name)
        .with_context(|| format!("包内缺少 {}", name))?;
    let mut text = String::new();
    file.read_to_string(&mut text)
        .with_context(|| format!("读取 {} 失败", name))?;
    Ok(text)
}

fn read_entry_bytes(archive: &mut ZipArchive<File>, name: &str) -> Result<Vec<u8>> {
    let mut file = archive
        .by_name(name)
        .with_context(|| format!("包内缺少 {}", name))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .with_context(|| format!("读取 {} 失败", name))?;
    Ok(bytes)
}

/// 从 manifest.toml 的 `[injex]` 段提取 `entry = "..."`（手写解析，避免 toml 依赖）。
fn parse_entry(manifest: &str) -> Option<String> {
    let section = manifest.split("[injex]").nth(1)?;
    let section = section.split("\n[").next().unwrap_or(section);
    for line in section.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("entry") {
            let value = value.trim_start().strip_prefix('=')?.trim_start();
            let value = value.strip_prefix('"')?;
            let end = value.find('"')?;
            return Some(value[..end].to_owned());
        }
    }
    None
}
