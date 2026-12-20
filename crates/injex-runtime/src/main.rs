//! injex-runtime —— `.injx` 包运行时（基于 wasmtime + WASI preview1）。
//!
//! 读取 ZIP 包，提取 `main.wasm` 与 `manifest.toml`，用 WASI 提供 stdout，
//! 调用清单中 `entry` 指定的导出函数（默认 `main`）。
//! symbiosis 宿主函数在此注册，权限由 manifest `[permissions]` 决定。

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{anyhow, Context, Result};
use wasmtime::{Caller, Config, Engine, Linker, Memory, Module, Store, Trap};
use wasmtime_wasi::p1::{add_to_linker_sync, WasiP1Ctx};
use wasmtime_wasi::WasiCtxBuilder;
use zip::ZipArchive;

use injex_std::{
    handle_stat, host_attach, host_list, host_spawn, inject_library, mem_read, mem_write,
    net_request, Error as IxError, HostContext, LibraryPermissionRegistry, LibraryPermissions,
    PermissionSet, ProcessInfo, QualifiedPermission, TargetOs,
};

mod str_host;

use injex_std::{MAX_STR_SLOT, MAX_STR_VEC_SEGMENTS};

const MANIFEST_NAME: &str = "manifest.toml";
const WASM_NAME: &str = "code/main.wasm";
/// 与 codegen 约定一致：symbiosis 字符串槽的内容容量（长度字段偏移）。
const STR_LEN_OFFSET: i32 = MAX_STR_SLOT as i32;
const STR_SLOT_SIZE: usize = MAX_STR_SLOT + 4;
/// 字符串内建结果槽（codegen 的 STR_RESULT_SLOT），写 string 槽或标量字节。
const STR_RESULT_SLOT: i32 = 60000;
/// Vec 返回字符串内建的固定结果区（与 codegen 一致，见 docs/VEC_WASM_ABI_DESIGN.md）。
const STR_VEC_RESULT_SLOT: i32 = 270000;
const STR_VEC_DATA_BASE: i32 = 270016;
const STR_VEC_DATA_END: i32 = 278000;
const STR_VEC_STRING_BASE: i32 = 280000;
const STR_VEC_STRING_END: i32 = 299000;
/// 默认 wasm fuel 预算：显著高于 tests/bench/throughput.ix 的 1000 万次循环。
const DEFAULT_WASM_FUEL: u64 = 1_000_000_000;
/// 实例化阶段的独立预算：只覆盖 wasm 初始化指令，不参与入口函数预算。
const INIT_FUEL: u64 = 10_000_000;
/// 仅用于回归测试/调试的 fuel 覆盖入口；未设置或非法时回退到 DEFAULT_WASM_FUEL。
const WASM_FUEL_ENV: &str = "INJEX_FUEL";

fn wasm_fuel_budget() -> u64 {
    std::env::var(WASM_FUEL_ENV)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_WASM_FUEL)
}

struct HostState {
    wasi: WasiP1Ctx,
    /// 宿主上下文共享给各 host 函数闭包（Func::wrap 要求 'static + Send）。
    symbiosis: Arc<Mutex<HostContext>>,
}

/// 轻量宿主消息错误，实现 std::error::Error 以便构造 wasmtime::Error。
#[derive(Debug)]
struct HostMsg(String);
impl std::fmt::Display for HostMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for HostMsg {}
fn host_err(msg: impl Into<String>) -> wasmtime::Error {
    wasmtime::Error::new(HostMsg(msg.into()))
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

    let entry = parse_field(&manifest, "injex", "entry").unwrap_or_else(|| "main".to_owned());
    let permissions = parse_permissions(&manifest)?;
    let library_registry = load_library_registry(&mut archive)?;
    validate_extra_permissions(&permissions, &library_registry)?;

    // OS 限制：manifest [target].os 缺省为 any（不限制）。
    let target_os = match parse_field(&manifest, "target", "os") {
        Some(value) => TargetOs::parse(&value).ok_or_else(|| {
            anyhow!(
                "包声明了无法识别的目标系统 '{}'（可用: any/windows/linux/macos）",
                value
            )
        })?,
        None => TargetOs::Any,
    };
    if !target_os.matches_current() {
        return Err(anyhow!(
            "该包仅限 {} 系统运行，当前系统为 {}",
            target_os,
            TargetOs::current()
        ));
    }

    let mut config = Config::new();
    config.consume_fuel(true);
    let engine = Engine::new(&config)
        .map_err(|e| anyhow!("创建 wasm Engine 失败: {:#}", e))?;
    let module = Module::from_binary(&engine, &wasm_bytes)
        .map_err(|e| anyhow!("编译 wasm 模块失败: {:#}", e))?;

    let mut linker = Linker::new(&engine);
    add_to_linker_sync(&mut linker, |state: &mut HostState| &mut state.wasi)
        .map_err(|e| anyhow!("注册 WASI 失败: {:#}", e))?;
    register_symbiosis(&mut linker)?;
    register_math(&mut linker)?;
    register_str(&mut linker)?;

    let mut builder = WasiCtxBuilder::new();
    builder.inherit_stdio().inherit_args();
    let wasi = builder.build_p1();
    let mut store = Store::new(
        &engine,
        HostState {
            wasi,
            symbiosis: Arc::new(Mutex::new(HostContext::new(permissions))),
        },
    );
    // 实例化阶段只需少量 fuel 跑初始化指令；预算在进入入口函数时才生效。
    store
        .set_fuel(INIT_FUEL)
        .map_err(|e| anyhow!("设置 wasm fuel 失败: {:#}", e))?;

    let instance = linker
        .instantiate(&mut store, &module)
        .map_err(|e| anyhow!("实例化 wasm 模块失败: {:#}", e))?;

    store
        .set_fuel(wasm_fuel_budget())
        .map_err(|e| anyhow!("设置 wasm fuel 失败: {:#}", e))?;

    let func = instance
        .get_typed_func::<(), i32>(&mut store, &entry)
        .map_err(|e| anyhow!("找不到入口函数 '{}'（应为 () -> i32）: {:#}", entry, e))?;

    match func.call(&mut store, ()) {
        Ok(_) => {}
        Err(e) if matches!(e.downcast_ref::<Trap>(), Some(&Trap::OutOfFuel)) => {
            eprintln!("Uncaught OutOfFuel: fuel 耗尽（疑似死循环）");
            return Ok(ExitCode::from(1));
        }
        Err(e) => return Err(anyhow!("执行入口函数失败: {:#}", e)),
    }

    // 检查未捕获的 Injex 异常（错误槽由 codegen/runtime 共享的固定地址）。
    if let Some(msg) = read_uncaught(&mut store, &instance)? {
        eprintln!("{}", msg);
        return Ok(ExitCode::from(1));
    }
    Ok(ExitCode::SUCCESS)
}

/// 从某 TOML 段读取字符串字段（手写解析，避免 toml 依赖）。
fn parse_field(manifest: &str, section: &str, key: &str) -> Option<String> {
    let header = format!("[{}]", section);
    let body = manifest.split(&header).nth(1)?.split("\n[").next()?;
    for line in body.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix(key) {
            let value = value.trim_start().strip_prefix('=')?.trim_start();
            let value = value.strip_prefix('"')?;
            let end = value.find('"')?;
            return Some(value[..end].to_owned());
        }
    }
    None
}

/// 从 manifest `[permissions]` 解析权限。缺失字段默认 false（拒绝）。
fn parse_permissions(manifest: &str) -> Result<PermissionSet> {
    fn read_bool(manifest: &str, key: &str) -> bool {
        if let Some(body) = manifest.split("[permissions]").nth(1) {
            let body = body.split("\n[").next().unwrap_or(body);
            for line in body.lines() {
                let line = line.trim();
                if let Some(value) = line.strip_prefix(key) {
                    if let Some(value) = value.trim_start().strip_prefix('=') {
                        return value.trim().starts_with("true");
                    }
                }
            }
        }
        false
    }

    fn read_extra(manifest: &str) -> Result<Vec<QualifiedPermission>> {
        let Some(body) = manifest.split("[permissions]").nth(1) else {
            return Ok(Vec::new());
        };
        let body = body.split("\n[").next().unwrap_or(body);
        for line in body.lines() {
            let line = line.trim();
            let Some(value) = line.strip_prefix("extra") else {
                continue;
            };
            let Some(value) = value.trim_start().strip_prefix('=') else {
                continue;
            };
            let value = value.trim();
            let Some(inner) = value
                .strip_prefix('[')
                .and_then(|value| value.strip_suffix(']'))
            else {
                return Err(anyhow!("manifest [permissions].extra 必须是字符串数组"));
            };
            let mut extras = Vec::new();
            for item in inner.split(',') {
                let item = item.trim();
                if item.is_empty() {
                    continue;
                }
                let raw = item
                    .strip_prefix('"')
                    .and_then(|value| value.strip_suffix('"'))
                    .unwrap_or(item);
                let permission: QualifiedPermission = raw.parse().map_err(|e| {
                    anyhow!("manifest extra 权限 '{}' 非法: {}", raw, e)
                })?;
                extras.push(permission);
            }
            return Ok(extras);
        }
        Ok(Vec::new())
    }

    let mut set = PermissionSet::from_flags(
        read_bool(manifest, "process_read"),
        read_bool(manifest, "inject"),
        read_bool(manifest, "network"),
    );
    for permission in read_extra(manifest)? {
        set.grant_extra(permission);
    }
    Ok(set)
}

/// 从 `.injx` 包内 `lib/*/manifest.toml` 读取库权限声明，填充 runtime 注册表。
/// 这里只建立权限元数据链路，不做库 wasm/IR 的动态加载。
fn load_library_registry(archive: &mut ZipArchive<File>) -> Result<LibraryPermissionRegistry> {
    let mut registry = LibraryPermissionRegistry::default();
    for index in 0..archive.len() {
        let mut entry = archive
            .by_index(index)
            .with_context(|| format!("读取包内第 {} 项失败", index))?;
        let name = entry.name().to_owned();
        if !(name.starts_with("lib/") && name.ends_with("/manifest.toml")) {
            continue;
        }
        let mut text = String::new();
        entry
            .read_to_string(&mut text)
            .with_context(|| format!("读取库清单 '{}' 失败", name))?;
        let decl = LibraryPermissions::parse(&text)
            .with_context(|| format!("解析库清单 '{}' 失败", name))?;
        decl.register_into(&mut registry)
            .with_context(|| format!("登记库清单 '{}' 失败", name))?;
    }
    Ok(registry)
}

/// runtime 加载时校验 `extra` 授权：必须存在于某个库 manifest 的
/// `[exports].permissions` 中；未导出、拼错或未携带库清单一律拒绝。
fn validate_extra_permissions(
    permissions: &PermissionSet,
    registry: &LibraryPermissionRegistry,
) -> Result<()> {
    registry
        .validate_grants(permissions)
        .map_err(|e| anyhow!("{}", e))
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

/// 把 injex-std 错误类别映射到 prelude 内置异常（struct id 按固定顺序）。
fn host_error_info(err: &IxError) -> (i32, &'static str, String) {
    let (type_id, class) = match err {
        IxError::PermissionDenied { .. } => (EXC_PERMISSION_DENIED, "PermissionDenied"),
        IxError::ProcessNotFound { .. } => (EXC_PROCESS_NOT_FOUND, "ProcessNotFound"),
        IxError::InvalidHandle { .. } => (EXC_INVALID_HANDLE, "InvalidHandle"),
        IxError::NotImplemented { .. } => (EXC_NOT_IMPLEMENTED, "NotImplemented"),
        IxError::UnsupportedPlatform { .. } => (EXC_UNSUPPORTED_PLATFORM, "UnsupportedPlatform"),
        IxError::Io(_) => (EXC_IO, "Io"),
        IxError::InvalidArgument(_) => (EXC_INVALID_ARGUMENT, "InvalidArgument"),
    };
    let text = err.to_string();
    let prefix = format!("{}: ", class);
    let message = text.strip_prefix(&prefix).unwrap_or(text.as_str()).to_owned();
    (type_id, class, message)
}

/// 宿主 API 出错时不 trap，而是写入 Injex 错误槽，供调用后的 IR 检查分派 catch。
fn write_host_exception(
    caller: &mut Caller<'_, HostState>,
    err: &IxError,
) -> Result<(), wasmtime::Error> {
    let (type_id, class, message) = host_error_info(err);
    let memory = get_memory(caller)?;
    write_string_slot(caller, &memory, HOST_EXC_NAME_SLOT, STR_LEN_OFFSET, class.as_bytes())?;
    write_string_slot(caller, &memory, HOST_EXC_MSG_SLOT, STR_LEN_OFFSET, message.as_bytes())?;
    let data = memory.data_mut(caller);
    // 最小异常实例：Error.message 在字段 0，指向消息字符串槽。
    write_u32(data, HOST_EXC_VALUE, HOST_EXC_MSG_SLOT as u32)?;
    write_u32(data, ERR_VALUE, HOST_EXC_VALUE as u32)?;
    write_u32(data, ERR_TYPE, type_id as u32)?;
    write_u32(data, ERR_NAME, HOST_EXC_NAME_SLOT as u32)?;
    write_u32(data, ERR_MSG, HOST_EXC_MSG_SLOT as u32)?;
    write_u32(data, ERR_FLAG, 1)?;
    Ok(())
}

fn write_u32(data: &mut [u8], offset: usize, value: u32) -> Result<(), wasmtime::Error> {
    data.get_mut(offset..offset + 4)
        .ok_or_else(|| host_err("宿主异常槽越界"))?
        .copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// 锁定宿主上下文，锁被污染时返回 wasmtime 错误（禁止 panic）。
fn lock_ctx<'a>(caller: &'a Caller<'_, HostState>) -> Result<MutexGuard<'a, HostContext>, wasmtime::Error> {
    caller
        .data()
        .symbiosis
        .lock()
        .map_err(|e| host_err(format!("宿主上下文锁被污染: {}", e)))
}

/// 将字符串写入 wasm 线性内存的字符串槽（内容 + 长度字段）。异常消息允许截断。
fn write_string_slot(
    caller: &mut Caller<'_, HostState>,
    memory: &Memory,
    slot: i32,
    cap: i32,
    data: &[u8],
) -> Result<(), wasmtime::Error> {
    let len = data.len().min(cap.max(0) as usize).min(MAX_STR_SLOT);
    write_string_slot_bytes(caller, memory, slot, len, data)
}

fn write_string_slot_bytes(
    caller: &mut Caller<'_, HostState>,
    memory: &Memory,
    slot: i32,
    len: usize,
    data: &[u8],
) -> Result<(), wasmtime::Error> {
    write_bytes(caller, memory, slot as usize, &data[..len])?;
    write_bytes(
        caller,
        memory,
        (slot + STR_LEN_OFFSET) as usize,
        &(len as u32).to_le_bytes(),
    )
}

fn write_bytes(
    caller: &mut Caller<'_, HostState>,
    memory: &Memory,
    offset: usize,
    data: &[u8],
) -> Result<(), wasmtime::Error> {
    let end = offset
        .checked_add(data.len())
        .ok_or_else(|| host_err("内存偏移溢出"))?;
    if end > memory.data(&*caller).len() {
        return Err(host_err("symbiosis 字符串槽越界"));
    }
    memory.data_mut(caller)[offset..end].copy_from_slice(data);
    Ok(())
}

/// 从 wasm 线性内存的字符串槽读取 UTF-8 字符串（内容 + 偏移 252 处的 u32 长度）。
fn read_string_slot(
    caller: &Caller<'_, HostState>,
    memory: &Memory,
    slot: i32,
) -> Result<String, wasmtime::Error> {
    let data = memory.data(caller);
    let base = slot as usize;
    let len_offset = base
        .checked_add(MAX_STR_SLOT)
        .ok_or_else(|| host_err("字符串槽偏移溢出"))?;
    if len_offset + 4 > data.len() {
        return Err(host_err("symbiosis 字符串槽越界"));
    }
    let len = u32::from_le_bytes(data[len_offset..len_offset + 4].try_into().unwrap()) as usize;
    if len > MAX_STR_SLOT || base + len > data.len() {
        return Err(host_err("symbiosis 字符串槽长度非法"));
    }
    String::from_utf8(data[base..base + len].to_vec())
        .map_err(|e| host_err(format!("symbiosis 字符串非 UTF-8: {}", e)))
}

// 异常错误槽（与 codegen 约定一致）。
const ERR_FLAG: usize = 300000;
const ERR_TYPE: usize = 300004;
const ERR_VALUE: usize = 300008;
const ERR_NAME: usize = 300012;
const ERR_MSG: usize = 300016;

// prelude 内置异常固定顺序；宿主错误按此映射为可 catch 的异常类。
const EXC_PERMISSION_DENIED: i32 = 1;
const EXC_PROCESS_NOT_FOUND: i32 = 2;
const EXC_INVALID_HANDLE: i32 = 3;
const EXC_NOT_IMPLEMENTED: i32 = 4;
const EXC_IO: i32 = 5;
const EXC_INVALID_ARGUMENT: i32 = 6;
// prelude 中 UnsupportedPlatform 追加在 Handle 之后，保持既有 ID 不变。
const EXC_UNSUPPORTED_PLATFORM: i32 = 9;

// 宿主构造的异常实例/字符串槽；远离异常位图区，位于 16 页线性内存内。
const HOST_EXC_NAME_SLOT: i32 = 310000;
const HOST_EXC_MSG_SLOT: i32 = 310256;
const HOST_EXC_VALUE: usize = 310512;

/// 检查错误槽是否残留未捕获异常，返回待输出的 "Uncaught T: msg"。
/// 只在入口函数调用返回后调用一次。
fn read_uncaught(store: &mut Store<HostState>, instance: &wasmtime::Instance) -> Result<Option<String>> {
    let memory = instance
        .get_export(&mut *store, "memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| anyhow!("wasm 模块未导出 memory"))?;
    let flag = read_i32(store, &memory, ERR_FLAG)?;
    if flag == 0 {
        return Ok(None);
    }
    let name_ptr = read_i32(store, &memory, ERR_NAME)?;
    let msg_ptr = read_i32(store, &memory, ERR_MSG)?;
    let name = read_slot_string(store, &memory, name_ptr)?;
    let message = read_slot_string(store, &memory, msg_ptr)?;
    Ok(Some(format!("Uncaught {}: {}", name, message)))
}

fn read_i32(store: &Store<HostState>, memory: &Memory, offset: usize) -> Result<i32> {
    let data = memory.data(store);
    let bytes = data
        .get(offset..offset + 4)
        .ok_or_else(|| anyhow!("错误槽偏移越界"))?;
    Ok(i32::from_le_bytes(bytes.try_into().unwrap()))
}

fn read_slot_string(store: &Store<HostState>, memory: &Memory, slot: i32) -> Result<String> {
    let data = memory.data(store);
    let base = slot as usize;
    let len_off = base + MAX_STR_SLOT;
    let bytes = data
        .get(base..len_off)
        .ok_or_else(|| anyhow!("字符串槽越界"))?;
    let len = {
        let lb = data
            .get(len_off..len_off + 4)
            .ok_or_else(|| anyhow!("字符串槽长度字段越界"))?;
        (u32::from_le_bytes(lb.try_into().unwrap()) as usize).min(MAX_STR_SLOT)
    };
    Ok(String::from_utf8_lossy(&bytes[..len]).into_owned())
}

/// 从 caller 获取导出的 memory。
fn get_memory(caller: &mut Caller<'_, HostState>) -> Result<Memory, wasmtime::Error> {
    caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| host_err("wasm 模块未导出 memory"))
}

// host 结构化结果槽地址（与 codegen 一致）。
const HOST_LIST_VEC: i32 = 180000;
const HOST_LIST_DATA: i32 = 180016;
const HOST_LIST_NAMES: i32 = 185000;
#[allow(dead_code)]
const HOST_HANDLE_SLOT: i32 = 195000;
const HOST_READ_VEC: i32 = 196000;
const HOST_READ_DATA: i32 = 196016;

/// 注册 symbiosis host 函数（v0.3 结构化 ABI）。
fn register_symbiosis(linker: &mut Linker<HostState>) -> Result<()> {
    // host_list(vec_desc_ptr) -> count；写 Vec<Process> 描述符 + Process 实例 + name 槽。
    linker.func_wrap(
        "symbiosis", "host_list",
        |mut caller: Caller<'_, HostState>, _slot: i32| -> wasmtime::Result<i32> {
            let result = {
                let ctx = lock_ctx(&caller)?;
                host_list(&ctx)
            };
            let procs: Vec<ProcessInfo> = match result {
                Ok(v) => v,
                Err(e) => {
                    write_host_exception(&mut caller, &e)?;
                    return Ok(0);
                }
            };
            let count = procs.len() as i32;
            let memory = get_memory(&mut caller)?;
            {
                let data = memory.data_mut(&mut caller);
                // Vec 描述符：ptr=HOST_LIST_DATA, len=count, cap=count。
                data[HOST_LIST_VEC as usize..HOST_LIST_VEC as usize + 4].copy_from_slice(&(HOST_LIST_DATA as u32).to_le_bytes());
                data[HOST_LIST_VEC as usize + 4..HOST_LIST_VEC as usize + 8].copy_from_slice(&(count as u32).to_le_bytes());
                data[HOST_LIST_VEC as usize + 8..HOST_LIST_VEC as usize + 12].copy_from_slice(&(count as u32).to_le_bytes());
                for (i, p) in procs.iter().enumerate() {
                    // Process 实例：12 字节 {pid:i64, name_ptr:i32}。
                    let base = HOST_LIST_DATA as usize + i * 12;
                    data[base..base + 8].copy_from_slice(&(p.pid as i64).to_le_bytes());
                    let name_ptr = HOST_LIST_NAMES as usize + i * STR_SLOT_SIZE;
                    data[base + 8..base + 12].copy_from_slice(&(name_ptr as u32).to_le_bytes());
                    // name 字符串槽：256 字节（内容 + 长度@252）。
                    let nb = name_ptr;
                    let bytes = p.name.as_bytes();
                    let len = bytes.len().min(MAX_STR_SLOT);
                    data[nb..nb + len].copy_from_slice(&bytes[..len]);
                    data[nb + MAX_STR_SLOT..nb + STR_SLOT_SIZE]
                        .copy_from_slice(&(len as u32).to_le_bytes());
                }
            }
            Ok(count)
        },
    )?;

    // host_attach(pid:i64, slot) -> 0；写 Handle {pid:i64,id:i64} 到 slot。
    linker.func_wrap(
        "symbiosis", "host_attach",
        |mut caller: Caller<'_, HostState>, pid: i64, slot: i32| -> wasmtime::Result<i32> {
            let result = {
                let mut ctx = lock_ctx(&caller)?;
                host_attach(&mut ctx, pid as u32)
            };
            let h = match result {
                Ok(v) => v,
                Err(e) => {
                    write_host_exception(&mut caller, &e)?;
                    return Ok(0);
                }
            };
            let base = slot as usize;
            let memory = get_memory(&mut caller)?;
            let data = memory.data_mut(&mut caller);
            data[base..base + 8].copy_from_slice(&h.pid.to_le_bytes());
            data[base + 8..base + 16].copy_from_slice(&h.id.to_le_bytes());
            Ok(h.id as i32)
        },
    )?;

    // host_spawn(path_slot, result_slot) -> 0。
    linker.func_wrap(
        "symbiosis", "host_spawn",
        |mut caller: Caller<'_, HostState>, path_slot: i32, slot: i32| -> wasmtime::Result<i32> {
            let path = { let memory = get_memory(&mut caller)?; read_string_slot(&caller, &memory, path_slot)? };
            let result = {
                let mut ctx = lock_ctx(&caller)?;
                host_spawn(&mut ctx, &path)
            };
            let h = match result {
                Ok(v) => v,
                Err(e) => {
                    write_host_exception(&mut caller, &e)?;
                    return Ok(0);
                }
            };
            let memory = get_memory(&mut caller)?;
            let base = slot as usize;
            let data = memory.data_mut(&mut caller);
            data[base..base + 8].copy_from_slice(&h.pid.to_le_bytes());
            data[base + 8..base + 16].copy_from_slice(&h.id.to_le_bytes());
            Ok(h.id as i32)
        },
    )?;

    // handle_stat(handle_ptr, result_slot, cap, _) -> slot_ptr
    linker.func_wrap(
        "symbiosis", "handle_stat",
        |mut caller: Caller<'_, HostState>, handle: i32, slot: i32, _cap: i32, _d: i32| -> wasmtime::Result<i32> {
            let id = {
                let memory = get_memory(&mut caller)?;
                let data = memory.data(&caller);
                i64::from_le_bytes(data[handle as usize + 8..handle as usize + 16].try_into().unwrap()) as i32
            };
            let result = {
                let ctx = lock_ctx(&caller)?;
                handle_stat(&ctx, id)
            };
            let text = match result {
                Ok(v) => v,
                Err(e) => {
                    write_host_exception(&mut caller, &e)?;
                    return Ok(0);
                }
            };
            if text.len() > MAX_STR_SLOT {
                let err = IxError::InvalidArgument(format!(
                    "host 字符串结果长度 {} 超过槽上限 {}",
                    text.len(),
                    MAX_STR_SLOT
                ));
                write_host_exception(&mut caller, &err)?;
                return Ok(0);
            }
            let memory = get_memory(&mut caller)?;
            write_string_slot(&mut caller, &memory, slot, STR_LEN_OFFSET, text.as_bytes())?;
            Ok(slot)
        },
    )?;

    // handle_read(handle_ptr, addr:i64, len:i64, vec_desc_ptr) -> count。
    linker.func_wrap(
        "symbiosis", "handle_read",
        |mut caller: Caller<'_, HostState>, handle: i32, addr: i64, len: i64, _slot: i32| -> wasmtime::Result<i32> {
            let id = {
                let memory = get_memory(&mut caller)?;
                let data = memory.data(&caller);
                i64::from_le_bytes(data[handle as usize + 8..handle as usize + 16].try_into().unwrap()) as i32
            };
            let result = {
                let ctx = lock_ctx(&caller)?;
                mem_read(&ctx, id, addr as u64, len as usize)
            };
            let bytes = match result {
                Ok(v) => v,
                Err(e) => {
                    write_host_exception(&mut caller, &e)?;
                    return Ok(0);
                }
            };
            let n = bytes.len() as i32;
            let memory = get_memory(&mut caller)?;
            let data = memory.data_mut(&mut caller);
            data[HOST_READ_VEC as usize..HOST_READ_VEC as usize + 4].copy_from_slice(&(HOST_READ_DATA as u32).to_le_bytes());
            data[HOST_READ_VEC as usize + 4..HOST_READ_VEC as usize + 8].copy_from_slice(&(n as u32).to_le_bytes());
            data[HOST_READ_VEC as usize + 8..HOST_READ_VEC as usize + 12].copy_from_slice(&(n as u32).to_le_bytes());
            data[HOST_READ_DATA as usize..HOST_READ_DATA as usize + bytes.len()].copy_from_slice(&bytes);
            Ok(n)
        },
    )?;

    // handle_write(handle_ptr, addr:i64, data_slot, _) -> 0（简化：data_slot 指向字符串槽，内容为字节文本）。
    linker.func_wrap(
        "symbiosis", "handle_write",
        |mut caller: Caller<'_, HostState>, handle: i32, addr: i64, _len: i64, slot: i32| -> wasmtime::Result<i32> {
            let data_bytes = {
                let memory = get_memory(&mut caller)?;
                read_string_slot(&caller, &memory, slot)?.into_bytes()
            };
            let id = {
                let memory = get_memory(&mut caller)?;
                let data = memory.data(&caller);
                i64::from_le_bytes(data[handle as usize + 8..handle as usize + 16].try_into().unwrap()) as i32
            };
            let result = {
                let ctx = lock_ctx(&caller)?;
                mem_write(&ctx, id, addr as u64, &data_bytes)
            };
            if let Err(e) = result {
                write_host_exception(&mut caller, &e)?;
            }
            Ok(0)
        },
    )?;

    linker.func_wrap(
        "symbiosis", "inject_library",
        |mut caller: Caller<'_, HostState>, handle: i32, slot: i32, _c: i32, _d: i32| -> wasmtime::Result<i32> {
            let path = { let memory = get_memory(&mut caller)?; read_string_slot(&caller, &memory, slot)? };
            let id = {
                let memory = get_memory(&mut caller)?;
                let data = memory.data(&caller);
                i64::from_le_bytes(data[handle as usize + 8..handle as usize + 16].try_into().unwrap()) as i32
            };
            let result = {
                let ctx = lock_ctx(&caller)?;
                inject_library(&ctx, id, &path)
            };
            if let Err(e) = result {
                write_host_exception(&mut caller, &e)?;
            }
            Ok(0)
        },
    )?;

    linker.func_wrap(
        "symbiosis", "net_request",
        |mut caller: Caller<'_, HostState>, slot: i32, result_slot: i32, _cap: i32, _d: i32| -> wasmtime::Result<i32> {
            let url = { let memory = get_memory(&mut caller)?; read_string_slot(&caller, &memory, slot)? };
            let result = { let ctx = lock_ctx(&caller)?; net_request(&ctx, &url) };
            let body = match result {
                Ok(v) => v,
                Err(e) => {
                    write_host_exception(&mut caller, &e)?;
                    return Ok(0);
                }
            };
            if body.len() > MAX_STR_SLOT {
                let err = IxError::InvalidArgument(format!(
                    "host 字符串结果长度 {} 超过槽上限 {}",
                    body.len(),
                    MAX_STR_SLOT
                ));
                write_host_exception(&mut caller, &err)?;
                return Ok(0);
            }
            let memory = get_memory(&mut caller)?;
            write_string_slot(&mut caller, &memory, result_slot, STR_LEN_OFFSET, body.as_bytes())?;
            Ok(result_slot)
        },
    )?;
    Ok(())
}

/// 注册 math_* 内建 import：与 wasm codegen 的 `injex_math` 模块一一对应。
/// 纯 f64 计算，不需要 HostContext，也不触碰线性内存。
fn register_math(linker: &mut Linker<HostState>) -> Result<()> {
    linker.func_wrap("injex_math", "math_sqrt", |x: f64| x.sqrt())?;
    linker.func_wrap("injex_math", "math_pow", |base: f64, exp: f64| base.powf(exp))?;
    linker.func_wrap("injex_math", "math_abs", |x: f64| x.abs())?;
    linker.func_wrap("injex_math", "math_floor", |x: f64| x.floor())?;
    linker.func_wrap("injex_math", "math_ceil", |x: f64| x.ceil())?;
    linker.func_wrap("injex_math", "math_sin", |x: f64| x.sin())?;
    linker.func_wrap("injex_math", "math_cos", |x: f64| x.cos())?;
    linker.func_wrap("injex_math", "math_tan", |x: f64| x.tan())?;
    Ok(())
}

/// 读取字符串槽的原始字节（不校验 UTF-8，拍板 A：字节即有效）。
fn read_str_bytes(caller: &Caller<'_, HostState>, memory: &Memory, slot: i32) -> Result<Vec<u8>, wasmtime::Error> {
    let data = memory.data(caller);
    let base = slot as usize;
    let len_offset = base
        .checked_add(MAX_STR_SLOT)
        .ok_or_else(|| host_err("字符串槽偏移溢出"))?;
    if len_offset + 4 > data.len() {
        return Err(host_err("字符串槽越界"));
    }
    let len = u32::from_le_bytes(data[len_offset..len_offset + 4].try_into().unwrap()) as usize;
    if len > MAX_STR_SLOT || base + len > data.len() {
        return Err(host_err("字符串槽长度非法"));
    }
    Ok(data[base..base + len].to_vec())
}

/// 写一个 wasm Vec 描述符 {data_ptr,len,cap} 到固定结果槽（方案 A）。
fn write_vec_descriptor(
    caller: &mut Caller<'_, HostState>,
    memory: &Memory,
    len: usize,
) -> Result<(), wasmtime::Error> {
    let mut bytes = Vec::with_capacity(12);
    bytes.extend_from_slice(&(STR_VEC_DATA_BASE as u32).to_le_bytes());
    bytes.extend_from_slice(&(len as u32).to_le_bytes());
    bytes.extend_from_slice(&(len as u32).to_le_bytes());
    write_bytes(caller, memory, STR_VEC_RESULT_SLOT as usize, &bytes)
}

/// 把字符串内建结果写入结果槽：string 写内容+长度；标量写 4/8 字节；Vec 写专用结果区。
fn write_str_result(
    caller: &mut Caller<'_, HostState>,
    memory: &Memory,
    result: str_host::StrResult,
) -> Result<(), wasmtime::Error> {
    let slot = STR_RESULT_SLOT;
    match result {
        str_host::StrResult::Str(bytes) => {
            if bytes.len() > MAX_STR_SLOT {
                str_fail(
                    caller,
                    format!("string 结果长度 {} 超过槽上限 {}", bytes.len(), MAX_STR_SLOT),
                )?;
                return Ok(());
            }
            write_string_slot(caller, memory, slot, STR_LEN_OFFSET, &bytes)?;
        }
        str_host::StrResult::I32(v) => {
            write_bytes(caller, memory, slot as usize, &v.to_le_bytes())?;
        }
        str_host::StrResult::I64(v) => {
            write_bytes(caller, memory, slot as usize, &v.to_le_bytes())?;
        }
        str_host::StrResult::F64(v) => {
            write_bytes(caller, memory, slot as usize, &v.to_bits().to_le_bytes())?;
        }
        str_host::StrResult::U8(v) => {
            write_bytes(caller, memory, slot as usize, &(v as i32).to_le_bytes())?;
        }
        str_host::StrResult::VecBytes(bytes) => {
            // wasm 的 Vec 元素统一占 4 字节槽（elem_size(U8)==4），U8 零扩展为 i32。
            let cap = (STR_VEC_DATA_END - STR_VEC_DATA_BASE) as usize / 4;
            if bytes.len() > cap {
                return Err(host_err(format!(
                    "str_bytes 结果 {} 字节超过 Vec 数据区上限 {} 个元素",
                    bytes.len(),
                    cap
                )));
            }
            let mut slots = Vec::with_capacity(bytes.len() * 4);
            for b in &bytes {
                slots.extend_from_slice(&(*b as u32).to_le_bytes());
            }
            write_bytes(caller, memory, STR_VEC_DATA_BASE as usize, &slots)?;
            write_vec_descriptor(caller, memory, bytes.len())?;
        }
        str_host::StrResult::VecStrings(parts) => {
            let data_cap = (STR_VEC_DATA_END - STR_VEC_DATA_BASE) as usize;
            let slot_count = (STR_VEC_STRING_END - STR_VEC_STRING_BASE) as usize / STR_SLOT_SIZE;
            debug_assert_eq!(slot_count, MAX_STR_VEC_SEGMENTS);
            if parts.len() > slot_count || parts.len() * 4 > data_cap {
                return Err(host_err(format!(
                    "str_split 结果 {} 段超过结果区上限（最多 {} 段）",
                    parts.len(),
                    slot_count.min(data_cap / 4)
                )));
            }
            let mut ptrs = Vec::with_capacity(parts.len() * 4);
            for (i, part) in parts.iter().enumerate() {
                let part_slot = STR_VEC_STRING_BASE + (i as i32) * STR_SLOT_SIZE as i32;
                write_string_slot(caller, memory, part_slot, STR_LEN_OFFSET, part)?;
                ptrs.extend_from_slice(&(part_slot as u32).to_le_bytes());
            }
            write_bytes(caller, memory, STR_VEC_DATA_BASE as usize, &ptrs)?;
            write_vec_descriptor(caller, memory, parts.len())?;
        }
    }
    Ok(())
}

/// 字符串内建失败：写可 catch 的 InvalidArgument 错误槽，返回 0（错误由 ERR 槽传递）。
fn str_fail(caller: &mut Caller<'_, HostState>, msg: String) -> Result<i32, wasmtime::Error> {
    write_host_exception(caller, &IxError::InvalidArgument(msg))?;
    Ok(0)
}

/// 运行一次字符串内建并把结果/failure 落到槽。泛型参数由各 func_wrap 闭包组装。
fn run_str_builtin(
    caller: &mut Caller<'_, HostState>,
    result: Result<str_host::StrResult, String>,
) -> Result<i32, wasmtime::Error> {
    let memory = get_memory(caller)?;
    match result {
        Ok(v) => {
            write_str_result(caller, &memory, v)?;
            Ok(0)
        }
        Err(msg) => str_fail(caller, msg),
    }
}

/// 注册字符串内建 import（injex_str 模块），与 wasm codegen 的 import 段一一对应。
/// 15 个标量 callee + 3 个 Vec 返回 callee（方案 A 固定结果区）。
fn register_str(linker: &mut Linker<HostState>) -> Result<()> {
    // str_simple (result, arg) -> i32。
    let simple = |name: &'static str| {
        move |mut caller: Caller<'_, HostState>, _result: i32, arg: i32| -> Result<i32, wasmtime::Error> {
            let computed = match name {
                // string 输入的 callee：arg 是槽指针，需先读字节。
                "strlen" | "str_trim" | "str_escape" | "str_unescape" | "str_bytes"
                | "parse_i32" | "parse_i64" | "parse_f64" => {
                    let memory = get_memory(&mut caller)?;
                    let bytes = read_str_bytes(&caller, &memory, arg)?;
                    str_host::call(name, &[bytes], &[], &[], &[])
                }
                // to_string_i32/u8/bool：arg 是标量值而非槽指针，不读槽。
                "to_string_i32" | "to_string_u8" | "to_string_bool" => {
                    str_host::call(name, &[], &[arg], &[], &[])
                }
                _ => Err(format!("未知的字符串内建 '{}'", name)),
            };
            run_str_builtin(&mut caller, computed)
        }
    };
    linker.func_wrap("injex_str", "strlen", simple("strlen"))?;
    linker.func_wrap("injex_str", "str_trim", simple("str_trim"))?;
    linker.func_wrap("injex_str", "str_escape", simple("str_escape"))?;
    linker.func_wrap("injex_str", "str_unescape", simple("str_unescape"))?;
    linker.func_wrap("injex_str", "str_bytes", simple("str_bytes"))?;
    linker.func_wrap("injex_str", "parse_i32", simple("parse_i32"))?;
    linker.func_wrap("injex_str", "parse_i64", simple("parse_i64"))?;
    linker.func_wrap("injex_str", "parse_f64", simple("parse_f64"))?;
    linker.func_wrap("injex_str", "to_string_i32", simple("to_string_i32"))?;
    linker.func_wrap("injex_str", "to_string_u8", simple("to_string_u8"))?;
    linker.func_wrap("injex_str", "to_string_bool", simple("to_string_bool"))?;

    // str3 (result, a, b) -> i32。
    linker.func_wrap(
        "injex_str", "str_at",
        |mut caller: Caller<'_, HostState>, _result: i32, a: i32, b: i32| -> Result<i32, wasmtime::Error> {
            let memory = get_memory(&mut caller)?;
            let bytes = read_str_bytes(&caller, &memory, a)?;
            let computed = str_host::call("str_at", &[bytes], &[b], &[], &[]);
            run_str_builtin(&mut caller, computed)
        },
    )?;
    linker.func_wrap(
        "injex_str", "str_find",
        |mut caller: Caller<'_, HostState>, _result: i32, a: i32, b: i32| -> Result<i32, wasmtime::Error> {
            let memory = get_memory(&mut caller)?;
            let s = read_str_bytes(&caller, &memory, a)?;
            let sub = read_str_bytes(&caller, &memory, b)?;
            let computed = str_host::call("str_find", &[s, sub], &[], &[], &[]);
            run_str_builtin(&mut caller, computed)
        },
    )?;
    linker.func_wrap(
        "injex_str", "str_split",
        |mut caller: Caller<'_, HostState>, _result: i32, s: i32, sep: i32| -> Result<i32, wasmtime::Error> {
            let memory = get_memory(&mut caller)?;
            let bytes = read_str_bytes(&caller, &memory, s)?;
            let sub = read_str_bytes(&caller, &memory, sep)?;
            let computed = str_host::call("str_split", &[bytes, sub], &[], &[], &[]);
            run_str_builtin(&mut caller, computed)
        },
    )?;

    // str4 (result, s, a, b) -> i32。
    linker.func_wrap(
        "injex_str", "str_slice",
        |mut caller: Caller<'_, HostState>, _result: i32, s: i32, a: i32, b: i32| -> Result<i32, wasmtime::Error> {
            let memory = get_memory(&mut caller)?;
            let bytes = read_str_bytes(&caller, &memory, s)?;
            let computed = str_host::call("str_slice", &[bytes], &[a, b], &[], &[]);
            run_str_builtin(&mut caller, computed)
        },
    )?;

    // str_i64 (result, v:i64) -> i32。
    linker.func_wrap(
        "injex_str", "to_string_i64",
        |mut caller: Caller<'_, HostState>, _result: i32, v: i64| -> Result<i32, wasmtime::Error> {
            let computed = Ok::<_, String>(str_host::StrResult::Str(v.to_string().into_bytes()));
            run_str_builtin(&mut caller, computed)
        },
    )?;

    // str_f64 (result, v:f64) -> i32。
    linker.func_wrap(
        "injex_str", "to_string_f64",
        |mut caller: Caller<'_, HostState>, _result: i32, v: f64| -> Result<i32, wasmtime::Error> {
            let computed = str_host::call("to_string_f64", &[], &[], &[], &[v]);
            run_str_builtin(&mut caller, computed)
        },
    )?;

    // str_from_bytes(result, vec_desc:i32) -> i32；结果写 STR_RESULT_SLOT。
    linker.func_wrap(
        "injex_str", "str_from_bytes",
        |mut caller: Caller<'_, HostState>, _result: i32, desc: i32| -> Result<i32, wasmtime::Error> {
            let bytes = {
                let memory = get_memory(&mut caller)?;
                let data = memory.data(&caller);
                let base = desc as usize;
                if base.checked_add(8).is_none_or(|end| end > data.len()) {
                    return Err(host_err("Vec 描述符越界"));
                }
                let ptr = u32::from_le_bytes(data[base..base + 4].try_into().unwrap()) as usize;
                let len = u32::from_le_bytes(data[base + 4..base + 8].try_into().unwrap()) as usize;
                // wasm Vec<U8> 每元素 4 字节槽，取低 8 位还原字节。
                if ptr.checked_add(len * 4).is_none_or(|end| end > data.len()) {
                    return Err(host_err("Vec 数据区越界"));
                }
                (0..len)
                    .map(|i| {
                        let at = ptr + i * 4;
                        u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as u8
                    })
                    .collect::<Vec<u8>>()
            };
            let computed = str_host::call("str_from_bytes", &[bytes], &[], &[], &[]);
            run_str_builtin(&mut caller, computed)
        },
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use injex_std::PermissionClass;

    #[test]
    fn default_fuel_budget_is_above_throughput_workload() {
        const { assert!(DEFAULT_WASM_FUEL >= 200_000_000) };
    }

    #[test]
    fn parse_permissions_reads_extra() {
        let manifest = "[permissions]\nprocess_read = true\ninject = false\nnetwork = false\nextra = [\"stringx.NetProxy\", \"other.Allow\"]\n";
        let permissions = parse_permissions(manifest).unwrap();
        assert!(permissions.allows(PermissionClass::ProcessRead));
        let p: QualifiedPermission = "stringx.NetProxy".parse().unwrap();
        let q: QualifiedPermission = "other.Allow".parse().unwrap();
        assert!(permissions.contains_extra(&p));
        assert!(permissions.contains_extra(&q));
    }

    #[test]
    fn parse_permissions_rejects_malformed_extra() {
        let manifest = "[permissions]\nextra = [\"stringx.NetProxy.extra\"]\n";
        assert!(parse_permissions(manifest).is_err());
    }

    #[test]
    fn validate_extra_permissions_rejects_undeclared() {
        let manifest = "[permissions]\nextra = [\"stringx.NetProxy\"]\n";
        let permissions = parse_permissions(manifest).unwrap();
        let mut registry = LibraryPermissionRegistry::default();
        assert!(validate_extra_permissions(&permissions, &registry).is_err());

        registry.declare("stringx", "NetProxy").unwrap();
        assert!(validate_extra_permissions(&permissions, &registry).is_ok());
    }
}
