# Injex 标准库基线与清单

> 基线 HEAD：`2abb591`。本文件按“标准库挂机任务书”批次 0 建立盘点表；后续批次只在此表上增量更新。
>
> 三态标注：**实现**=代码已落地；**测试**=已有自动化覆盖；**docs**=已有文档说明。
> 状态列：`已有`=三态齐全；`部分`=有实现但缺测试/文档；`挂账`=本轮不做，需拍板。

## 0. 批次 0 盘点表（基线）

| 函数 / 能力 | 实现 | 测试 | docs | 状态 |
| --- | --- | --- | --- | --- |
| `math_sqrt/pow/abs/floor/ceil/sin/cos/tan`（8 个 f64 内建） | ✅ `injex-ir` 签名表 + interp libm + native libm + WASM import | ✅ `math_builtins_smoke.rs`、`maths_lib_smoke.rs`、IR 单测 | ✅ `LANGUAGE.md`、`LIB_DESIGN.md` | 已有 |
| `strlen/str_at/str_slice/str_find/str_split/str_trim` | ✅ `injex-ir` 签名表 + `str_builtins.rs` + runtime `str_host.rs` | ✅ `string_api_smoke.rs` | ✅ `LANGUAGE.md`、`STRING_API_DESIGN.md` | 已有 |
| `parse_i32/parse_i64/parse_f64/str_escape/str_unescape/str_bytes/str_from_bytes` | ✅ 同上 | ✅ `string_api_smoke.rs` | ✅ `STRING_API_DESIGN.md` | 已有 |
| `caller()` | ✅ IR 静态注入调用者名 | ✅ `caller_smoke.rs` | ✅ `STRING_API_DESIGN.md` | 已有 |
| `to_string_i32/i64/u8/f64/bool`（源码统一 `to_string`） | ✅ IR 分派 + 三后端格式化 | ✅ `string_api_smoke.rs`、`f64_smoke.rs` | ✅ `LANGUAGE.md`、`STRING_API_DESIGN.md` | 已有 |
| `u8_to_i32` / `i32_to_u8` | ✅ IR `Cast` + 三后端 | ✅ `string_api_smoke.rs`、源码库 smoke | ✅ `LANGUAGE.md` | 已有 |
| Vec 内建 `len/get/push/set` | ✅ parser 脱糖 + IR + 三后端 | ✅ `nested_vec_chain_smoke.rs`、`vec_get_oob_smoke.rs` | ✅ `LANGUAGE.md`、`VEC_WASM_ABI_DESIGN.md` | 已有 |
| `symbiosis` 宿主 API（`host/inject/net/mem`） | ✅ `injex-std` + interp + runtime 注册 | ✅ `builtin_use_smoke.rs`、`injex-std` 单测、fixtures | ✅ `SYMBIOSIS.md`、`SECURITY.md` | 已有 |
| 源码库宏：`sort/simpletable/plans/stream/protocol` | ✅ `tests/libsrc/*.ix` 纯宏 | ✅ `first_batch_libs_smoke.rs` 三端 | ✅ `examples/11_first_batch_libs.ix` | 已有 |
| 源码库宏：`csv/html/ini/json/properties/toml/yaml` | ✅ `tests/libsrc/*.ix` 纯宏 | ✅ 对应 `*_source_lib_smoke.rs` | ✅ `LIB_DESIGN.md`、`docs/` | 已有 |
| `math min/max/round/sign`、`string upper/lower/replace/join/starts_with/ends_with`、`Vec map/filter/reduce` | ❌ | ❌ | ❌ | 后续批次增量 |
| `format`/格式串 `{}` 最小版 | ❌ | ❌ | ❌ | 后续批次增量 |

## 1. `.ixlib` 机制登记（沿用既有等价机制，不重复造）

- **语法**：顶层 `import "<lib>";`（parser `parse_import`），调用形如 `lib::macro!(...)`；`use` 已被确定性拒绝。
- **打包**：`injex build --lib <src.ix> -o <name>.ixlib`；manifest 由 `make_library_manifest_full` 生成，宏表以 token 流编解码。
- **装载**：`parse_source_with_libs` 统一处理内置模块、源码库、缓存自愈、`.ixlib`、宏注入与跨库符号校验；
  `--lib-path` 优先级高于当前目录与 `~/.injex/cache`。
- **三端**：`run`、`build -m elf/exe/macho`、`build -m pkg` 都在 lowering 前完成库装载与宏展开；
  `.injx` 产物不内嵌 `.ixlib` 代码，运行时只读取 manifest 中的权限声明。
- **本轮最小根库**：`tests/libsrc/dll.ix` 构建为 `dll.ixlib`，以宏名前缀区分 `math_/str_/int_` 子模块族；
  `examples/12_stdlib_root.ix` 通过 `import "dll";` 消费，`stdlib_root_lib_smoke.rs` 做三端对拍。
- **登记为挂账（不实施）**：
  1. `.ixlib` manifest 的 `[exports].modules` 目前恒为空且未被读取；要真正“根库声明子模块”需改 `.ixlib` 格式（版本 0.1→0.2）+ 装载侧元数据，属新格式面，挂账。
  2. `.ixlib` 当前只存宏 token 流，不含可执行函数体；跨库函数体内嵌 `.injx` 需 IR/WASM 段与 ABI 拍板，挂账。
  3. 循环依赖、版本号、作用域控制按任务书明确不做；循环依赖沿用现有装载期报错，不新增语法。

## 2. 函数清单（后续批次增量区）

批次 1 起按“签名 + 语义 + 三端行为口径 + 所在 `.ixlib` 子模块”追加；本批次只建立基线表与机制登记。
