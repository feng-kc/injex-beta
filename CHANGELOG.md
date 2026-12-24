# Changelog

Injex 的所有显著变更记录于此。格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，
版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。

## [Unreleased]

### Fixed（MC 史诗轮 1 编译器真 bug）

- `collect_struct_infos_with_customs` 改两遍收集，允许前向/互引用 struct（JNI 函数表与句柄槽）。
- 新增 `Instr::PtrFromStruct`：`coerce_operand` 的 `Struct→Ptr` 句柄重定型为指针，
  避免 `copy_if_struct` 误做结构体拷贝；WASM 报「指针重解释仅 native 后端支持」。

### Added（MC 史诗轮 1：JVM 附着）

- `docs/MC_INJECT.md` 拍板路线 B 架构、localhost 红线、JNI 双层句柄槽位依据（JDK 25 `jni.h`）与手测记录。
- `libs/ext/jni.h` + `jni_review.py` + `jni.ix`：最小 JNI 头 bindgen 生成 + 手写复核函数指针槽位。
- `examples/33_jvm_attach.ix`：注入 javaw.exe → `JNI_GetCreatedJavaVMs` 断言 nVMs=1 →
  `AttachCurrentThread` → JNI 反射 `System.out.println("injex-in-jvm")`，本机实测通过。
- `mc_jvm_attach_smoke.rs`：导出表/DllMain、依赖面仅 KERNEL32.dll、三端 `--dll` 诊断锁、jni 头幂等。

### Fixed（ISSUE-36 拆半：DllMain 子账关闭）

- 支持 `#[export] pub fn DllMain(hinst: i64, reason: u32, reserved: i64) -> i32` 替换库内默认入口
  （用户不写时合成返回 TRUE 的默认 DllMain）；签名不符报中文诊断。
- DLL 依赖面实测仅 `KERNEL32.dll`，`--dll` 链接选项保持 `-shared` 不追加多余库。
- `examples/32_inject.ix`：`DLL_PROCESS_ATTACH` 写标记文件（遵循 loader lock 纪律），本机
  CreateProcess + 远程线程注入手测通过（`injex-injected`）；CI 走导出表/依赖面断言。
- `dllmain_smoke.rs` 覆盖导出表、默认入口回归、依赖面、签名诊断与三端 `--dll` 文本锁。
- ISSUE-36 剩余热卸载/资源 DLL 继续挂账。

### Added（注入实战节拍板）

- `docs/BACKEND.md` 第 5 节拍板 DllMain 语义（用户 `#[export]` 替换默认返回 TRUE 入口）、
  Windows loader lock 纪律、产物依赖面实测结论（仅 `KERNEL32.dll`）。

### Fixed（ISSUE-37 bindgen 扩展关闭）

- bindgen 按 a→d 逐条落地：typedef 链展开、enum 整数常量（`const`）、函数指针 typedef
  （`type Name = fn(...) -> T;`）、位域中文诊断「位域请手写声明」，逐条带行号纪律不变。
- 语言层补 `type Name = fn(...) -> T;` 函数指针类型别名（parser 展开，ISSUE-34 一等函数值承接）。
- `examples/31_bindgen_ext.ix` + `fastsort.h/.c/.ix`：真实 qsort 风格比较回调全链路，输出 `3`/`9`。
- 四套老产物（fastexample/fastshell32/fastgdi/fastwinapi 子集）逐字幂等回归；
  `bindgen_ext_smoke.rs` 覆盖新构造、位域诊断、失败路径与幂等；ISSUE-39 登记长线挂账。

### Added（bindgen 扩展节拍板）

- `docs/BINDGEN.md` 第 5 节拍板 ISSUE-37 本批增量：typedef 链、enum 常量、函数指针 typedef
  （含语言层 `type Name = fn(...) -> T;` 别名前置小切片）、位域仍不支持诊断。

### Fixed（加固轮真 bug 修复）

- 修复解析器 `while x < n { ... }` / `if flag { ... }` 条件末尾标识符紧邻 `{` 时被误判为结构体字面量
  `n { ... }` 的缺陷（导致 `examples/06_while_loop.ix` 等赋值语句报「此处需要 `:`」）；
  结构体字面量仅在 `{` 后紧跟 `Ident :` 时判定，补 parser 回归单测。

### Added（大盘回归加固测试）

- `diagnostic_snapshot_smoke.rs`：18 与 22~30 号在解释器/WASM 的输出/诊断逐字快照，防文案漂移。
- `cli_failure_smoke.rs`：bindgen / pack-libs / --dll / 包依赖各子命令的失败路径中文诊断断言。
- `perf_guard_smoke.rs`：代表性编译负载总耗时上界护城河（基线约 500ms，上界 2000ms）。

### Added（大盘回归矩阵文档）

- 新建 `docs/TESTING.md` 拍板三端 × 功能面回归矩阵、22~30 号诊断快照口径、CLI 失败路径断言、
  轻量性能护城河与 01~30 号示例编号-功能对照表。

### Fixed（挂账⑤包管理格式关闭）

- `pkg.toml` 元数据解析（`[package.<name>]` 节 + `name`/`version`/`dependencies`），
  `import` 解析一层依赖并按精确版本锁定校验，缺依赖/版本不符/元数据错误均给中文诊断。
- 新增 `injex pack-libs` 按 `pkg.toml` 清单打包 `libs/` → `pkg/libs/`（排除 `.h`/`.c` 非分发物），
  `release.yml` 三处 `cp -R libs/.` 收敛为清单打包。
- `examples/30_package_dep.ix`（`import "ext/fastdemo"` 自动解析一层依赖 `ext/windows/fastwinapi@0.1.0`，
  输出 `dep_ok`）；`package_smoke.rs` 覆盖依赖解析、缺依赖/版本不符诊断、清单打包与 22~29 零配置回归。
- ISSUE-38 登记嵌套递归依赖/中央仓库/语义化版本约束求解/预编译分发。

### Added（包管理格式设计文档）

- 新建 `docs/PACKAGE.md` 拍板挂账⑤最小面：`pkg.toml` 目录约定、一层依赖解析、精确版本锁定、
  `.ix` 源码库无预编译、release 按元数据清单打包；嵌套递归/中央仓库/版本约束求解/预编译分发挂 ISSUE-38。

### Added（绑定铺开库）

- `EXT_LIBRARIES.md` 补两库用法：`fastshell32`（`ShellExecuteA` 打开文件/URL + SHELLEXECUTEINFOA 声明面）、
  `fastgdi`（`TextOutA`/`BeginPaint`/`EndPaint`/`GetDC`/`ReleaseDC` 窗口绘图），均由手写最小 C 头
  `libs/ext/*.h` 经 `injex bindgen` 生成 `libs/ext/*.ix` 源码库。
- `examples/28_shellexecute.ix`（ShellExecuteA 打开 URL，`shell_ok`）、`examples/29_gditext.ix`
  （真窗口 `WM_PAINT` 里 `TextOutA` 画 ASCII）；native 链接增补 `-lgdi32 -lshell32`。
- bindgen 修补（逐条诊断纪律不变）：补 `long`→`i32` / `unsigned long`→`u32`（Windows LLP64）、
  `const struct T*` 中 `struct` 关键字、定长标量数组字段展开为 `name_0..n-1` 保持 C 布局。

### Added（绑定铺开库设计文档）

### Fixed（ISSUE-35 绑定生成器关闭）

- 新增 `injex-bindgen` crate 与 `injex bindgen header.h -o lib.ix` 子命令：最小 C 头解析器
  （extern 函数、基本类型、`#define` 整数常量、`#[repr(C)]` struct），命名直通 C 原名，
  条件编译/函数式宏/C++/未知类型等逐条中文诊断带行号。
- `examples/fastexample.h` → `fastexample.ix` 实战，`examples/27_bindgen.ix` import 生成库并经
  `LoadLibraryA`/`GetProcAddress` 调用真实 C DLL，结果与手写声明 `fastexample_hand.ix` 对拍一致；
  `examples/fastwinapi_subset.h` 重新生成子集与手写 `fastwinapi.ix` 语义等价（不替换手写版）。
- `bindgen_smoke.rs` 覆盖生成物编译、demo 实跑、非法输入诊断与子集等价；ISSUE-37 登记最小面外挂账。

### Added（绑定生成器设计文档）

- 新建 `docs/BINDGEN.md` 拍板 ISSUE-35 最小面：手写 C 头四类构造（extern fn / 基本类型 / `#define` 整数常量 /
  `#[repr(C)]` struct）、命名直通、输出 `.ix` 源码库、条件编译/宏函数/C++ 等不支持项中文诊断与新挂账。

### Fixed（FFI 收官三账关闭）

- ISSUE-32（extern 回调生命周期与 trampoline 所有权）：IR 阶段编译期检查 extern 回调形参必须是顶层
  无捕获 `fn`，否则报中文诊断「extern 回调形参要求顶层 fn 的静态函数地址」。
- ISSUE-33（捕获闭包过 FFI 最小面）：拍板不支持真捕获闭包直接过 ABI；`user_data` 显式上下文通路落地，
  复用顶层 `fn` 函数值与 `IndirectCall`。
- ISSUE-34（库内一等函数值）：支持 `fn(...) -> T` 标注、`Vec<fn>`、按索引取出与 `IndirectCall`；
  解释/WASM 锁中文诊断「函数值仅 native 后端支持」，不进入 DLL 导出表。
- `examples/25_fnval.ix`、`examples/26_callback_ctx.ix` 与 `ffi_finale_smoke.rs` 双向验收；
  绑定生成器（ISSUE-35）与包管理挂账不动。

### Added（FFI 收官三账设计文档）

- `LANGUAGE.md` / `FFI.md` 拍板 ISSUE-32（回调生命周期与 trampoline 所有权）、ISSUE-33（捕获闭包过 FFI
  最小面：`user_data` 显式上下文、不支持真捕获闭包）、ISSUE-34（库内一等函数值，纯语言层不碰导出表）。

### Added（DLL 后端实现）

- `#[export] pub fn` 显式导出面与 `--dll` / `--shared` 产物目标；导出表只含显式标注函数，
  通过 LLVM `DLLStorageClass::Export` + clang `-shared` 产出 `.dll`。
- 导出函数走 C ABI（无隐藏 caller 参数）；新增 `IndirectCall` 支持 `GetProcAddress` 函数指针调用。
- 解释器 / WASM 遇 `--dll` 报中文诊断 `--dll 仅 native 后端支持；当前后端：<backend>`（文本锁定）。
- `examples/24_dll.ix` + `examples/24_dll_host.ix` + `dll_smoke.rs`：双向验出 DLL + 进 DLL，
  `dumpbin /EXPORTS` 断言导出表只含 `add`，宿主调用返回 `42`。

### Added（DLL 后端设计文档）

- 新建 `docs/BACKEND.md` 拍板 DLL 语义最小面：`#[export] pub fn` 显式导出、`--dll` / `--shared` 产物、
  三端诊断、导入方向回归，以及热卸载/资源 DLL/自定义 DllMain/绑定生成器新挂账。
- `KNOWN_ISSUES.md` 登记 ISSUE-35（绑定生成器）/ ISSUE-36（DLL 热卸载/资源 DLL/自定义 DllMain）；挂账④关闭。

### Changed（WinApi 单库收敛）

- 删除旧纯宏库 `libs/ext/windows/winapi.ix`；`examples/18`、`examples/21` 撤载探测改为直接调用内建原语，
  三端撤载警告文本逐字节不变。
- `docs/EXT_LIBRARIES.md` / `STDLIB.md` / `KNOWN_ISSUES.md` 统一迁移说明：真实 WinApi 用法指向 `fastwinapi`。
- release glob `libs/**/*.ix` 不再误收旧文件。

### Added（宽字符轮实现）

- `L"..."` 编译期 UTF-16LE 字面量：IR 阶段代理对校验、非法序列中文诊断，native 生成宽字符串常量。
- `fastwinapi` 增补 W 系列：`RegisterClassExW` / `CreateWindowExW` / `GetMessageW` / `DispatchMessageW` /
  `MessageBoxW`、`WNDCLASSEXW`，以及 `utf8_to_utf16le` / `utf16le_to_utf8` 库内转换函数；
  `run_message_loop` / `create_window` 升级走 W，A 系列保留。
- `examples/22_window.ix` 使用 W 系列中文标题并保留中文 MessageBox 通路；新增 `examples/23_wide_probe.ix`
  以 `wide_ok` 标记断言 UTF-16LE 往返，避免 stdout 中文直出。
- ISSUE-31 关闭；ISSUE-32/33/34 与包管理格式挂账不动。

### Added（宽字符轮设计文档）

- `LANGUAGE.md` / `FFI.md` 拍板宽字符方案为 `L"..."` 编译期 UTF-16LE 字面量，不采用通用 `utf16()` 内建。
- 登记 UTF-8 ↔ UTF-16LE 库内转换、代理对校验与非法序列 IR 中文诊断，以及 fastwinapi W 系列边界。

### Added（窗口二期：真窗口 + 消息循环）

- 新增 `libs/ext/windows/fastwinapi.ix`：15 个核心 Win32 声明 + `MessageBoxA` 便利壳、`WNDCLASSEX` / `MSG` /
  `POINT` / `RECT` 四个 `#[repr(C)]` struct，以及默认 WndProc 注册通路与 `run_message_loop`。
- 新增 `examples/22_window.ix`：240x120 真窗口、标题显示、`WM_CLOSE` 正常退出、回调写出 `callback` 标记、
  退出码 `0`；库外 `ExitProcess` 由 demo 自己声明，保留通式断言点。
- 新增 `window_smoke.rs`：Windows native 实跑断言；无桌面会话跳过并打印中文说明；解释器 / WASM 维持既有诊断文本。
- 补齐 `*const T` / `*mut T` / `null` 与 `u16` / `u32` 的 extern ABI 支持；ISSUE-31/32/33/34 与包管理格式挂账不动。

### Removed（.ixlib 退役，删除阶段）

- 删除 `.ixlib` 序列化/装载/缓存实现（`ixlib.rs` / `library.rs` / `cache.rs`）及 CLI `build --lib` 入口。
- 删除 `.ixlib` 专用测试与夹具；内置模块 smoke 改为只锁 `import` 忽略语义。
- 库系统现在只有 `.ix` 源码库一种形态；ISSUE-31/32/33/34 保持不动。

### Changed（.ixlib 退役，迁移阶段）

- 库统一为 `.ix` 源码库：11 个纯宏库与 `ext/windows/winapi` 不再需要 `.ixlib` 预构建，
  `import` 直接加载 `.ix` 源码并注册限定宏。
- release 打包改为直接复制 `libs/**/*.ix` 到 `pkg/libs/`，零配置 import 三端 smoke 保持通过。
- `LANGUAGE.md` / `STDLIB.md` 去掉 `.ixlib` 口径；退役理由：能力已被源码库超集覆盖，收敛单一形态。
- 挂账⑤重写为“包管理格式”：压缩包 + 源码 + 版本信息 + 嵌套依赖，触发条件为预编译分发/隐藏源码/多库版本需求。

### Added（WndProc 回调通路）

- `examples/21_winapi_callback.ix` 演示 Injex `fn` 作为 `WndProc` 注册、message-only 窗口与一条 `WM_USER` 消息；
  `winapi_callback_smoke.rs` 在 Windows native exe 实跑断言回调标记 `callback`，解释器/WASM 保持既有 extern 诊断。
- ISSUE-29 / ISSUE-30 关闭；窗口应用层完整 UI 与消息循环不在本轮范围。

### Added（repr(C) 布局）

- 新增 `#[repr(C)]` 属性与 MSVC x64 C 布局：字段声明顺序、自然对齐、尾部补齐到整体对齐；
  嵌套 `repr(C)` struct 递归取自身布局。未标注类型保持 Injex 规范槽位。
- IR 单测覆盖尾部 padding 2 例与嵌套 struct 2 例，断言字段偏移与 `size_of` 一致。
- `explicit align(N)` / 非 repr struct 传 extern 均按中文诊断拒绝，挂账见 ISSUE-32。

### Added（FFI 第二轮设计文档）

- 新建 `docs/FFI.md`：extern、函数值传参与 `#[repr(C)]` 三合一总纲。
- `docs/LANGUAGE.md` 新增函数值与 `#[repr(C)]` 节：顶层 `fn` 作为裸 C 函数指针、签名不匹配诊断、
  MSVC x64 C 对齐规则与未标注 `repr(C)` 禁止传 extern 的红线。
- `KNOWN_ISSUES.md` 更新 ISSUE-29/30 为设计已落文档，ISSUE-31 顺延，新增 ISSUE-32/33/34
  （显式 align、闭包捕获传 FFI、内部一等函数值）挂账。

### Changed（WinApi 第一期收口）

- 统一 WinApi 撤载警告为逐字节一致文本：`injex: 警告: WinApi 原语 '<name>' 仅 Windows native exe 支持，已取消调用`；
  `winapi_smoke.rs` 现在断言解释器、WASM 与非 Windows native 的警告文本和后续 stdout 完全一致。
- 非 native `extern fn` 诊断改为 `extern fn 仅 native 后端支持：...；当前后端：...`，`extern_fn_smoke.rs` 同步锁住。
- 新增 ISSUE-31：宽字符/W 系列 API 与 UTF-8/UTF-16 编码转换挂账；第一期 demo 仅 ANSI 字符串指针、仅 ASCII。

### Added（WinApi 第一期）

- 新增 `extern fn` 顶层声明与标量/字符串指针调用，仅 native exe 承诺实际调用；
  解释器、WASM、ELF、Mach-O 在 IR 阶段给中文诊断 `extern fn 仅 native exe 后端支持：...`。
- 新增 `examples/19_extern_message_box.ix` 作为 MessageBoxA 手动 demo（自动化只构建、不运行）；
  `examples/20_extern_get_std_handle.ix` 与 `extern_fn_smoke.rs` 覆盖 native 实际调用与非 native 拒绝。
- `ext/windows/winapi` 的 `available!` 探测与撤载行为继续三端对拍；窗口第二期入场券（函数值/闭包、
  C ABI 结构体布局）登记为 ISSUE-29 / ISSUE-30。

### Added（源码库导出面扩展）

- 源码库导出面从顶层 `fn` 扩到 `struct` / `class` / `impl` / `type` / `const`，统一以 `库名::名字` 注入；
  库内引用同步改写，消费者可用 `lib::Type { ... }`、`let x: lib::Type`、`lib::CONST` 与限定 impl 方法。
- 本地同名符号优先：库整体跳过并给事实性警告，列出冲突名与“已跳过该库”，不附手工建议。
- 新增 `source_lib_exports_smoke.rs`：导出 struct 构造/字段读/impl 方法/const 三端一致，并覆盖本地优先警告。

### Added（WinApi 轮）

- 阶段 A 澄清：纯标量 + `i64` 句柄调用不卡布局 v2；WinApi 库用宏库足够（调用做成编译器内建原语），
  不需要 `.ixlib` 格式 v2。结论见 `docs/EXT_LIBRARIES.md`。
- 新增最小 FFI 原语 `ffi_winapi_available` / `ffi_win_get_std_handle` / `ffi_win_message_box_a`：
  Windows native exe 实际调用 Win32 并链接 `user32`/`kernel32`；解释器、WASM 与非 Windows native
  警告并返回撤载值，不执行 Win32 调用。
- 新增 `libs/ext/windows/winapi.ix`（`import "ext/windows/winapi";`）与 `examples/18_winapi_probe.ix`；
  `winapi_smoke.rs` 对拍三端行为表：native exe 调用，其他端撤载。
- `KNOWN_ISSUES.md` 登记 ISSUE-28：ext 系列单后端承诺为有意收窄，后续 extern/ABI/格式 v2 挂账。

### Changed（libs 分类收敛）

- **`dll.ixlib` 退役**：删除 `tests/libsrc/dll.ix`、4 个 dll 单库 smoke 与示例 12–16；
  “推出 dll 相关 API”仅登记为后续方向，本轮不新增 API 面。
- **纯宏库统一归入 `libs/macro/`**：`math/str/intutil/vec/fmt/text` 与既有 `sort/simpletable/plans/stream/protocol`
  全部按实现形态归位；`string` 因类型关键字冲突改名为 `str`，命名空间为 `str::`。
- **分层 import**：支持 `import "macro/math";`，库名路径保留层级，包名与缓存名取叶子段；
  搜索顺序为 `--lib-path` > 工作目录 > 二进制相对 `libs/` > 全局缓存；未命中给 IR 阶段中文诊断并列搜索路径。
- **发布产物预构建 libs**：四个 release job 均把 `libs/macro/*.ix` 预构建为 `pkg/libs/macro/*.ixlib`；
  解压后从不同工作目录零配置 import 三端 smoke 验证。
- 新增 `stdlib_zero_config_smoke.rs`；`first_batch_libs_smoke.rs` 与 `maths_lib_smoke.rs` 改为分层 import 与
  `libs/macro/` 路径。库装载单测覆盖分层名、二进制相对 `libs/` 与非法路径名拒绝。

### Added（设计拍板）

- ⑥ 隐式转换表（ISSUE-23）完成设计拍板并已实施：声明式 `implicit_to`、同符号窄→宽、不链式、
  候选清单歧义报错与三端对拍口径。实施微调（parser 产出带 `implicit: true` 的 AST Cast、IR 校验直接边并登记物理类型、
  调度简化为精确匹配 > 直接边两层）见 `docs/CUSTOM_SCALAR_DECISIONS.md` 第 1c 项细则 5 实施注。

### Added（标准库批次 4：文档同步）

- `docs/STDLIB.md` 补全函数清单：签名、语义、三端口径与所在 `.ixlib` 子模块，并登记批次 0 盘点表、
  三端对拍索引与 5 项挂账（格式 v2、函数值/闭包、泛型、通用 format、循环依赖/版本/作用域）。
- `docs/LANGUAGE.md` 第 6 节改为 `import` / `.ixlib` 语法：替换过期的 `use` 描述，登记 `build --lib`、
  `--lib-path`、`lib::macro!(...)` 与三端装载口径；网站按任务书不动，等待用户拍板。

### Added（标准库批次 3：格式化最小版）

- `dll.ixlib` 新增 `format_0/1/2/3!`：`{}` 占位符按顺序逐个替换，最多 3 个值，不修改 `print` 语法。
- 值先经 `fmt_i32/i64/u8/f64/bool!` 转字符串；自定义类型用 `fmt_hook!(v)` 调用既有 `__fmt__` 方法，
  不新开钩子特性。超限占位符数按任务书挂账，不在此批扩张。
- `stdlib_format_smoke.rs` 三端对拍：纯文本、内建值、bool 与自定义 `__fmt__` 四类样例输出一致。

### Added（标准库批次 2：容器工具）

- `dll.ixlib` 新增 `vec_reverse_i32!(v)`、`vec_contains_i32!(v, x, out)`、`vec_index_of_i32!(v, x, out)`，
  仅用既有 `Vec.get/set/len` 与循环模板，不支持函数值/闭包，三端逐项对拍。
- `map/filter/reduce` 按任务书前置检查砍掉：当前语言无函数值传参，硬做会牵出语法设计拍板；
  挂账等待用户拍板。既有 `stream.ixlib` 的固定模板宏不重复造。
- 泛型版 `Vec<T>` 容器工具同样挂账（需泛型/类型系统升级）。

### Added（标准库批次 1：纯函数）

- `dll.ixlib` 补齐 math / string / intutil 纯函数宏：`math_abs/min/max/pow/sqrt/floor/ceil/round/sign`、
  `str_len/substring/concat/trim/upper/lower/contains/replace/split/join/starts_with/ends_with`、
  `int_to_string/int_parse/int_parse_i32/i64/f64/int_abs`。全部沿用现有内建与语句模板，不新增内建或 dispatch。
- 需要循环/边界检查的宏沿用既有 `stream.ixlib` 输出变量模板（`dll::f!(..., out)`），避免新语法面。
- `stdlib_pure_smoke.rs` 三端逐函数对拍：`13_stdlib_pure.ix` 覆盖 27 项正例，`14_stdlib_pure_neg.ix` 覆盖
  `abs(i32::MIN)`、非数字 parse、substring 越界三类负例，错误统一走可 catch 的 `InvalidArgument`，不外泄 LLVM/WASM 校验原文。

### Added（标准库批次 0：盘点与 .ixlib 骨架）

- 新增 `docs/STDLIB.md` 基线盘点表：按实现/测试/docs 三态登记现有内建函数、源码库宏与待增量项。
- 登记既有 `.ixlib` 等价机制（`import "lib"; lib::macro!(...)` + `injex build --lib`），沿用现有装载链，
  不新增库语法或 dispatch。新增最小根库 `tests/libsrc/dll.ix`（构建为 `dll.ixlib`，宏名前缀 `math_/str_/int_`
  登记子模块族）与消费样例 `examples/12_stdlib_root.ix`。
- `stdlib_root_lib_smoke.rs` 三端对拍：解释器、原生、WASM（pkg）均经 `--lib-path` 装载 `dll.ixlib` 并输出一致。
  manifest 子模块元数据与 `.ixlib` 可执行函数体按格式/ABI 拍板红线登记挂账，不实施。

### Added（自创标量类型 ⑥：隐式转换声明表）

- **`implicit_to` 声明与校验**：`type U12 = scalar(bits: 12, signed: false, implicit_to: [U16, U34]);`
  支持前向引用；自转换、重复目标、未知目标、跨 signed/unsigned 边界与非更宽目标编译期拒绝，
  自环/环一并拒绝。只保留直接边，不传递展开。
- **候选选择与三端同源**：精确匹配 > 直接边两层调度；多候选直接边并列编译错并列出候选签名/目标。
  parser 产出带 `implicit: true` 的 AST Cast 供解释器与 IR 同源执行，IR 校验直接边并登记
  `Instr::Cast { op: CastOp::ScalarToScalar { from, to } }`，native/wasm 只执行已选定 Cast。
  跨 32/64 物理边界按源形状裁剪 → 符号/零扩展 → 目标形状裁剪，三端逐字节一致。
- **回归**：新增 `custom_scalar_implicit_cast_smoke.rs`（8 项：升位/跨边界、二元直接边、`as` 优先、
  两类歧义候选清单、不链式、`U12 + 5` 漂移回归、声明校验）与 IR 单测
  `implicit_scalar_edge_lowers_cross_boundary_cast`；ISSUE-23 关闭。

### Fixed（Vec 下标类型）

- **`Vec.get/set` 下标统一为 `i32`**：`i64` / `u8` 等非 `i32` 下标在 IR lowering 阶段明确编译错，
  诊断统一为 `Vec 下标必须是 i32，发现 i64/u8；元素类型与下标类型无关`，不含 LLVM 校验原文，也不再夹带手工修正建议。
  新增 `vec_get_oob_smoke.rs` 负例（run / native build / wasm build 三路一致拒绝 `0i64` / `0u8`）与
  修正版全 `i32` 求和闭环（裸字面量默认 `i32`、`len()` 返回 `i32`、下标 `i32`，三端输出 `10`）。

### Fixed（ISSUE-27：解释器 i64 算术）

- 解释器补齐 i64 `+ - * / %`、六种比较与一元 neg；IR 为 i64 运算登记正确结果类型，
  wasm 按 `operand_ty` 分派 i64 指令，native 发射层无需改动。新增 `i64_smoke.rs` 三端对拍
  （含全 i64 求和输出 `10`）与 i64/i32 混合负例。

### Changed（诊断文案）

- IR 错误只保留事实与语义说明；下标修正建议等手工提示统一登记 ISSUE-26，与 ISSUE-12 合并排期到未来的错误码 + span + suggestion 机制。

### Changed（自创标量类型：设计变更）

- **设计变更：引入自创标量类型（推翻 v0.4「不引入 type 关键字」决策）**。原 `LIB_DESIGN.md:280-281`
  决定自定义类型只复用 struct、不引入 type；本轮为支持"指定 bit 宽 + 自定义运算/转换/输出"改为新类型类别，
  引入 `type ... = scalar(bits, signed)` 声明。旧 struct 程序不受影响（纯增量语法）；`std_types` 别名仍保留。
  `type` 右侧语法保留两种形态（别名 vs `scalar`），并预留将来聚合视图（aggregate view）扩展位；
  完整拍板结论见 `docs/CUSTOM_SCALAR_DECISIONS.md`。

### Added（自创标量类型 ①：type 声明 + 自定义后缀字面量）

- **`type` 声明与后缀字面量（语法层）**：`type U12 = scalar(bits: 12, signed: false);` 可作为顶层声明解析；
  `100u12` / `-5i7` 等 `uN`/`iN` 后缀词法化为 `IntCustom`、语法化为 `CustomLit`；`u8`/`i64` 既有后缀行为不变，
  非法后缀（如 `100u8x`）回滚为"数字后紧跟标识符"的既有报错。新增 token 码值 `KwType=66`、`IntCustom=67`；
  `scalar`/`bits`/`signed` 按普通标识符解析，不额外占用码值；`.ixlib` token 往返测试覆盖新码值（不 bump 格式）。
- **第①步语义边界**：bit 宽/符号性暂只保存在 AST 类型声明中，`CustomLit` 在 IR / 解释器按 i32 物理承载；
  掩码布局、`size_of` 语义与类型身份留待后续步骤。新增 `custom_scalar_step1_smoke.rs`：类型声明/后缀字面量、
  全局常量初值、内建后缀不变、非法后缀拒绝，以及解释器 / 原生 / WASM 三后端输出对拍。

### Added（自创标量类型 ②：升位存储 + 掩码 + `size_of` 逻辑值）

- **逻辑 bit 宽语义**：`type U12 = scalar(bits: 12, signed: false);` 的 bit 宽定义值域——无符号字面量按低 N 位
  掩码裁剪，有符号再按第 N 位符号扩展；物理统一以 i32（≤32 位）/ i64（>32 位）承载，三后端共用同一口径，
  不引入物理 iN 或 ABI 分裂。负号字面量（如 `-5u12`）同样按位宽裁剪，避免后端间 `4091` / `-5` 分歧。
- **`size_of` 逻辑值**：自创标量返回 `ceil(bits/8)` 逻辑字节（`U12`→2、`I7`→1、`U40`→5），
  物理槽 4/8 字节不暴露；struct 含自创标量字段仍按原规范槽位布局（该 struct 的 `size_of` 不变）。
  `sizeof_smoke.rs` 的既有一致性回归保持通过。
- **校验与回归**：声明要求 bit 宽 1..=64，拒绝重名、与 struct 同名、同 bit 宽+符号性的重复后缀声明；
  未声明的后缀在求值/降级时报错。新增 `custom_scalar_step2_smoke.rs`：掩码、`size_of`、
  i64 物理承载、struct 字段与三后端对拍。

### Added（自创标量类型 ③：运算 dispatch + 白名单扩展）

- **类型类别谓词**：运算符脱糖的"自定义类型"集合从 struct 扩为 struct ∪ 自创标量；`impl U12 { ... }`
  可被 `+ - * / == != < <= > >= % -x x[i]` 白名单运算符脱糖调用，`is_struct` 谓词改为 `is_custom_type`。
- **白名单扩 `!= <= >= %`**：`Operator` / `method_name` / `operator_for_binop` 三张表同批加入
  `ne` / `le` / `ge` / `mod`；缺方法时错误给出 `p != 1` 等用户写法。`&& ||` 保持挂账
  （短路=控制流，与纯函数运算体前提冲突）；`=` 不属于可重载运算。
- **回归**：新增 `custom_scalar_ops_smoke.rs`，覆盖 13 个运算符在自创标量上的 dispatch 与三后端对拍，
  以及新白名单运算符的诊断文案。

### Added（自创标量类型 ④：位运算 token 全链路）

- **语法层**：lexer 新增 `& | ^ << >>` 五个 token（码值 68–72，追加不 bump `.ixlib`）；`&& ||` 保持原码值 41/42
  与短路语义；parser 新增五个 `BinOp` variant 与优先级（按位或 < 异或 < 按位与 < 比较 < 移位 < 加减 < 乘除）。
- **三后端**：IR 新增对应 `BinOp`，native LLVM 用 `and/or/xor/shl/算术 shr`，WASM 用 `i32.and/or/xor/shl/shr_s`，
  解释器按 i32 物理宽度求值（移位计数按 mod 32），输出逐位一致。
- **自创标量**：五个运算符同批进白名单，映射 `and/or/xor/shl/shr` 方法，`impl U12` 可被脱糖调用；
  缺方法时错误给出 `p & 1` 等用户写法。新增 `bitwise_smoke.rs`：内建与自创标量各 5 个运算符的三后端对拍、
  优先级、短路运算符不回归及诊断文案。

### Added（自创标量类型 ⑤：`__fmt__` 钩子 + struct 默认格式）

- **`__fmt__` 钩子**：`impl T { fn __fmt__(self) -> string { ... } }` 为保留方法（签名不符直接报错）；
  `print` 参数在 parser 脱糖为字符串调用，落到既有 `ix_print_str`，native / WASM 零新增打印 helper。
- **struct 默认格式**：struct 无显式 `__fmt__` 时，IR 内联输出 `{field: value, ...}`（字段值复用既有
  `ix_print_*` helper，支持嵌套 struct），解释器同步格式化，抹平此前 interp 能打印而 exe/pkg 不能的差异。
- **自创标量强制声明**：自创标量必须显式声明 `__fmt__` 才能 `print`，否则解析期报错；输出形式属用户语义。
  新增 `fmt_smoke.rs`：默认格式 / 显式 `__fmt__` / 自创标量的三后端对拍与两类拒绝用例。

### Added（自创标量类型 ⑦：wasm fuel）

- **wasm/.injx 燃料预算**：runtime 用 wasmtime 51.0.1 的 `Config::consume_fuel(true)` +
  `Store::set_fuel(N)`（该版本没有 `add_fuel` API）；实例化阶段用较小的 `INIT_FUEL`，实例化完成后
  设为 `INJEX_FUEL` 环境变量指定的预算（默认 1,000,000,000）。死循环触发 `Trap::OutOfFuel`，
  由 runtime 输出 `Uncaught OutOfFuel: fuel 耗尽（疑似死循环）` 并以退出码 1 结束。
- **后端能力差异**：解释器 fuel 与原生 watchdog 按拍板继续挂账；深递归栈溢出不在 fuel 覆盖范围。
  新增 `wasm_fuel_smoke.rs`：正常程序三端对拍 + 仅 wasm 端 fuel 耗尽断言。

### Added（自创标量正式化：运算符返回规则 + 显式 `as`）

- **同标量运算回卷**：运算符两侧必须是同一自创标量类型；非比较运算结果按目标标量位宽掩码回卷
  （`4095u12 + 1u12 == 0`），位运算按位宽掩码、`shl` 溢出位丢弃；比较/eq 方法必须返回 `bool`；
  unsigned 标量的一元 `-` 编译错。标量 × 内建整型无隐式混合，须写 `as`。
- **显式转换 `x as T`**：新增 `KwAs` token；仅内建整型（`i32/u8/i64`）↔ 自创标量，按位模式截断/符号扩展，
  不进入重载、不是函数、不抛运行时错误。扩展既有 `CastOp`，解释器与 native / WASM 三端同语义；
  标量 ↔ `f64`/`string`/struct/class 及标量间无声明转换均编译期拒绝。
- **边界不变**：不实施 ⑥ 隐式转换声明表；`size_of` 仍返回逻辑字节数，FFI / 布局 v2 立场不变。
  `custom_scalar_ops_smoke.rs` 扩为 7 项三端对拍与负例。

### Added（platform-macos 节 2：macOS symbiosis 真实系统调用）

- **平台后端分层**：系统调用集中到 `crates/injex-std/src/backend/platform/{linux,windows,macos,unsupported}.rs`，
  `lib.rs` 只保留权限/句柄门控；`h.stat()` 实现也从解释器/runtime 的 `/proc` 硬编码迁入 std，
  解释器 / IR / runtime 不再写平台条件。
- **macOS 宿主 API**：`host::list` 用 libproc；`host::attach` 用 `proc_pidinfo` 校验并要求 root；
  `h.stat()` 返回 `pid/state/name` 字段化描述；`mem::read` 用 `task_for_pid` +
  `mach_vm_read_overwrite`；`mem::write` 用 `mach_vm_protect` 临时放开保护 +
  `mach_vm_write` 并恢复原保护；`host::spawn` 用 `posix_spawn`。非 root attach 返回
  `PermissionDenied`（message 含 `requires root`）；`inject::library` 仍因 SIP 返回
  `UnsupportedPlatform`，无计划支持。
- **CI / 文档**：移除一次性 `macos-probe` job，两个 macOS job 改为验证权限拒绝、非 root
  `requires root`、SIP 边界、root 全链路与 Mach 真实读取；新增 `docs/SYMBIOSIS.md`，
  更新 README 平台矩阵、`BUILD_MACOS.md`、`LANGUAGE.md`、`OVERVIEW.md`、`KNOWN_ISSUES.md`。

### Added（platform-macos 节 1：CI 验证 + Mach-O 后端）

- **`-m macho`**：`CodegenTarget::MachO` 与 CLI `BuildMode::MachO`（命令行值 `macho`）。LLVM triple 与
  target machine 的架构由 `std::env::consts::ARCH` 决定（aarch64 / x86_64），不再写死 x86_64；
  macOS 用 clang 与 `-Wl,-no_pie` 链接，未捕获异常仍经 `fprintf(stderr, ...)` 上报。
- **macOS 友好错误路径**：新增内置异常 `UnsupportedPlatform`；macOS 上 `host::list`、`mem::read`、
  `mem::write` 在权限授予后返回该异常（消息含「macOS 支持在节 2」），`inject::library` 因 SIP 限制
  明确拒绝且不记为缺陷。权限检查仍先于平台能力检查。
- **CI / 发布**：新增 `macos`（`macos-latest`, ARM64）与 `macos-intel`（`macos-15-intel`, x86_64；
  `macos-13` 已退役）job，
  覆盖 build/test/clippy、Mach-O 端到端、WASM 一致性与异常三后端护栏；release 扩展为 Linux /
  Windows / macOS ARM64 / macOS x86_64 四个附件。
- **文档**：README 新增平台支持矩阵；新增 `docs/BUILD_MACOS.md`；更新 `LANGUAGE.md` /
  `OVERVIEW.md` / `KNOWN_ISSUES.md`。

### Fixed（v0.4 清债：ISSUE-4 / ISSUE-5）

- **ISSUE-4 空 Vec 上下文类型推断**：`lower_expr_expected` 把 `let` / `return` / 调用实参的期望类型传入
  空 Vec 字面量 lowering，空 `[]` 按上下文推断元素类型；无上下文时明确报错（消息含「宏展开」「无法推断」
  及 `宏调用链`），不再静默回退为 `Vec<I32>`。新增 `tests/macros_vec_infer.ix`，解释器与 WASM 输出一致。
- **ISSUE-5 原生后端异常**：LLVM 后端用全局错误槽（flag/type/value/name/msg/match_bits）配合 IR 已有的
  `IsError`/`CondBr` 分派实现异常传播——即所选全局状态/跳转方案的具体落地，不使用 libc `setjmp/longjmp`
  栈展开。支持 `SetError`/`IsError`/`ClearError`/`ErrorMatches`/`BindCaught` 与 `Throw`/`Rethrow` 占位返回；
  `main` 通过 `fprintf(stderr, "Uncaught %s: %s\n")` 上报未捕获异常并返回 1。EXE 目标用
  `__acrt_iob_func(2)` 取 stderr（MSVC UCRT 不导出同名全局符号），ELF 仍加载全局 `stderr`。
- **宿主 API 默认拒绝**：原生后端为 `injex_std::API_PERMISSIONS` 全部生成 stub，写 `PermissionDenied`
  错误槽并附与解释器/WASM 相同的权限说明消息。
- **CI / 基准**：新增 ELF 与 Windows `-m exe` 两处异常验收；新增 `tests/exceptions_native.ix` 与
  `tests/bench/exception_baseline.ix` / `exception_hotpath.ix`（try 正常路径热路径微基准，实测约 3.4%，
  低于 5% 阈值）。`-m macho` 不在本阶段范围。

### Added（v0.5：L1 转译器 + injex check）

- **`injex check`**：只做词法、语法与静态语义校验，不执行程序、不生成任何产物；复用 Lexer 与
  `IxParser.parse_program()`，统一错误格式 `文件:行:列: 类别: 描述`。
- **`injex-transpile` crate**：受限 C / Python L1 子集 → 统一 `TransNode` → `.ix` 文本；两个语言前端
  独立词法/语法分析，转译器不依赖 injex lexer/parser，产物可直接通过 `injex check`。
- **`injex transpile` 子命令**：单文件 `transpile <file> -o <out.ix> [--lang c|python]`（语言可省略时按
  扩展名推断）与目录批量 `transpile <dir> -o <outdir> --lang c|python`（保留相对路径，生成 `report.md`）。
- **TODO 不静默丢弃**：不可转译语法输出 `// TODO(transpile): [L行号] 原代码 — 原因` 注释，并计入逐文件
  统计与报告明细。C 覆盖浮点字面量、`float`/`double`、指针、不支持的 `printf` 格式符；Python 覆盖
  `class`/`import`/`try`/`lambda`、缩进不一致等。
- **映射实现**：C 类型/函数/变量/if/while/for（`i++`）/printf→print；Python 类型推断、def/return、
  if/elif/else、while、for range、f-string/print 多参数；`print(...)` 空格连接多参数输出一行。
- **测试/CI**：C、Python 各 4 个 fixture（3 个正常 + 1 个 TODO），转译后 `injex check` 通过、
  `injex run` 输出与预期一致；CI 新增独立 `transpile` job 验证 check/run/report 统计。
- **文档**：新增唯一权威映射表 [`docs/TRANSPILE.md`](docs/TRANSPILE.md) 与根目录 `README.md`；
  更新 `OVERVIEW.md`（v0.5、九个 crate、check/transpile）、`PROGRESS.md`、`CHANGELOG.md`。

### Added（v0.4 阶段 3：权限类化 + 模块自定义权限/异常类）

- **内置权限类**：`PermissionClass` 成为 `injex-std` 的权威权限身份；`PermissionSet` 改为内置类集合与
  `extra` 自定义权限集合，所有授权写入收敛到 `grant` / `grant_extra`，默认空集即全部拒绝。
- **`extra` 通道**：CLI `--allow` 兼容旧权限名并支持 `<库名>.<权限名>`；manifest 写出/解析
  `[permissions].extra`；runtime 加载时按库导出清单校验，未知或未导出权限直接拒绝运行。
- **`permission` 语法**：顶层 `permission NetProxy { }`；拒绝重名与内置名 `ProcessRead` / `Inject` /
  `Network` 重定义；本阶段无继承、组合、参数。
- **库权限元数据**：库 manifest 增加 `[permissions].defined` 与 `[exports].permissions`；导出集合必须是
  定义集合子集；runtime 从 `.injx` 包内 `lib/*/manifest.toml` 填充权限注册表。
- **跨库异常类**：以静态链接模拟夹具验证库侧 `class ProxyError : Error` 抛出、使用者按具体类或 `Error`
  捕获，解释器与 WASM 输出一致；异常不参与权限检查。
- **文档/安全**：新增 `SECURITY.md` 威胁模型与授权入口清单；更新 `INJX_FORMAT.md` / `LANGUAGE.md` /
  `OVERVIEW.md` / `PROGRESS.md`；CI 增加跨库异常与 `extra` 权限验收。
- **ISSUE-6**：`.ixlib` 开场必须先比较“宏是否进库”的 a/b 方案，已写入 `KNOWN_ISSUES.md`；本阶段未开始
  `.ixlib`，也未选择方案。

### Added（v0.4 阶段 2：声明宏）

- **`macro_rules!`**：顶层宏定义、全局唯一命名、按书写顺序匹配的规则；
  宏定义不进入最终 AST，展开是纯编译期行为。
- **片段说明符**：`expr` / `ident` / `literal` / `ty` / `stmt`；支持 `$($x),*` 重复、
  嵌套宏调用，递归上限 64 层，超限报友好错误。
- **展开时机**：AST 生成后、struct 校验与调用归一化之前；展开产物重新进入校验流程，
  编译错误附 `宏调用链`，指向展开后代码与调用点。
- **零后端改动**：IR/解释器/WASM/codegen 不感知宏；`tests/macros_basic.ix` 验证解释器与 WASM 输出一致。
- **测试/CI**：新增未定义宏、无匹配规则、递归超限、展开后类型错误四个 fixture；
  `docs/LANGUAGE.md` 新增声明宏章节。宏导出/跨库共享暂不做。

### Added（v0.4 阶段 1：异常机制）

- **内置异常类**：prelude 预置 `Error` 及 `PermissionDenied` / `ProcessNotFound` /
  `InvalidHandle` / `NotImplemented` / `Io` / `InvalidArgument`，用户不可重定义。
- **用户异常类**：`class NotFound : Error { code: i32, }`；只允许单继承 `Error`，
  `Error.message` 平铺到子类；异常子类保持普通 class/Copy 语义，`impl` 继续可用。
- **`throw` / `try` / `catch`**：`throw` 静态类型必须是 `Error` 或其子类，throw 后不可达有警告；
  catch 按书写顺序匹配，`Error` 兜底，捕获变量是副本。
- **错误槽后端**：IR 新增异常指令/终止符；WASM 使用固定错误槽 + 异常函数状态机发射器，
  支持嵌套 try 与未匹配异常的逐级回退；runtime/CLI 对未捕获异常统一输出
  `Uncaught <类型名>: <message>` 并以退出码 1 结束。
- **宿主错误异常化**：`injex-std` 错误类别映射为同名内置异常；权限检查仍先于系统调用，
  权限拒绝测试已迁移为可 catch 的异常断言。
- **测试/CI**：新增 `exceptions_basic` / `exceptions_uncaught` / 两个异常编译期错误 fixture；
  CI 覆盖解释器与 WASM 输出/退出码一致性、权限拒绝异常与 throw 静态校验。
  `docs/LANGUAGE.md` 新增异常章节。原生后端当时暂不支持异常指令，需使用 `injex run` 或 `-m pkg`
  （该限制已在上方「v0.4 清债」中修复）。

### Fixed（v0.4 阶段 1）

- 修复 symbiosis 签名表硬编码 `Process = struct#0` / `Handle = struct#1` 的问题；
  prelude 新增异常类后改为按类型名解析 struct id，既有 struct/Vec/symbiosis 测试无回归。
- 修复解释器未捕获异常被 CLI 附加 `运行时错误 at ...` 前缀的问题；现在与 WASM runtime 的 stderr 完全一致。

### Added（v0.4 阶段 0）

- **`class` 关键字**：`class X { ... }` 与 `struct X { ... }` 完全等价，均解析为 `StructDef`；
  `impl X`、字段访问、Copy 语义与三后端行为一致。`class` 仅表达未来引用语义的推荐写法，
  当前不实现任何引用语义差异。回归测试 `tests/class_interop.ix`（解释器/WASM/原生三路径一致）。

### Fixed（v0.4：清偿三项已知缺陷）

- **`print(i64)` 不再截断到低 32 位**：IR `lower_print` 移除 `CastOp::I64ToI32`，i64 直接分派到
  `ix_print_i64`；LLVM 用 `printf("%lld")`，WASM 新增 `print_i64`（i64 逐位转换，正确处理 i64::MIN、i64::MAX）。
  回归测试 `tests/print_i64.ix`（`2^32+1`、`i64::MAX` 等）。
- **WASM `Vec.push` 支持扩容**：`len >= cap` 时按倍增策略（cap 0→4，否则 ×2）从 VEC_SP bump
  分配新数据区，`memory.copy` 拷贝旧元素并更新 `{ptr,len,cap}` 描述符，再写入新元素；不再越界写入。
  回归测试 `tests/vec_grow.ix`（i32/i64 元素跨多次扩容，解释器与 WASM 一致）。
- **原生后端支持 struct / Vec**：`-m elf/exe` 不再要求改用 `-m pkg`。struct 实例与 Vec 数据区由
  `malloc` 分配，字段偏移按 x86_64 ABI 重算（指针/i64 8 字节对齐），Copy 用 `memcpy`；
  Vec 描述符为 `{ptr:i64, len:i32, cap:i32}`（16 字节），`push` 分配新数据区并更新描述符。
  函数签名使用真实参数/返回类型，struct/Vec 走 64 位指针。回归：五个 ELF 用例在 Linux 实机链接运行，
  与解释器/WASM 输出一致；CI `native-backends` 新增验收。
- 三项修复均保持解释器 / WASM / 原生三路径一致；`KNOWN_ISSUES.md` 对应项标记为已修复。

### BREAKING（v0.3 阶段三：Vec\<T\> / i64 / symbiosis 结构化重构）

- **旧 symbiosis API 全部移除，无兼容层**：`host::list()` 不再返回 `"pid|name"` 文本，改为 `Vec<Process>`；
  `mem::read` 不再返回 hex 字符串；`mem::write` / `host::spawn` 不再返回/接受 i32 句柄。
- 新 API：`host::list() -> Vec<Process>`、`host::attach(i64) -> Handle`、`host::spawn(string) -> Handle`、
  `h.stat() -> string`、`h.read(i64,i64) -> Vec<u8>`、`h.write(i64,Vec<u8>)`、`inject::library(Handle,string)`。
  `Handle` 为不透明 struct，禁止字面量构造（类型即权限凭证）。
- 地址/句柄/长度统一升级为 i64；i64 类型本阶段启用（`0i64` 字面量 + 上下文推断）。

### Added（v0.3 阶段三）

- **Vec\<T\>**：动态数组，字面量 `[...]`，内置 `len/get/push/set`，引用语义；T 限定标量/struct/嵌套 Vec。
  WASM 后端用 `{ptr,len,cap}` 堆描述符 + i64 感知的内存布局；解释器用共享数据。
- 预置 struct `Process` / `Handle`；`Handle` 不透明编译期校验。

### Added（v0.3 阶段二：impl 方法与 self）

- **impl 块**：顶层 `impl StructName { fn ... }`，方法绑定到同文件已定义 struct
- **方法 / 关联函数**：`self` 按值传递（Copy 语义），`self.field` 读写、`self.method()` 互调、`return self` 合法；
  关联函数用 `Type::func()`，方法用 `obj.func()`，误用 `::`/`.` 编译期友好报错
- **归一化架构**：parser 校验后将方法调用改写为对修饰名（如 `__impl_Counter_get`）的普通调用，
  IR/解释器/WASM 全复用普通函数路径，端到端一致
- **测试**：`tests/struct_methods.ix`（双路径一致）+ 3 个调用错误 fixture；CI 新增验收

### Added（v0.3 阶段一：struct + u8）

- **`u8` 基础类型**：`Nu8` 字面量、上下文推断、`u8_to_i32` / `i32_to_u8` 显式转换（无隐式转换）
- **struct 定义与构造**：顶层 `struct Name { field: Type, ... }`，结构体字面量 `Name { ... }`，
  字段访问 `obj.field` 与字段赋值 `obj.field = value`
- **Copy 语义**：赋值/传参/返回值均深拷贝 struct；禁止递归定义（编译期带行列号报错）
- **WASM struct 后端**：线性内存 bump 分配器（每字段 4 字节对齐），`FieldAccess` 为 `i32.load(base+offset)`；
  解释器与 `-m pkg` 行为一致
- **测试**：`tests/struct_basic.ix`（双路径输出一致）+ 3 个编译期错误 fixture；CI 新增对应验收

### Changed

- 原生后端已支持 struct/Vec（见上方 v0.4 Fixed），旧的“请使用 `-m pkg`”回退报错已删除

### Added

- **symbiosis 真实实现**：四个占位 API 全部实现，均在任何系统调用前先做权限与句柄检查
  - `host::spawn(path) -> i32`：启动进程并返回句柄（`std::process::Command`）
  - `inject::library(handle, path)`：Windows 下经 `VirtualAllocEx` / `WriteProcessMemory` /
    `CreateRemoteThread(LoadLibraryW)` 加载库；Linux 返回明确的不支持错误
  - `mem::write(handle, addr, data)`：Linux `/proc/<pid>/mem`、Windows `WriteProcessMemory`
  - `net::request(url) -> string`：明文 HTTP GET，含 chunked 解码（仅 `http://`，无 TLS）

### Changed

- symbiosis API 签名变更：`host::spawn` 返回句柄；`inject::library` 接受句柄 + 路径；
  `mem::write` 数据参数改为字符串；`net::request` 返回响应字符串
- WASM host ABI 相应更新：runtime 新增从线性内存读取字符串槽的辅助函数

### Fixed

- `net::request` 的 HTTP chunked 传输编码此前会把分块长度泄漏到响应体，已实现解码

## [0.2.0-beta.1] - 2026-12-12

Beta 预览版：加入 `.injx` 包 OS 限制与 10 个示例脚本；已发布至
https://github.com/feng-kc/injex-beta/releases/tag/v0.2.0-beta.1 （prerelease），
附 `injex-beta-syntax-and-examples.zip`（语法文档 + 10 个示例）。

### Added

- **OS 限制**：`injex build -m pkg --target-os <any|windows|linux|macos>` 将目标系统写入
  manifest `[target].os`；`injex-runtime` 在实例化前校验，系统不匹配时报错拒绝运行
- **`host::spawn(path)` 占位 API**：纳入 symbiosis `inject` 权限门控，供合法调试/自动化场景
  表达「启动进程」调用意图（v0.1 仅权限检查，返回 `NotImplemented`）
- **`examples/` 示例集**：10 个 Injex 示例脚本，覆盖基础语法、控制流、函数、symbiosis 权限等；
  内含 Windows 专属的「启动并注入 PowerShell」演示（占位 API，需 `inject` 权限）
- **beta release 归档**：随发布附带语法文档与示例脚本压缩包

### Changed

- 语言体验优化：manifest 生成改用结构化 `TargetOs` 类型（解析/显示/匹配集中到 `injex-std`），
  统一别名与错误信息，避免散落的字符串比较

## [0.1.0] - 2026-12-12

首个可用版本：实现 v0.1 全部四个阶段——词法/语法/解释器、IxIR + LLVM 原生后端、
WASM 后端 + `.injx` 包、带权限门控的 symbiosis 标准库模块。GitHub Actions CI 全绿。

### Added

- **阶段 0：项目骨架**
  - Rust workspace（8 个 crate）：`injex-lexer`、`injex-parser`、`injex-interp`、`injex-ir`、
    `injex-codegen`、`injex-cli`、`injex-runtime`、`injex-std`
  - CLI 子命令 `injex build <file> -m <elf|exe|pkg> [-o OUT]` 与 `injex run <file>`
  - 文档骨架 `docs/LANGUAGE.md`、`docs/INJX_FORMAT.md`

- **阶段 1：词法 + 语法 + 解释器**
  - 词法器：Token 类型、行列位置、行注释、字符串转义、带位置的词法错误
  - 解析器：AST、递归下降、运算符优先级、带行列号的语法错误
  - 树遍历解释器：变量、函数、参数与返回值、`if/else`、`while`、`print`、全部运算符；
    赋值 `=` 作为低优先级表达式以支持 `while`
  - 统一错误格式 `文件:行:列: 类别: 描述`

- **阶段 2：IxIR + LLVM 原生后端**
  - IxIR：SSA 风格虚拟寄存器 + 基本块 + 显式 `Br`/`CondBr`/`Ret`；AST→IR lowering
  - LLVM 后端（inkwell 0.11 / LLVM 19）：IR→LLVM IR→目标文件→clang 链接
  - `-m exe`：Windows PE 端到端；`main` 特判为 `i32 ()`，退出码正确
  - `-m elf`：Linux 上一键生成并运行（clang→gcc→cc + `-no-pie`）；Windows 上生成合法
    ELF 目标文件并给出链接指引；已在 Debian 12 实机验证

- **阶段 3：WASM 后端 + `.injx` 包**
  - IxIR→wasm32-wasi：结构化控制流重建（`if` 菱形 / `while` 回边）、虚拟寄存器映射为 WASM local
  - `print` 经 WASI `fd_write`：整数逐位转换（含负数/i32::MIN）、字符串数据段、bool 输出 `true`/`false`
  - `.injx` 包：ZIP(`manifest.toml` + `code/main.wasm`)，符合 `docs/INJX_FORMAT.md`
  - `injex-runtime`：wasmtime 51 + WASI preview1，读包→实例化→调用 `entry`
  - 端到端：解释器、原生、WASM 三种模式输出一致

- **阶段 4：symbiosis 标准库模块**
  - 冻结 API：`host::list()` / `host::attach(pid)` / `mem::read(handle,addr,len)`；
    占位 `mem::write` / `inject::library` / `net::request`（权限检查通过后返回 `NotImplemented`）
  - 统一错误类别 `Error::PermissionDenied`，消息指明缺失的 permission 字段，禁止裸 panic
  - 权限映射一次定型：`process_read`→list/attach/read，`inject`→write/library，`network`→request
  - 语法层：`a::b()` 路径调用；CLI `--allow <perm>`，写入 manifest `[permissions]`
  - WASM 后端把 6 个 host 函数作为 import；runtime 注册并按 manifest 鉴权，错误经 trap 传递
  - 解释器与 WASM 行为一致（CI 结构性验收）

- **CI**：`.github/workflows/ci.yml`（ubuntu-24.04）——build/test/clippy + 原生 ELF 端到端 +
  WASM 端到端 + symbiosis 四项验收，全部 job success

### Changed

- 构建产物默认输出到 D 盘（`.cargo/config.toml`），避免占用紧张的 C 盘；
  CI 用 `CARGO_TARGET_DIR=target` 覆盖 Windows 路径

### Fixed

- `.injx` 格式对齐规范：`manifest.json`→`manifest.toml`，`main.wasm`→`code/main.wasm`
- wasm-encoder 0.263 适配：类型段、MemArg、section 顺序、导出 `memory`
- WASM 整数/字符串/负数/bool 打印、函数签名、全局 slot 类型等多处后端缺陷
- Windows `main` 退出码错误、`ix_print_bool` LLVM verify 失败
- Linux ELF 链接（gcc/clang + `-no-pie`）、`link_executable` 跨平台选择
- CI：LLVM 19 安装源、LD_LIBRARY_PATH 空段、target-dir 跨平台、ELF 一键链接步骤
- WASM host 调用补参溢出破坏栈导致句柄错乱——精确补 4 个参数
- Windows 上 direct 运行 target 内 exe 报缺 `LLVM-C.dll`（0xC0000135）：将 LLVM bin 加入用户 PATH，并将该 DLL 复制到 target 目录作为双保险

[Unreleased]: https://github.com/feng-kc/injex-beta/compare/v0.2.0-beta.1...HEAD
[0.2.0-beta.1]: https://github.com/feng-kc/injex-beta/releases/tag/v0.2.0-beta.1
[0.1.0]: https://github.com/feng-kc/injex-beta/releases/tag/v0.1.0
