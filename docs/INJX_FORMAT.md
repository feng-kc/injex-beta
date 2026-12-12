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
  - `process_read`：允许调用 `symbiosis::host::list()` 等进程枚举 API。
  - `inject`：允许调用 `symbiosis::host::attach(pid)` 与 `symbiosis::mem::read(addr)`。
  - `network`：预留网络访问权限。

权限检查由 `injex-runtime` 在调用 host function 时执行；未声明的权限被调用将产生运行时错误。

该格式已在阶段 3 实现：`injex build <file> -m pkg` 生成符合上述结构的包，`injex-runtime` 读取 manifest 与 `code/main.wasm` 执行。当前 `[permissions]` 段已写入（默认全 false），权限检查将在阶段 4 引入 symbiosis 模块时接入运行时。
