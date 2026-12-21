# Injex 标准库基线与清单

> 基线 HEAD：`4fd8583`（标准库批次 0–4 完成），本轮完成 libs 分类收敛。
>
> 三态标注：**实现**=代码已落地；**测试**=已有自动化覆盖；**docs**=已有文档说明。
> 状态列：`已有`=三态齐全；`挂账`=需拍板，不实施。

## 0. 盘点表

| 函数 / 能力 | 库路径 | 实现 | 测试 | docs | 状态 |
| --- | --- | --- | --- | --- | --- |
| `math_*` 8 项内建 | 编译器内建 | ✅ | ✅ `math_builtins_smoke.rs` | ✅ `LANGUAGE.md` | 已有 |
| `math abs/min/max/pow/sqrt/floor/ceil/round/sign` | `libs/macro/math.ix` | ✅ | ✅ `stdlib_zero_config_smoke.rs` | ✅ 本文件 | 已有 |
| `str len/substring/concat/trim/contains/replace/join/starts_with/ends_with/find/split` | `libs/macro/str.ix` | ✅ | ✅ `stdlib_zero_config_smoke.rs` | ✅ 本文件 | 已有 |
| `text upper/lower` | `libs/macro/text.ix` | ✅ | ✅ `stdlib_zero_config_smoke.rs` | ✅ 本文件 | 已有 |
| `intutil to_string/parse/parse_i32/i64/f64/abs` | `libs/macro/intutil.ix` | ✅ | ✅ `stdlib_zero_config_smoke.rs` | ✅ 本文件 | 已有 |
| `vec reverse_i32/contains_i32/index_of_i32` | `libs/macro/vec.ix` | ✅ | ✅ `stdlib_zero_config_smoke.rs` | ✅ 本文件 | 已有 |
| `fmt format_0/1/2/3/fmt_*/fmt_hook` | `libs/macro/fmt.ix` | ✅ | ✅ `stdlib_zero_config_smoke.rs` | ✅ 本文件 | 已有 |
| 既有纯宏 `sort/simpletable/plans/stream/protocol` | `libs/macro/*.ix` | ✅ | ✅ `first_batch_libs_smoke.rs` | ✅ 本文件 | 已有 |
| `strlen/str_at/str_slice/str_find/str_split/str_trim`、`parse_*`、`to_string_*`、`u8_to_i32/i32_to_u8` | 编译器内建 | ✅ | ✅ `string_api_smoke.rs` | ✅ `LANGUAGE.md`、`STRING_API_DESIGN.md` | 已有 |
| Vec 内建 `len/get/push/set` | 编译器内建 | ✅ | ✅ `nested_vec_chain_smoke.rs` | ✅ `LANGUAGE.md` | 已有 |
| `caller()` / symbiosis 宿主 API | 编译器内建 / `injex-std` | ✅ | ✅ 对应 smoke | ✅ `SYMBIOSIS.md` | 已有 |
| 真函数源码库 `csv/html/ini/json/properties/toml/yaml/mylib/sourcecalc` | `tests/libsrc/*.ix` | ✅ | ✅ 对应 smoke | ✅ `LIB_DESIGN.md` | 已有 |
| 函数值版 `Vec map/filter/reduce` | — | ❌ | ❌ | ✅ 本文件登记 | 挂账：无函数值传参 |
| 泛型 `Vec<T>` 容器工具 | — | ❌ | ❌ | ✅ 本文件登记 | 挂账：需泛型 |
| `.ixlib` 子模块元数据 / 库内函数体 | — | ❌ | ❌ | ✅ 本文件登记 | 挂账：格式 v2 + ABI |
| `ext/windows/winapi` 单后端承诺库 | `libs/ext/windows/winapi.ix` | ✅ | ✅ `winapi_smoke.rs` | ✅ `EXT_LIBRARIES.md` | 已有 |
| 推出 dll 相关 API | — | ❌ | ❌ | ✅ 本文件登记 | 后续方向，本轮不新增 API 面 |

## 1. `.ixlib` 机制登记

- **语法**：顶层 `import "<lib>";`；分层库名用 `macro/<name>`，调用形如 `<leaf>::macro!(...)`。
  `string` 是类型关键字，字符串宏库文件为 `str.ix`，命名空间为 `str::`。
- **打包**：`injex build --lib libs/macro/<name>.ix -o <dir>/macro/<name>.ixlib`。
- **搜索顺序**：`--lib-path` > 工作目录 > 二进制相对 `libs/` > 全局缓存。缓存目录仍用叶子名，避免路径层级污染。
- **未命中诊断**：IR 阶段中文错误，列出实际搜索路径，只写事实：
  `库 'macro/math' 未找到；已搜索以下路径：...`。
- **三端**：`run`、`build -m elf/exe/macho`、`build -m pkg` 均在 lowering 前装载库并展开宏。
- **发布包**：release 产物把 `libs/**/*.ix` 预构建为 `pkg/libs/**/*.ixlib`（含 `macro/` 与 `ext/`），解压后零配置 import 三端可用。
- **挂账**：manifest 子模块声明、库内可执行函数体、循环依赖、版本号、作用域控制；dll 相关 API 仅登记为后续方向。

### 搜索顺序表

| 优先级 | 搜索根 | 示例候选（import `macro/math`） |
| --- | --- | --- |
| 1 | `--lib-path` 各目录 | `<lib-path>/macro/math.ixlib` |
| 2 | 工作目录 | `<cwd>/macro/math.ixlib` |
| 3 | 二进制相对 `libs/` | `<exe dir>/libs/macro/math.ixlib` |
| 4 | 全局缓存（叶子名） | `~/.injex/cache/math-<version>/math.ixlib` |

## 2. 函数清单（签名 · 语义 · 三端口径 · 库路径）

### 2.1 `libs/macro/math.ix`

| 签名 | 语义 | 三端口径 | 库路径 |
| --- | --- | --- | --- |
| `math::abs!(x: f64) -> f64` | 绝对值 | 包装 `math_abs` | `libs/macro/math.ix` |
| `math::sqrt!(x) -> f64` | 平方根 | 包装 `math_sqrt` | 同上 |
| `math::pow!(a, b) -> f64` | `a^b` | 包装 `math_pow` | 同上 |
| `math::floor!/ceil!(x) -> f64` | 取整 | 包装内建 | 同上 |
| `math::sin!/cos!/tan!(x) -> f64` | 三角函数 | 包装内建 | 同上 |
| `math::min!/max!(a, b, out: f64)` | 极值写入 `out` | 展开为 `if` 语句 | 同上 |
| `math::round!(x, out: f64)` | 四舍五入 | 正数 floor+0.5，负数 ceil−0.5 | 同上 |
| `math::sign!(x, out: f64)` | `1.0/-1.0/0.0` | 纯语句模板 | 同上 |

### 2.2 `libs/macro/str.ix` 与 `libs/macro/text.ix`

| 签名 | 语义 | 三端口径 | 库路径 |
| --- | --- | --- | --- |
| `str::len!(s) -> i32` | 字节长度 | `strlen` | `libs/macro/str.ix` |
| `str::substring!(s, start, len) -> string` | `[start, start+len)` | `str_slice`；越界 `InvalidArgument` | 同上 |
| `str::concat!(a, b) -> string` | 拼接 | `a + b` | 同上 |
| `str::trim!/find!/split!(...)` | 去空白/查找/切分 | 包装内建 | 同上 |
| `str::contains!(s, sub) -> bool` | 子串存在 | `str_find != -1` | 同上 |
| `str::replace!(s, from, to, out)` | 全部替换 | 空 `from` 抛 `InvalidArgument` | 同上 |
| `str::join!(parts, sep, out)` | 连接 | `Vec.get` + `+` | 同上 |
| `str::starts_with!/ends_with!(...)` | 前后缀判断 | `str_find` + `strlen` | 同上 |
| `text::upper!/lower!(s, out)` | ASCII 大小写 | `str_bytes` + `u8` 模板 | `libs/macro/text.ix` |

### 2.3 `libs/macro/intutil.ix`

| 签名 | 语义 | 三端口径 | 库路径 |
| --- | --- | --- | --- |
| `intutil::to_string!(x) -> string` | 内建值字符串化 | 包装 `to_string` | `libs/macro/intutil.ix` |
| `intutil::parse!/parse_i32!/parse_i64!/parse_f64!(s)` | 数值解析 | 失败沿用 `InvalidArgument` | 同上 |
| `intutil::abs!(x: i32, out)` | 绝对值 | `i32::MIN` 抛 `InvalidArgument` | 同上 |

### 2.4 `libs/macro/vec.ix`

| 签名 | 语义 | 三端口径 | 库路径 |
| --- | --- | --- | --- |
| `vec::reverse_i32!(v)` | 原地逆序 | `Vec.get/set` 模板 | `libs/macro/vec.ix` |
| `vec::contains_i32!(v, x, out: bool)` | 存在判断 | 同上 | 同上 |
| `vec::index_of_i32!(v, x, out: i32)` | 首个下标，未命中 `-1` | 同上 | 同上 |

### 2.5 `libs/macro/fmt.ix`

| 签名 | 语义 | 三端口径 | 库路径 |
| --- | --- | --- | --- |
| `fmt::format_0/1/2/3!(...)` | `{}` 占位符最小版 | 逐字节模板，最多 3 个值 | `libs/macro/fmt.ix` |
| `fmt::fmt_i32/i64/u8/f64/bool!(x)` | 内建值转字符串 | 包装 `to_string` | 同上 |
| `fmt::fmt_hook!(v)` | 自定义类型字符串化 | 调用既有 `v.__fmt__()` | 同上 |

### 2.6 既有纯宏库

| 库 | 调用例 | 库路径 |
| --- | --- | --- |
| `sort` | `sort::bubble_i32!(v)` | `libs/macro/sort.ix` |
| `simpletable` | `simpletable::new!()` | `libs/macro/simpletable.ix` |
| `plans` | `plans::add!(p, "x")` | `libs/macro/plans.ix` |
| `stream` | `stream::map_i32!(src, out, x, x*2)` | `libs/macro/stream.ix` |
| `protocol` | `protocol::pack_i32!(7)` | `libs/macro/protocol.ix` |

## 3. 三端对拍索引

| 测试 | 覆盖 |
| --- | --- |
| `stdlib_zero_config_smoke.rs` | 零配置 `libs/macro` 搜索 + 六类纯宏库三端对拍 |
| `first_batch_libs_smoke.rs` | `macro/sort` 等 5 个既有纯宏库三端对拍 |
| `maths_lib_smoke.rs` | `macro/math` 包装内建三端对拍 |
| `math_builtins_smoke.rs`、`string_api_smoke.rs`、`fmt_smoke.rs` | 编译器内建三端基线 |
| release workflow `Verify zero-config libs` | 解压后不同工作目录零配置 import 三端运行 |

## 4. 挂账清单（等用户拍板）

1. `.ixlib` 格式 v2：真实子模块声明与库内可执行函数体/ABI。
2. 函数值/闭包传参：函数式 `Vec map/filter/reduce`。
3. 泛型 `Vec<T>` 容器工具。
4. 通用 `format!` 超过 3 个占位符与 `print` 格式串语法。
5. 循环依赖、版本号、作用域控制（任务书明确本轮不做）。
6. 推出 dll 相关 API：先以本轮 `--lib` 打包 / `--lib-path` / `import` / `lib::macro!` 文档打磨到位为准备，本轮不新增 API 面。
