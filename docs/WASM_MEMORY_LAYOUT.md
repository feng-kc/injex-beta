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
- 所有固定槽、bump 堆、轮转池都落在这 16 页内；`STR_HEAP_END` 有编译期断言
  `<= MEMORY_PAGES * 65536`。

## 2. 124 字节字符串槽（全局统一槽布局）

所有 `string` 值在 wasm 中都是一个 **128 字节槽的 i32 指针**，布局固定：

| 偏移 | 长度 | 含义 |
| --- | --- | --- |
| 0 ~ 123 | 124 字节 | 内容（纯字节，不校验 UTF-8；超长编译期/运行期截断或抛错，见各 API 语义） |
| 124 ~ 127 | 4 字节 | 小端 i32 长度 |

`STR_LEN_OFFSET = 124`、`STR_SLOT = 128`。静态字符串池、CONCAT 槽、内建结果槽、
`STR_HEAP` 独立槽、`STR_VEC_STRING` 区全部沿用此布局，因此槽指针可通用。

## 3. 分区表（按地址升序）

| 起始 | 结束（不含） | 区域 | 常量 / 管理者 | 说明 |
| --- | --- | --- | --- | --- |
| 0 | 8192 | 静态字符串池 | `STR_BASE` / codegen data section | 64 个 128 字节槽；编译期字符串常量 |
| 8192 | 8196 | CONCAT SP | `CONCAT_SP_ADDR` | 拼接轮转计数器（i32） |
| 8196 | 12292 | CONCAT 轮转槽池 | `CONCAT_BASE` / `CONCAT_SLOTS=32` | 32 个 128 字节槽，表达式拼接结果；短生命周期 |
| 16384 | 16408 | 数字转换缓冲 | `NUM_BUF` / `NUM_BUF_END` | i64/f64 打印暂存 |
| 24576 | — | WASI iov 区 | `IOV_BASE` | `fd_write` 用 |
| 32768 | — | WASI 写入计数 | `NWRITTEN` | `fd_write` 用 |
| 40960 | 41088 | symbiosis 字符串结果槽 | `HOST_STR_SLOT` / runtime 写 | host 写入内容+长度 |
| 41088 | 60000 | 空闲带 | — | 旧 `STR_HEAP` 区，已迁出，不得再分配 |
| 60000 | 60128 | 字符串内建标量/字符串结果槽 | `STR_RESULT_SLOT` / runtime 写 | `strlen`/`to_string`/`parse_*` 等单一结果 |
| 60128 | 64224 | 内建结果轮转槽池 | `STR_BUILTIN_POOL_BASE` / `SLOTS=32` | 字符串内建结果复制到此，避免覆盖共享结果槽 |
| 64224 | 65536 | 空闲带 | — | 保留余量 |
| 65536 | 65540 | struct SP | `STRUCT_SP_ADDR` | struct bump 分配器指针 |
| 65540 | 131072 | struct 实例堆 | `STRUCT_BASE`~`STRUCT_END` | 单调 bump，不回收 |
| 131072 | 131076 | Vec SP | `VEC_SP_ADDR` | Vec bump 分配器指针 |
| 131076 | 262144 | Vec 数据堆 | `VEC_BASE`~`VEC_END` | 描述符 + 元素数据；单调 bump |
| 180000 | 180016+ | host_list 结果槽 | `HOST_LIST_VEC` / runtime 写 | **嵌入 Vec 堆区内**，见 §5 撞区约束 |
| 195000 | — | host handle 结果槽 | `HOST_HANDLE_SLOT` / runtime 写 | 同上 |
| 196000 | 196016+ | handle_read 结果槽 | `HOST_READ_VEC` / runtime 写 | 同上 |
| 270000 | 270016 | Vec 返回描述符槽 | `STR_VEC_RESULT_SLOT` / runtime 写 | `{data_ptr,len,cap}` |
| 270016 | 278000 | Vec 返回元素数据区 | `STR_VEC_DATA_BASE`~`END` | `str_split`/`str_bytes` 元素 |
| 280000 | 299000 | Vec 返回字符串槽区 | `STR_VEC_STRING_BASE`~`END` | `Vec<string>` 每个元素的 128 字节槽 |
| 300000 | 300032 | 异常错误槽 | `ERR_FLAG`/`TYPE`/`VALUE`/`NAME`/`MSG` | 各 4 字节 i32，见异常章节 |
| 300032 | 301000 | 异常匹配位图 | `ERR_MATCH_BITS_BASE` | 每异常类 8 字节 u64 |
| 301000 | 301128 | Vec 越界消息槽 | `VEC_OOB_MSG_SLOT` | 128 字节 string 槽 |
| 301128 | — | Vec 越界异常实例 | `VEC_OOB_ERR_OBJ` | 偏移 0 存消息槽指针 |
| 310000 | 310128 | 宿主异常名槽 | `HOST_EXC_NAME_SLOT` / runtime 写 | |
| 310128 | 310256 | 宿主异常消息槽 | `HOST_EXC_MSG_SLOT` / runtime 写 | |
| 310256 | — | 宿主异常实例 | `HOST_EXC_VALUE` / runtime 写 | |
| 310256+ | 400000 | 空闲带 | — | 后续固定槽可从这里起分配 |
| 400000 | 400004 | 字符串值堆 SP | `STR_HEAP_SP_ADDR` | bump 分配器指针 |
| 400004 | 900000 | 字符串值堆 | `STR_HEAP_BASE`~`STR_HEAP_END` | 单调 bump、不回收；`Vec<string>` 的 push/set/数组字面量、函数返回 string 复制到此 |
| 900000 | 1048576 | 空闲带 | — | `STR_HEAP` 增长上限余量；超出即语义债务 |

## 4. 栈的说明

- **wasm 操作数栈与调用栈由 VM 管理，不占用线性内存地址**，不在本表内；不要在线性内存里为其预留区域。
- 本表内承担"临时值栈"职责的是两类**轮转池**：`CONCAT` 池（§3 中 8196~12292）与
  `STR_BUILTIN_POOL`（60128~64224），均为 32 槽循环复用，重入上限 32 次。超过上限会
  覆盖旧值——这正是 ISSUE-11 的成因，写入长期存活容器前必须复制到 `STR_HEAP` 独立槽。
- 三个 bump 分配器（struct / Vec / 字符串值堆）各有独立 SP 槽，单调增长、不回收。

## 5. 分配约束（避免撞区）

1. **长期存活的 string 必须独占 128 字节槽**：从 `STR_HEAP` 分配；不得直接保存
   `STR_RESULT_SLOT` / CONCAT / `STR_BUILTIN_POOL` 等轮转槽指针。
2. **新增固定槽**：优先落在 §3 标注的空闲带（310256~400000 或 900000~1048576），
   并在 codegen + runtime 两端同步定义、更新本表、加不重叠断言。
3. **host 结果槽嵌入 Vec 堆区**：`HOST_LIST_VEC`(180000)、`HOST_HANDLE_SLOT`(195000)、
   `HOST_READ_VEC`(196000) 位于 `VEC_BASE`~`VEC_END` 区间内。这是既有布局；Vec bump
   单调增长，若某程序分配量逼近这些地址会撞区。后续若引入大 Vec 分配需复查此约束。
4. **页数与上限联动**：任何新增高地址区域都要同步 `MEMORY_PAGES` 并更新
   `STR_HEAP_END` 等边界断言，否则线性内存越界会 trap。
5. **对齐**：所有槽按 128 字节对齐；i64 字段按 8 字节（见各区实际布局）。

## 6. 变更记录

- filetypes 阶段 2：`STR_BUILTIN_POOL`（60128~64224）引入，修复字符串内建结果槽别名。
- filetypes 阶段 3：`STR_HEAP` 由 41092~60000 迁至 400004~900000，
  `MEMORY_PAGES` 5→16，修复 `Vec<string>` 的 set / 数组字面量值槽别名（ISSUE-11）。
