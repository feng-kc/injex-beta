# wasm 线性内存地图（分配权威来源）

> 本文件是 wasm32-wasi 后端线性内存布局的**唯一权威来源**。codegen
> (`crates/injex-codegen/src/wasm.rs`) 与 runtime (`crates/injex-runtime/src/main.rs`)
> 两侧的共享常量必须与此表一致。
>
> **后续 closure / read / 新内建需要分配内存时，必须先对照本表选区**：占用已登记
> 固定槽会造成跨后端难复现的覆盖 bug（参见 `KNOWN_ISSUES.md` ISSUE-11）。新增固定槽
> 必须在 codegen 与 runtime 两端同步定义、在本表登记，并显式断言不与既有区重叠。

## 1. 总体参数

- 线性内存：`MEMORY_PAGES = 16` 页 = **1,048,576 字节**（地址 0 ~ 1048575）。
- 早期版本为 5 页；因 `STR_HEAP` 迁至高地址带并扩容，升至 16 页。
- 还债轮第①项把 string 槽从 128B 扩到 256B；`STR_HEAP_END` 顶到 16 页末尾。
- 所有固定槽、bump 堆、轮转池都落在这 16 页内；`STR_HEAP_END` 有编译期断言
  `== MEMORY_PAGES * 65536`。

## 2. 252 字节字符串槽（全局统一槽布局）

所有 `string` 值在 wasm 中都是一个 **256 字节槽的 i32 指针**，布局固定：

| 偏移 | 长度 | 含义 |
| --- | --- | --- |
| 0 ~ 251 | 252 字节 | 内容（纯字节，不校验 UTF-8；超长值抛 `InvalidArgument`，不得截断） |
| 252 ~ 255 | 4 字节 | 小端 i32 长度 |

`MAX_STR_SLOT = 252`、`STR_LEN_OFFSET = 252`、`STR_SLOT = 256`。静态字符串池、
CONCAT 槽、内建结果槽、`STR_HEAP` 独立槽、`STR_VEC_STRING` 区全部沿用此布局，
因此槽指针可通用。超过 252B 的值必须抛可 catch 的 `InvalidArgument`；
wasm 的静态字面量在含该字面量的函数入口抛不可 catch 的 `InvalidArgument`（见
`docs/KNOWN_ISSUES.md` 还债轮第①项）。

`caller()` 不新增内存区：直接调用者名通过 IR 末尾隐藏 `string` 形参在各函数间传递，
wasm 侧就是一个普通 i32 槽指针，沿用静态字符串池 / 内建池的 252B 布局；既有 252B
上限照旧适用。

## 3. 分区表（按地址升序）

| 起始 | 结束（不含） | 区域 | 常量 / 管理者 | 说明 |
| --- | --- | --- | --- | --- |
| 0 | 16384 | 静态字符串池 | `STR_BASE` / codegen data section | 64 个 256 字节槽；编译期字符串常量 |
| 16384 | 16388 | CONCAT SP | `CONCAT_SP_ADDR` | 拼接轮转计数器（i32） |
| 16388 | 24580 | CONCAT 轮转槽池 | `CONCAT_BASE` / `CONCAT_SLOTS=32` | 32 个 256 字节槽，表达式拼接结果；短生命周期 |
| 24580 | 24604 | 数字转换缓冲 | `NUM_BUF` / `NUM_BUF_END` | i64/f64 打印暂存 |
| 28672 | — | WASI iov 区 | `IOV_BASE` | `fd_write` 用 |
| 32768 | — | WASI 写入计数 | `NWRITTEN` | `fd_write` 用 |
| 40960 | 41216 | symbiosis 字符串结果槽 | `HOST_STR_SLOT` / runtime 写 | host 写入内容+长度 |
| 41216 | 60000 | 空闲带 | — | 历史 `STR_HEAP` 区，不得再分配 |
| 60000 | 60256 | 字符串内建标量/字符串结果槽 | `STR_RESULT_SLOT` / runtime 写 | `strlen`/`to_string`/`parse_*` 等单一结果 |
| 60256 | 68448 | 内建结果轮转槽池 | `STR_BUILTIN_POOL_BASE` / `SLOTS=32` | 32 个 256 字节槽；避免覆盖共享结果槽 |
| 68448 | 68452 | 内建池轮转计数器 | `STR_BUILTIN_POOL_SP_ADDR` | i32 |
| 68452 | 69632 | 空闲带 | — | 为 256B 槽迁移保留的余量 |
| 69632 | 69636 | struct SP | `STRUCT_SP_ADDR` | struct bump 分配器指针 |
| 69636 | 135172 | struct 实例堆 | `STRUCT_BASE`~`STRUCT_END` | 单调 bump，不回收 |
| 135172 | 135176 | Vec SP | `VEC_SP_ADDR` | Vec bump 分配器指针 |
| 135176 | 266248 | Vec 数据堆 | `VEC_BASE`~`VEC_END` | 描述符 + 元素数据；单调 bump |
| 180000 | 180016+ | host_list 结果槽 | `HOST_LIST_VEC` / runtime 写 | **嵌入 Vec 堆区内**，见 §5 撞区约束 |
| 195000 | — | host handle 结果槽 | `HOST_HANDLE_SLOT` / runtime 写 | 同上 |
| 196000 | 196016+ | handle_read 结果槽 | `HOST_READ_VEC` / runtime 写 | 同上 |
| 270000 | 270016 | Vec 返回描述符槽 | `STR_VEC_RESULT_SLOT` / runtime 写 | `{data_ptr,len,cap}` |
| 270016 | 278000 | Vec 返回元素数据区 | `STR_VEC_DATA_BASE`~`END` | `str_split`/`str_bytes` 元素 |
| 280000 | 298944 | Vec 返回字符串槽区 | `STR_VEC_STRING_BASE`~`END` | 74 个 256 字节槽；末 56B 空闲 |
| 300000 | 300032 | 异常错误槽 | `ERR_FLAG`/`TYPE`/`VALUE`/`NAME`/`MSG` | 各 4 字节 i32，见异常章节 |
| 300032 | 300544 | 异常匹配位图 | `ERR_MATCH_BITS_BASE` | 每异常类 8 字节 u64 |
| 301000 | 301256 | Vec 越界消息槽 | `VEC_OOB_MSG_SLOT` | 256 字节 string 槽 |
| 301256 | 301260 | Vec 越界异常实例 | `VEC_OOB_ERR_OBJ` | 偏移 0 存消息槽指针 |
| 301260 | 301516 | 字符串长度超限消息槽 | `STR_LIMIT_MSG_SLOT` | 256 字节 string 槽 |
| 301516 | 301520 | 字符串长度超限异常实例 | `STR_LIMIT_ERR_OBJ` | 偏移 0 存消息槽指针 |
| 301520 | 301776 | 字符串值堆耗尽消息槽 | `STR_HEAP_OOM_MSG_SLOT` | 256 字节 string 槽 |
| 301776 | 301780 | 字符串值堆耗尽异常实例 | `STR_HEAP_OOM_ERR_OBJ` | 偏移 0 存消息槽指针 |
| 310000 | 310256 | 宿主异常名槽 | `HOST_EXC_NAME_SLOT` / runtime 写 | 256 字节 string 槽 |
| 310256 | 310512 | 宿主异常消息槽 | `HOST_EXC_MSG_SLOT` / runtime 写 | 256 字节 string 槽 |
| 310512 | — | 宿主异常实例 | `HOST_EXC_VALUE` / runtime 写 | |
| 310512+ | 400000 | 空闲带 | — | 后续固定槽可从这里起分配 |
| 400000 | 400004 | 字符串值堆 SP | `STR_HEAP_SP_ADDR` | bump 分配器指针 |
| 400004 | 1048576 | 字符串值堆 | `STR_HEAP_BASE`~`STR_HEAP_END` | 单调 bump、不回收；越界抛 `InvalidArgument` |

## 4. 栈的说明

- **wasm 操作数栈与调用栈由 VM 管理，不占用线性内存地址**，不在本表内；不要在线性内存里为其预留区域。
- 本表内承担“临时值栈”职责的是两类**轮转池**：`CONCAT` 池（§3 中 16388~24580）与
  `STR_BUILTIN_POOL`（60256~68448），均为 32 槽循环复用，重入上限 32 次。超过上限会
  覆盖旧值——这正是 ISSUE-11 的成因，写入长期存活容器前必须复制到 `STR_HEAP` 独立槽。
- 三个 bump 分配器（struct / Vec / 字符串值堆）各有独立 SP 槽，单调增长、不回收。
  字符串值堆每次分配前检查 `SP + 256 <= STR_HEAP_END`，否则写 `InvalidArgument` 错误槽。

## 5. 分配约束（避免撞区）

1. **长期存活的 string 必须独占 256 字节槽**：从 `STR_HEAP` 分配；不得直接保存
   `STR_RESULT_SLOT` / CONCAT / `STR_BUILTIN_POOL` 等轮转槽指针。
2. **新增固定槽**：优先落在 §3 标注的空闲带（68452~69632、298944~299000、
   310512~400000），并在 codegen + runtime 两端同步定义、更新本表、加不重叠断言。
3. **host 结果槽嵌入 Vec 堆区**：`HOST_LIST_VEC`(180000)、`HOST_HANDLE_SLOT`(195000)、
   `HOST_READ_VEC`(196000) 位于 `VEC_BASE`~`VEC_END` 区间内。这是既有布局；Vec bump
   单调增长，若某程序分配量逼近这些地址会撞区。host_list 的 name 槽按 256B 步进。
4. **页数与上限联动**：任何新增高地址区域都要同步 `MEMORY_PAGES` 并更新
   `STR_HEAP_END` 等边界断言，否则线性内存越界会 trap。
5. **对齐**：所有 string 槽按 256 字节语义对齐；i64 字段按 8 字节（见各区实际布局）。

## 6. 实测水位与余量（filetypes 五库夹具）

- 静态字符串槽峰值：**56 / 64**（`html` 功能夹具）；A-256 后静态池仍为 64 槽。
- 字符串值堆峰值：**417 槽 / 106,752 字节**（`json` 功能夹具，按 256B/槽换算）。
- `STR_HEAP` 总容量：`(1048576 - 400004) / 256 = 2533` 槽。
- 到 16 页内存顶的余量：`2533 - 417 = 2116` 槽 / 541,820 字节。

## 7. 变更记录

- filetypes 阶段 2：`STR_BUILTIN_POOL`（60128~64224）引入，修复字符串内建结果槽别名。
- filetypes 阶段 3：`STR_HEAP` 由 41092~60000 迁至 400004~900000，
  `MEMORY_PAGES` 5→16，修复 `Vec<string>` 的 set / 数组字面量值槽别名（ISSUE-11）。
- 还债轮第①项：string 槽 128B→256B（内容 124→252）；CONCAT 迁至 16388；
  内建池 60256~68448；struct/Vec 区上移约 4KB；`STR_VEC_STRING` 148→74 槽；
  `STR_HEAP_END` 扩到 16 页末尾 1048576；新增三类固定 InvalidArgument 消息槽。
- 还债轮第⑤项（边界复核）：按 §3 逐区核对全部地址常量，**30 个静态区两两不重叠**，
  本轮 map 重排未引入静态重叠；§5.3 的 host 结果槽嵌入 Vec 堆为既有有意重叠。复核发现
  `ERR_MATCH_BITS`（登记 64 项 / 512B）按 `structs.len()` 无界写入，且高位异常类以 struct 全局
  下标做 `1u64 << idx` 会溢出 panic（ISSUE-16，先于第①项存在，非扩容回归）。
- 追加项（class 轮前置）修复 ISSUE-16：位图位移改用**异常类序号**（`Module.exception_ordinals`，
  native/wasm 的 `ErrorMatches` 同步），`structs.len() > 64` 在 lowering 期显式抛
  `InvalidArgument` 拒绝。**`ERR_MATCH_BITS` 本表地址/区块一字未动**；`ERR_TYPE` 仍写 struct id，
  表行仍按 struct id 索引（≤64 行 = 512B，恰好落满 300032~300544 登记区）。三端回归见
  `crates/injex-cli/tests/exception_match_bits_smoke.rs`。
