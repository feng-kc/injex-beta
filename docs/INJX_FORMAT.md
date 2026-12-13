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
extra = ["stringx.NetProxy"]   # 可选：库自定义权限，格式 <库名>.<权限名>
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
  - `extra`：库自定义权限字符串数组，元素格式 `<库名>.<权限名>`；默认空，绝不隐式授权。

权限检查由 `injex-runtime` 在调用 host function 时执行；未声明的权限被调用将产生 `PermissionDenied`
运行时错误（消息明确指出缺失的内置权限字段或 `<库名>.<权限名>`，不 panic）。

`--allow` 接受旧名 `process-read` / `inject` / `network`，也接受 `<库名>.<权限名>`；后者写入
`[permissions].extra`。runtime 加载包时从 `lib/*/manifest.toml` 读取库权限声明，只认可库
`[exports].permissions` 中导出的权限；未声明、拼错或未导出的 `extra` 一律拒绝运行。

该格式已在阶段 3 实现、阶段 4 接入权限检查、阶段 5 加入 OS 限制：
`injex build <file> -m pkg [--allow <perm>] [--target-os <OS>]`
生成符合上述结构的包，`injex-runtime` 读取 manifest 与 `code/main.wasm` 执行。
CLI 的旧 `--allow process-read|inject|network` 与 manifest 内置权限一一对应；
`--target-os any|windows|linux|macos` 与 manifest `[target].os` 一一对应。

### 库 manifest 的权限声明（v0.4 阶段 3）

库清单除旧 `.ixlib` 计划的 `[exports].modules` 外，新增权限元数据：

```toml
[package]
name = "stringx"

[exports]
modules = ["proxy"]
permissions = ["NetProxy"]        # 允许使用者申请的子集

[permissions]
process_read = false
inject = false
network = false
defined = ["NetProxy", "Private"] # 库定义的全部权限
```

规则：`exports.permissions` 必须是 `permissions.defined` 的子集；未导出的定义不能被使用者授权。
当前 `.injx` 包可在 `lib/<库名>/manifest.toml` 携带这些声明供 runtime 校验；完整 `.ixlib`
编译、`use` 静态链接与全局缓存仍属后续阶段。

## 运行时内存 ABI（v0.4）

IxIR 中 struct 值与 Vec 值都是“指向堆块的指针”，但两种后端的指针宽度不同，因此字段偏移与描述符大小不同。

### struct 实例

- IR 布局（`StructInfo`）：普通字段 4 字节，`i64` 字段 8 字节对齐；`FieldLoad` / `FieldStore` 携带该布局的字节偏移。
- WASM（`-m pkg`）：直接使用 IR 偏移；实例由 64 KiB bump 分配器分配，`StructCopy` 用 `memory.copy`。
- 原生（`-m elf/exe`）：按 x86_64 ABI 重新布局——指针（`string` / struct / Vec）与 `i64` 字段 8 字节对齐且占 8 字节，
  其余字段 4 字节；实例由 `malloc` 分配，`StructCopy` 用 `memcpy`。字段访问前把 IR 偏移翻译为原生偏移。

### Vec 描述符

逻辑布局为 `{ptr, len, cap}`，`len` / `cap` 均为 `i32` 元素计数。

| 后端 | 偏移 0 | 偏移 4 | 偏移 8 | 偏移 12 | 大小 |
| --- | --- | --- | --- | --- | --- |
| WASM | `ptr: i32` | `len: i32` | `cap: i32` | — | 12 字节 |
| 原生 | `ptr: i64` | `ptr` 高位填充 | `len: i32` | `cap: i32` | 16 字节 |

元素大小：WASM 中 `i64` 为 8 字节，其余为 4 字节；原生中指针与 `i64` 为 8 字节，其余为 4 字节。
`Vec.push` 的扩容路径均为“分配新数据区 → 拷贝旧元素 → 更新描述符 `ptr` / `cap` → 写入新元素 → `len + 1`”。

### 异常错误槽（WASM，v0.4 阶段 1）

WASM 后端不用 `try_table`，而是在线性内存固定地址保存当前异常；codegen 与 `injex-runtime` 共享这些偏移：

| 地址 | 大小 | 含义 |
| --- | --- | --- |
| `300000` | 4 | `flag`：0 表示无待处理异常，1 表示正在传播 |
| `300004` | 4 | `type_id`：异常类的 struct id |
| `300008` | 4 | `value_ptr`：异常实例指针（字段 0 为 `message` 字符串槽指针） |
| `300012` | 4 | `name_ptr`：类型名字符串槽指针 |
| `300016` | 4 | `msg_ptr`：消息字符串槽指针 |
| `300032` | `8 × 异常类数` | 每类一个 u64 匹配位图（自身 + 祖先链） |

宿主 API 出错时，`injex-runtime` 还使用三段 scratch 区构造最小异常实例：
`310000` 为类型名字符串槽、`310128` 为消息字符串槽（均为 128 字节），`310256` 为 4 字节异常实例。
入口函数返回后，runtime 读取 `flag`，非零则按 `name_ptr` / `msg_ptr` 输出
`Uncaught <类型名>: <message>` 并返回退出码 1。
