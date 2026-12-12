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

[target]               # 可选：目标系统限制，缺省为 any（不限制）
os = "windows"         # any | windows | linux | macos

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
- `[target].os`：包的目标系统限制，可选值 `any`（默认，不限制）/ `windows` / `linux` / `macos`
  （接受别名 `win`、`darwin`、`osx` 等，大小写不敏感）。`injex-runtime` 在实例化 wasm 之前比对当前系统，
  不匹配则报错并拒绝运行，错误形如 `该包仅限 windows 系统运行，当前系统为 linux`。
  由 `injex build -m pkg --target-os <OS>` 写入（仅 `-m pkg` 有效）。
- `[permissions]`：声明式权限，全部默认 `false`。
  - `process_read`：`host::list()` / `host::attach(pid)` / `mem::read(handle,addr,len)`。
  - `inject`：`host::spawn(path)` / `inject::library(handle,path)` / `mem::write(handle,addr,data)`。
  - `network`：`net::request(url) -> string`（仅 `http://`）。

权限检查由 `injex-runtime` 在调用 host function 时执行；未声明的权限被调用将产生 `PermissionDenied`
运行时错误（消息明确指出缺失的 permission 字段，不 panic）。

该格式已在阶段 3 实现、阶段 4 接入权限检查、阶段 5 加入 OS 限制：
`injex build <file> -m pkg [--allow <perm>] [--target-os <OS>]`
生成符合上述结构的包，`injex-runtime` 读取 manifest 与 `code/main.wasm` 执行。
CLI 的 `--allow process-read|inject|network` 与 manifest 权限一一对应；
`--target-os any|windows|linux|macos` 与 manifest `[target].os` 一一对应。
