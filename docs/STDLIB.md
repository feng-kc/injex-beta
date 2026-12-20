# Injex 标准库基线与清单

> 基线 HEAD：`5ea4cdd`（批次 0 建立于 `2abb591`，批次 1–4 增量更新）。
>
> 三态标注：**实现**=代码已落地；**测试**=已有自动化覆盖；**docs**=已有文档说明。
> 状态列：`已有`=三态齐全；`部分`=有实现但缺测试/文档；`挂账`=需拍板，不实施。

## 0. 批次 0 盘点表（基线 + 本轮增量）

| 函数 / 能力 | 实现 | 测试 | docs | 状态 |
| --- | --- | --- | --- | --- |
| `math_sqrt/pow/abs/floor/ceil/sin/cos/tan`（8 个 f64 内建） | ✅ `injex-ir` 签名表 + interp libm + native libm + WASM import | ✅ `math_builtins_smoke.rs`、`maths_lib_smoke.rs`、IR 单测 | ✅ `LANGUAGE.md`、`LIB_DESIGN.md`、本文件 | 已有 |
| `math_min/max/round/sign`（本轮新增） | ✅ `dll.ixlib` 宏模板 + 既有 `math_*` | ✅ `stdlib_pure_smoke.rs` 三端 | ✅ 本文件 | 已有 |
| `strlen/str_at/str_slice/str_find/str_split/str_trim` | ✅ `injex-ir` 签名表 + `str_builtins.rs` + runtime `str_host.rs` | ✅ `string_api_smoke.rs` | ✅ `LANGUAGE.md`、`STRING_API_DESIGN.md` | 已有 |
| `str_substring/concat/contains/upper/lower/replace/join/starts_with/ends_with`（本轮新增） | ✅ `dll.ixlib` 宏模板 + 既有 `str_*`/运算符 | ✅ `stdlib_pure_smoke.rs` 三端 | ✅ 本文件 | 已有 |
| `parse_i32/parse_i64/parse_f64/str_escape/str_unescape/str_bytes/str_from_bytes` | ✅ 编译器内建 + runtime `str_host.rs` | ✅ `string_api_smoke.rs` | ✅ `STRING_API_DESIGN.md` | 已有 |
| `to_string_i32/i64/u8/f64/bool`、`int_to_string/int_parse/int_abs`（本轮新增包装） | ✅ IR 分派 + 三后端格式化 + `dll.ixlib` 宏 | ✅ `string_api_smoke.rs`、`f64_smoke.rs`、`stdlib_pure_smoke.rs` | ✅ `LANGUAGE.md`、`STRING_API_DESIGN.md`、本文件 | 已有 |
| `u8_to_i32` / `i32_to_u8` | ✅ IR `Cast` + 三后端 | ✅ `string_api_smoke.rs`、源码库 smoke | ✅ `LANGUAGE.md` | 已有 |
| Vec 内建 `len/get/push/set` | ✅ parser 脱糖 + IR + 三后端 | ✅ `nested_vec_chain_smoke.rs`、`vec_get_oob_smoke.rs` | ✅ `LANGUAGE.md`、`VEC_WASM_ABI_DESIGN.md` | 已有 |
| `vec_reverse_i32/contains_i32/index_of_i32`（本轮新增） | ✅ `dll.ixlib` 宏模板 + 既有 Vec 方法 | ✅ `stdlib_vec_smoke.rs` 三端 | ✅ 本文件 | 已有 |
| `format_0/1/2/3` + `fmt_*` + `fmt_hook`（本轮新增） | ✅ `dll.ixlib` 宏模板 + 既有 `__fmt__` | ✅ `stdlib_format_smoke.rs` 三端 | ✅ 本文件 | 已有 |
| `caller()` | ✅ IR 静态注入调用者名 | ✅ `caller_smoke.rs` | ✅ `STRING_API_DESIGN.md` | 已有 |
| `symbiosis` 宿主 API（`host/inject/net/mem`） | ✅ `injex-std` + interp + runtime 注册 | ✅ `builtin_use_smoke.rs`、`injex-std` 单测、fixtures | ✅ `SYMBIOSIS.md`、`SECURITY.md` | 已有 |
| 源码库宏：`sort/simpletable/plans/stream/protocol` | ✅ `tests/libsrc/*.ix` 纯宏 | ✅ `first_batch_libs_smoke.rs` 三端 | ✅ `examples/11_first_batch_libs.ix` | 已有 |
| 源码库宏：`csv/html/ini/json/properties/toml/yaml` | ✅ `tests/libsrc/*.ix` 纯宏 | ✅ 对应 `*_source_lib_smoke.rs` | ✅ `LIB_DESIGN.md`、`docs/` | 已有 |
| `Vec map/filter/reduce`（函数值版） | ❌ | ❌ | ✅ 本文件登记 | 挂账：无函数值传参 |
| 泛型版 `Vec<T>` 容器工具 | ❌ | ❌ | ✅ 本文件登记 | 挂账：需泛型 |
| `.ixlib` manifest 子模块声明 / 库内函数体 | ❌ | ❌ | ✅ 本文件登记 | 挂账：格式 v2 + ABI |

## 1. `.ixlib` 机制登记（沿用既有等价机制，不重复造）

- **语法**：顶层 `import "<lib>";`（parser `parse_import`），调用形如 `lib::macro!(...)`；`use` 已被确定性拒绝。
- **打包**：`injex build --lib <src.ix> -o <name>.ixlib`；manifest 由 `make_library_manifest_full` 生成，宏表以 token 流编解码。
- **装载**：`parse_source_with_libs` 统一处理内置模块、源码库、缓存自愈、`.ixlib`、宏注入与跨库符号校验；
  `--lib-path` 优先级高于当前目录与 `~/.injex/cache`。
- **三端**：`run`、`build -m elf/exe/macho`、`build -m pkg` 都在 lowering 前完成库装载与宏展开；
  `.injx` 产物不内嵌 `.ixlib` 代码，运行时只读取 manifest 中的权限声明。
- **最小根库**：`tests/libsrc/dll.ix` 构建为 `dll.ixlib`，以宏名前缀区分 `math_/str_/int_/vec_` 子模块族；
  `examples/12_stdlib_root.ix` 消费根库，`stdlib_root_lib_smoke.rs` / `stdlib_pure_smoke.rs` /
  `stdlib_vec_smoke.rs` / `stdlib_format_smoke.rs` 做三端对拍。
- **登记为挂账（不实施）**：
  1. `.ixlib` manifest 的 `[exports].modules` 目前恒为空且未被读取；要真正“根库声明子模块”需改 `.ixlib` 格式（版本 0.1→0.2）+ 装载侧元数据，属新格式面。
  2. `.ixlib` 当前只存宏 token 流，不含可执行函数体；跨库函数体内嵌 `.injx` 需 IR/WASM 段与 ABI 拍板。
  3. 循环依赖、版本号、作用域控制按任务书明确不做；循环依赖沿用现有装载期报错，不新增语法。

## 2. 函数清单（签名 · 语义 · 三端口径 · 子模块）

### 2.1 math（子模块前缀 `math_`）

| 签名 | 语义 | 三端口径 |
| --- | --- | --- |
| `dll::math_abs!(x: f64) -> f64` | 绝对值 | 包装 `math_abs`；libm/宿主同式，固定 6 位打印 |
| `dll::math_sqrt!(x) -> f64` | 平方根 | 包装 `math_sqrt` |
| `dll::math_pow!(a, b) -> f64` | `a^b` | 包装 `math_pow` |
| `dll::math_floor!(x) -> f64` | 向下取整 | 包装 `math_floor` |
| `dll::math_ceil!(x) -> f64` | 向上取整 | 包装 `math_ceil` |
| `dll::math_min!(a, b, out: f64)` | 较小值写入 `out` | 展开为 `if` 语句，三端同构 |
| `dll::math_max!(a, b, out: f64)` | 较大值写入 `out` | 同上 |
| `dll::math_round!(x, out: f64)` | 四舍五入（`x>=0` 用 floor+0.5，负用 ceil−0.5） | 仅 f64；不涉及新内建 |
| `dll::math_sign!(x, out: f64)` | `1.0 / -1.0 / 0.0` | 仅 f64；不涉及新内建 |

### 2.2 string（子模块前缀 `str_`）

| 签名 | 语义 | 三端口径 |
| --- | --- | --- |
| `dll::str_len!(s) -> i32` | 字节长度 | 包装 `strlen` |
| `dll::str_substring!(s, start, len) -> string` | 字节区间 `[start, start+len)` | 包装 `str_slice`；越界/倒序抛可 catch `InvalidArgument` |
| `dll::str_concat!(a, b) -> string` | 字符串拼接 | 展开为 `a + b`；混合类型 IR 中文诊断 |
| `dll::str_trim!(s) -> string` | 去首尾空白 | 包装 `str_trim` |
| `dll::str_upper!(s, out: string)` | ASCII `a-z` → `A-Z` | `str_bytes` + `u8_to_i32/i32_to_u8` + `str_from_bytes`，三端逐字节一致 |
| `dll::str_lower!(s, out: string)` | ASCII `A-Z` → `a-z` | 同上 |
| `dll::str_contains!(s, sub) -> bool` | 子串存在 | `str_find(...) != -1` |
| `dll::str_replace!(s, from, to, out: string)` | 全部替换 `from` | 逐字节模板；空 `from` 抛 `InvalidArgument` |
| `dll::str_split!(s, sep) -> Vec<string>` | 按字节分隔符切分 | 包装 `str_split` |
| `dll::str_join!(parts: Vec<string>, sep, out: string)` | 用 `sep` 连接 | 纯 `Vec.get` + `+` 模板 |
| `dll::str_starts_with!(s, prefix) -> bool` | 前缀判断 | `str_find(...) == 0` |
| `dll::str_ends_with!(s, suffix) -> bool` | 后缀判断 | `str_find(...) == strlen(s)-strlen(suffix)` |

### 2.3 int（子模块前缀 `int_`）

| 签名 | 语义 | 三端口径 |
| --- | --- | --- |
| `dll::int_to_string!(x) -> string` | 内建类型字符串化 | 包装 `to_string`；f64 固定 6 位 |
| `dll::int_parse!(s) -> i32` | 解析 i32 | `parse_i32` 别名；非数字抛 `InvalidArgument` |
| `dll::int_parse_i32/i64/f64!(s)` | 解析对应类型 | 同上；失败语义沿用现有 `InvalidArgument` |
| `dll::int_abs!(x: i32, out: i32)` | 绝对值 | `i32::MIN` 抛 `InvalidArgument`，不静默回绕 |

### 2.4 vec（子模块前缀 `vec_`，i32 特化）

| 签名 | 语义 | 三端口径 |
| --- | --- | --- |
| `dll::vec_reverse_i32!(v: Vec<i32>)` | 原地逆序 | `Vec.get/set` 循环模板，三端同构 |
| `dll::vec_contains_i32!(v, x, out: bool)` | 存在判断 | 同上 |
| `dll::vec_index_of_i32!(v, x, out: i32)` | 首个下标，未命中 `-1` | 同上 |

> `map/filter/reduce` 的函数值版本需函数值传参；当前未落地，挂账。
> 既有 `stream.ixlib` 的固定模板宏（显式输出变量 + `$body`）继续可用，不重复造。

### 2.5 format（子模块前缀 `format_`/`fmt_`）

| 签名 | 语义 | 三端口径 |
| --- | --- | --- |
| `dll::format_0!(fmt, out: string)` | 无占位符 | 直接赋值 |
| `dll::format_1!(fmt, a, out)` | 替换第 1 个 `{}` | 逐字节模板，只替换首个占位符 |
| `dll::format_2!(fmt, a, b, out)` | 依次替换前 2 个 `{}` | 两遍模板 |
| `dll::format_3!(fmt, a, b, c, out)` | 依次替换前 3 个 `{}` | 三遍模板 |
| `dll::fmt_i32/i64/u8/f64/bool!(x) -> string` | 内建值转字符串 | 包装 `to_string` |
| `dll::fmt_hook!(v) -> string` | 自定义类型字符串化 | 直接调用既有 `v.__fmt__()`，不新开钩子 |

> 不修改 `print` 语法；先 `format_N!` 得到 string，再 `print(out)`。
> 超过 3 个占位符按任务书最小版口径挂账，不在此批扩张。

### 2.6 既有内建（编译器提供，无 `.ixlib` 子模块）

| 函数族 | 签名概览 | 语义与三端口径 |
| --- | --- | --- |
| `caller()` | `() -> string` | 编译期静态注入直接调用者名，三端一致 |
| `u8_to_i32/i32_to_u8` | `(u8)->i32` / `(i32)->u8` | 显式位宽转换；后者越界报错 |
| `math_*` 8 项 | `(f64[,f64]) -> f64` | libm / interpreter / wasm import 三端同式；详见 `LANGUAGE.md` |
| `strlen/str_at/str_slice/str_find/str_split/str_trim` / `parse_*` / `str_escape/str_unescape/str_bytes/str_from_bytes` | 见 `LANGUAGE.md`/`STRING_API_DESIGN.md` | 字节语义；越界/解析失败/非法转义抛可 catch `InvalidArgument` |
| `to_string_*` | `(i32/i64/u8/f64/bool)->string` | f64 固定 6 位；三端逐字节一致 |
| Vec `len/get/push/set` | 方法形式 | 越界抛 `InvalidArgument`；三端一致 |
| symbiosis `host/inject/net/mem` | 见 `SYMBIOSIS.md` | 权限受 `PermissionSet` 控制，三端语义见文档 |

## 3. 三端对拍索引

| 测试 | 覆盖 |
| --- | --- |
| `stdlib_root_lib_smoke.rs` | `dll.ixlib` 根库经 `--lib-path` 在解释/native/pkg 三端装载 |
| `stdlib_pure_smoke.rs` | math/string/intutil 纯函数正例 27 项 + 三类边界负例 |
| `stdlib_vec_smoke.rs` | Vec `reverse/contains/index_of` 三端 |
| `stdlib_format_smoke.rs` | `format_0/1/2/3` + `__fmt__` 钩子三端 |
| `math_builtins_smoke.rs` / `string_api_smoke.rs` / `fmt_smoke.rs` | 既有内建三端基线回归 |

## 4. 挂账清单（等用户拍板）

1. `.ixlib` 格式 v2：`[exports].modules` 真实子模块声明 + 库内可执行函数体 / ABI。
2. 函数值/闭包传参：`Vec map/filter/reduce` 的函数式版本（红线下未实施）。
3. 泛型 `Vec<T>` 容器工具。
4. `format!` 超过 3 个占位符的通用版；`print` 格式串语法增强。
5. 循环依赖、版本号、作用域控制（任务书明确本轮不做）。
