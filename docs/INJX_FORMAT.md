# `.injx` 包格式规范

`.injx` 是 Injex 的跨平台打包文件格式，本质是一个 ZIP 容器。

## 目录结构

```
app.injx
├── manifest.toml       # 包元数据与权限声明
├── code/
│   └── main.wasm       # wasm32-wasi 字节码入口
└── lib/                # 预留：依赖库
```

## manifest.toml

```toml
[injex]
version = "0.1"
entry = "main"

[package]
name = "my-app"
authors = ["you"]

[permissions]          # 声明式权限，默认全部 false
process_read = false
inject = false
network = false
```

### 字段说明

- `[injex].version`：manifest 格式版本，当前为 `0.1`。
- `[injex].entry`：入口模块名，当前固定为 `main`。
- `[package].name`：包名。
- `[package].authors`：作者列表。
- `[permissions]`：声明式权限，全部默认 `false`。
  - `process_read`：`host::list()` / `host::attach(pid)` / `mem::read(handle,addr,len)`。
  - `inject`：`mem::write` / `inject::library`（本阶段为权限检查通过但返回 `NotImplemented` 的占位）。
  - `network`：`net::request`（同上，占位）。

权限检查由 `injex-runtime` 在调用 host function 时执行；未声明的权限被调用将产生 `PermissionDenied`
运行时错误（消息明确指出缺失的 permission 字段，不 panic）。

该格式已在阶段 3 实现、阶段 4 接入权限检查：`injex build <file> -m pkg [--allow <perm>]`
生成符合上述结构的包，`injex-runtime` 读取 manifest 与 `code/main.wasm` 执行。
CLI 的 `--allow process-read|inject|network` 与 manifest 权限一一对应。
