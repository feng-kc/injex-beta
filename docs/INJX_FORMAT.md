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
当前 `.injx` 包可在 `lib/<库名>/manifest.toml` 携带这些声明供 runtime 校验。

## Foreign libraries：`.ixlib` 格式（库系统节 2）

`.ixlib` 是 Injex 库包的编译产物容器（内部不含 wasm，宏以原始 token 流保存）。它同样是 ZIP 容器，
由 `injex-codegen::ixlib` 生成与读取（`build_library` / `read_library`）。目录结构：

```
mylib.ixlib
├── manifest.toml      # 库元数据 + 宏模型 + 限定名导出表 + 宏表 hash + 权限
├── macros.bin         # 导出宏的原始 token 流（非 AST / IR，不含类型信息）
└── sources.toml       # FileId -> 库源文件路径，供“调用点 + 库内规则位置”双定位
```

### manifest.toml

```toml
[injex]
version = "0.1"              # .ixlib 格式版本（IXLIB_FORMAT_VERSION）
macro_model = "full"         # none / restricted / full

[package]
name = "mylib"               # 库名，同时是宏名与导出符号的限定前缀
authors = []

[exports]
modules = []
macros = ["mylib::empty_vec"]  # 导出宏的限定名（库名::宏名）
symbols = ["mylib::helper"]    # 其它导出符号的限定名
permissions = []

[macros]
codec = 1                    # macros.bin 编码版本
count = 1
hash = "0123456789abcdef"    # 宏表 + 导出表的确定性摘要（FNV-1a 64，16 位小写 hex）

[sources]
files = ["src/lib.ix", "src/util.ix"]  # 索引即 FileId

[permissions]
process_read = false
inject = false
network = false
defined = []

[target]
os = "any"
```

约束：`macro_model = none` 时 `macros.bin` 必须为空且消费者忽略宏段；宏名与 `symbols` 必须带
`库名::` 前缀；`exports.permissions` 仍须是 `permissions.defined` 的子集（由 `LibraryPermissions::parse`
校验）。`[macros].hash` 覆盖 `macros.bin` 全部字节与 `exports.symbols`，库宏变更会使所有消费者缓存失效
（节 5 据此做增量失效）；读取时若 hash 不匹配则拒绝加载。

### macros.bin 编码（小端，codec 1）

以 8 字节 magic `IXMACRO1` 开头，随后是 `u32` codec 版本、`u32` 宏数量。每个宏依次写入：
名称字符串、`SrcPos`（`u32 file_id` + `u32 line` + `u32 column`）、规则数量；每条规则写入
`SrcPos`（规则位置）、pattern token 数 + token 序列、template token 数 + token 序列。

- 字符串：`u32` 字节长度 + UTF-8 字节。
- token：`u8` `TokenKind::code()`（见 `injex-lexer`，稳定编码 1..=58），后接 payload：
  `Ident`/`Str` 为字符串，`Int`/`IntI64` 为 `i64`，`IntU8` 为 `u8`，其余无 payload；
  最后写 token 的 `line`/`column`（各 `u32`）。
- 所有多字节整数为小端，与运行时线性内存字节序一致。

**强制约束（ISSUE-4）**：`macros.bin` 只保存原始 token 流，绝不为展开产物存储类型信息；宏只能在消费者
侧调用点展开，库侧不得预展开（半展开产物无自描述类型，元素类型必须由消费者上下文推断）。

### 实现边界（库系统节 2）

本节（文件格式层）只定义物理容器与序列化：不装载 `use`、不在库侧展开宏、不实现链接。
`read_library` 供节 3/4 装载宏表使用；全局缓存的布局与失效由下方「全局 `.ixlib` 缓存（节 5）」定义。
最小可执行验收锚点 `tests/lib_macro_export.ix` 已在节 3/4 启用。

## 全局 `.ixlib` 缓存（库系统节 5）

布局：`~/.injex/cache/<name>-<version>/{<name>.ixlib, record.toml}`。`<version>` 取 `.ixlib`
格式版本 `0.1`，跨编译器补丁稳定；编译器升级由记录字段判定失效并原地覆盖。

`record.toml`（手写 TOML，字符串需转义 `\` 与 `"`；`built_at` 为裸数字）：

```toml
[cache]
lib_name = "mylib"
lib_version = "0.1"
source_path = "C:/work/mylib.ix"
source_hash = "0123456789abcdef"   # 源码 FNV-1a 64，16 位小写 hex
built_at = 1700000000              # Unix 秒
injex_version = "0.1.0"            # 构建该缓存的编译器版本
ixlib_format_version = "0.1"
```

- **失效判定**：读取源码并重算 `source_hash` 比对；编译器版本或格式版本不符、库名 / 版本段不符、
  `.ixlib` 读失败或 hash 与包内宏表不一致，均判失效。机制上采用内容 hash 而非 mtime，避免同秒修改漏判。
- **容错**：任何读取异常一律当未命中并静默跳过；仅当记录仍带可行 `source_path` 时，CLI 在无
  `--lib-path` / 当前目录候选的前提下从该源重建覆盖。缓存失败不改写出错，只告警或忽略。
- **原子性**：`.ixlib` 与 `record.toml` 各自写 `*.tmp-<pid>-<n>` 后 `rename` 替换；先替换 `.ixlib`，
  最后替换 `record.toml`（提交点）。读取端只认最终文件名。
- **优先级**：`--lib-path` > 当前源文件目录 > 全局缓存；缓存只提供候选，不改变节 3 的搜索语义。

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
| `300032` | `8 × struct 数`（≤ 512） | 每个 struct 一个 u64 匹配位图，按 struct id 索引行；异常类的位位置是**异常类序号**（自身 + 祖先链），非异常类为 0。struct 数 > 64 编译期拒绝 |

宿主 API 出错时，`injex-runtime` 还使用三段 scratch 区构造最小异常实例：
`310000` 为类型名字符串槽、`310256` 为消息字符串槽（均为 256 字节），`310512` 起为 4 字节异常实例。
入口函数返回后，runtime 读取 `flag`，非零则按 `name_ptr` / `msg_ptr` 输出
`Uncaught <类型名>: <message>` 并返回退出码 1。
