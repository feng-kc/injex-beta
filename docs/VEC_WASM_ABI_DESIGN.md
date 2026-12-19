# Vec 在 wasm ABI 的返回布局（已拍板）

> **全局线性内存地图**（各区边界、124 字节槽、固定结果区、`STR_HEAP`、轮转池、空闲带）
> 见 [`WASM_MEMORY_LAYOUT.md`](WASM_MEMORY_LAYOUT.md)，后续 closure/read 等分配内存以该地图为准。
> 本文件只讲 Vec 返回布局，不重复全局地址表。

> 状态：任务 #187 方案对比已完成，用户四项拍板均取推荐：
> **方案 A（固定结果区 + 返回描述符指针）**、超限抛 `InvalidArgument`、
> `str_split` 单段超 124 字节抛 `InvalidArgument`、`str_from_bytes` 空 Vec 返回空串。
> 三项已按该方案实现并通过解释器 / native / wasm+runtime 三端对拍；
> `filetypes` 的语言层阻塞已解除（库本身仍待独立排期，任务 #165）。

## 1. 背景与事实

字符串 API 的 15 个标量 callee 已在解释器 / native / wasm+runtime 三端落地并对拍通过
（`crates/injex-cli/tests/string_api_smoke.rs`）。下列三个 API 曾因返回 `Vec` 而暂停，
现已按本文件拍板方案实现并对拍通过：

| API | 签名 | 元素 |
| --- | --- | --- |
| `str_split(s, sep)` | `(string, string) -> Vec<string>` | 每个元素是独立 string 槽指针 |
| `str_bytes(s)` | `(string) -> Vec<u8>` | wasm/native 均按 4 字节槽承载 `u8`，低 8 位为字节值 |
| `str_from_bytes(b)` | `(Vec<u8>) -> string` | 入参是 Vec 描述符，不校验 UTF-8 |

已核对的现状证据：

| # | 事实 | 证据 |
| --- | --- | --- |
| 1 | wasm 侧 Vec 值是 12 字节描述符 `{data_ptr:i32, len:i32, cap:i32}`，分配在 `VEC_BASE..VEC_END` 的 bump 堆上；`IrType::Vec` 在 wasm 值类型里就是 `i32`（描述符指针） | `injex-codegen/src/wasm.rs:111-113,1211-1231,131-137` |
| 2 | 用户函数返回 `Vec<T>` 时已经按上述描述符指针返回；`ir_val_type` 将 Vec 映射为 `ValType::I32` | `wasm.rs:131-137,200-207` |
| 3 | 宿主已有“固定结果槽写 Vec 描述符 + 固定数据区写元素”的先例：`handle_read` 写 `HOST_READ_VEC` / `HOST_READ_DATA`，wasm 侧读固定地址作为返回值 | `injex-runtime/src/main.rs:468-469,589-617`；`wasm.rs:1575-1578` |
| 4 | 标量字符串内建统一签名 `(result_slot:i32, arg...) -> i32`：host 写 `STR_RESULT_SLOT`，返回错误标志，失败写 `ERR_*` 槽由 IR 的 `check_pending_error` 进 catch | `wasm.rs:1464-1500`；`injex-runtime/src/main.rs:765-846` |
| 5 | wasm string 的 ABI 是 128 字节槽：前 124 字节内容 + 偏移 124 的 4 字节小端长度；`ix_print_str` / `strlen` 都按该布局读取 | `wasm.rs:86-89,340-363,1978-1990` |
| 6 | native 的 Vec 描述符布局不同（16 字节：`data_ptr` 8 字节 + `len:i32` + `cap:i32`），但这是各后端内部表示，不影响 wasm↔runtime 边界 | `injex-codegen/src/lib.rs:1073-1078` |
| 7 | 字符串 API 语义已拍板：纯字节、切片可落半个字、越界/解析失败抛 `InvalidArgument`、`str_find` 未命中 `-1` | `docs/STRING_API_DESIGN.md` 拍板清单 |

**问题本质**：宿主函数返回多个机器字（描述符 + 元素数据，且 `Vec<string>` 还要附带多个字符串槽），
而当前 `injex_str` import 统一只有单个 `i32` 错误标志返回值。需要确定 wasm 与 runtime 之间
如何传递“描述符 + 数据 + 所有权”。

## 2. 三个候选方案

### 方案 A：固定结果区 + 返回描述符指针（推荐）

沿用 `handle_read` 与 `STR_RESULT_SLOT` 的既有风格。新增导入仍返回 `i32` 错误标志；
宿主把 Vec 描述符写到固定槽，codegen 把该槽地址作为 `i32` 结果压回栈。

```text
str_bytes(result_slot:i32, s:i32) -> i32 error
str_split(result_slot:i32, s:i32, sep:i32) -> i32 error
str_from_bytes(result_slot:i32, vec_desc_ptr:i32) -> i32 error   // 结果为 string，可复用 STR_RESULT_SLOT
```

内存布局建议：

- `STR_VEC_RESULT_SLOT`：`{data_ptr, len, cap}` 三个 i32，12 字节，放在现有 `STR_RESULT_SLOT`
  之后并显式预留，不与 `CONCAT` / `STRUCT` / `VEC` / `ERR` 区重叠。
- `STR_VEC_DATA_BASE..END`：宿主写元素数据；沿用 wasm 既有 `elem_size` 约定
  （`injex-codegen/src/wasm.rs:867` 起：非 i64/f64 元素一律 4 字节）。
  - `Vec<u8>`：连续 i32 槽，每槽低 8 位是字节值，`len == cap == 字节数`。
  - `Vec<string>`：连续 i32 槽指针，元素大小 4；每个槽指向独立的 128 字节 string 槽。
- `STR_VEC_STRING_BASE..END`：宿主写拆分出的字符串槽，槽布局与事实 5 完全一致。
- 失败时只写 `ERR_*`，不承诺结果槽内容；调用方因 `check_pending_error` 不会读取。

优点：改动最小；与 15 个已落地标量 callee 及 `handle_read` 完全同构；无需 wasm 多值返回值，
`wasmparser` / `wasmtime` 版本风险最低。

缺点：固定容量，需要显式上限检查；结果区会被下一次同类调用覆盖（与现有
`STR_RESULT_SLOT` / `CONCAT` 轮转槽相同的重入限制）；`Vec<string>` 的每段受 124 字节槽上限约束。

### 方案 B：调用方预分配 out 参数

wasm 在调用前用现有 bump 分配器分配描述符、数据区、（对 `Vec<string>`）字符串槽区，
把这些指针作为额外参数传给宿主；宿主只填充，不决定地址。

```text
str_bytes(desc_ptr:i32, data_ptr:i32, s:i32) -> i32 error
str_split(desc_ptr:i32, ptr_array:i32, str_area:i32, str_area_bytes:i32, s:i32, sep:i32) -> i32 error
```

优点：无固定结果区容量问题；结果进入正常 Vec bump 堆，生命周期与其它 Vec 一致；可重入。

缺点：`str_split` 的段数在调用前未知，只能按 `len+1` 上界过量分配，可能浪费内存；
导入签名更长，codegen 要在调用前生成分配序列；宿主仍需知道字符串槽布局。

### 方案 C：wasm 多值返回

导入直接返回多个值：

```text
str_bytes(s:i32) -> (ptr:i32, len:i32, cap:i32, error:i32)
str_split(s:i32, sep:i32) -> (ptr:i32, len:i32, cap:i32, error:i32)
```

wasm 侧收到三元组后再 bump 分配 12 字节描述符存下来，得到普通 Vec 值。

优点：ABI 最直观，没有固定结果槽；返回值即为描述符内容，无需读内存。

缺点：与现有全部 `injex_str` 导入的单 `i32` 错误标志约定不同，需新增多值 import 类型并验证
`wasmtime 51` / `wasmparser` 支持；`Vec<string>` 的字符串槽仍要解决，实际只省掉了描述符写入；
错误路径要决定 `ptr/len/cap` 的占位值。风险最高。

## 3. 推荐与理由

**推荐方案 A**。理由：

1. 与事实 3、4 的既有 ABI 完全同构，改动面只限新增 3 个 import、1 个结果区常量和
   codegen 的 `encode_str_call` 分支，不触碰多值返回值和现有函数签名表。
2. `str_split` / `str_bytes` 的难点在“元素数据 + 字符串槽”而不只是描述符个数；方案 C 只解决
   返回值数量，仍需为 `Vec<string>` 设计槽区，收益有限。
3. 方案 B 的过量分配在 `str_split(s, ",")` 这类高分段场景会按 `len+1` 倍放大字符串槽内存，
   代价明显高于固定区 + 容量检查。

配套约束（随方案 A 一并拍板）：

- 固定区容量与上限错误处理：超出容量时写 `ERR` 槽抛 `InvalidArgument`，不静默截断。
- `Vec<string>` 元素槽沿用 128 字节 / 124 字节内容上限；**单段超过 124 字节时抛
  `InvalidArgument`**，而不是静默截断（与 `STR_RESULT_SLOT` 的现状不同，需在三端统一）。
- `str_from_bytes` 不校验 UTF-8；宿主直接把字节写入 string 槽，长度小端写到偏移 124。
- 三后端一致性：native 用 malloc 描述符、解释器用 Rust `Vec`，只要求行为一致，不要求物理布局一致。

## 4. 拍板结论（已确认）

1. **选方案 A**：固定结果区 + 返回描述符指针。
2. 超限抛 `InvalidArgument`，不静默截断。
3. `str_split` 单段超过 124 字节抛 `InvalidArgument`。
4. `str_from_bytes` 空 Vec 返回空串，超长走容量错误。
5. `Vec<u8>` 元素按 **4 字节槽**承载（低 8 位为字节值），与 wasm 既有 `elem_size` 约定一致。

**已知限制**：124 字节 string 槽上限与固定结果区段数上限（当前 148 段）是已知限制，
不是最终语义；将来“堆分配 string 轮”会解除这两项上限。`filetypes` 解析器测试必须覆盖
124/125 字节压线用例与容量边界，超限走抛错而非绕过。

> 实现已完成：`tests/string_api.ix` 已作为解释器 / native / wasm 三端夹具纳入
> `string_api_smoke.rs`，不再是“仅解释器夹具”。
