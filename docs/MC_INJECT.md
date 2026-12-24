# 史诗：MC 注入式辅助（仅 localhost）

> **纪律页首**：本项目仅用于**本机 localhost 测试**，不公开、不分发、不联网、不触及其他玩家或第三方系统。
> 每个功能轮**先做 localhost 守卫再碰逻辑**；守卫拒绝路径始终先于功能合入。
> 分支策略：`feat/mc-epic` 分支开发，每轮验收后合 `main`。

## 1. 架构：路线 B（外部 DLL 注入 + JNI 反射）

与路线 A（游戏 tick 注入 / mixin 字节码插桩）相对，路线 B 不修改游戏 jar、不进类加载器：

```
宿主 loader（本机手测，不进 CI）
  └─ CreateProcess(<local Fabric client javaw.exe>, CREATE_SUSPENDED)
  └─ VirtualAllocEx / WriteProcessMemory(注入 DLL 路径)
  └─ CreateRemoteThread(LoadLibraryA, dll_path)
       └─ 我们的 DLL：DllMain(DLL_PROCESS_ATTACH)
            └─ CreateThread(worker)   ← 避开 loader lock，不在 DllMain 内做 JNI/LoadLibrary
                 └─ GetModuleHandleA("jvm.dll") + GetProcAddress("JNI_GetCreatedJavaVMs")
                 └─ JNI_GetCreatedJavaVMs → 断言 nVMs == 1
                 └─ JNIInvokeInterface_.AttachCurrentThread → JNIEnv*
                 └─ JNINativeInterface_ 反射调 java.lang.System.out.println
                 └─ 写标记文件 + DetachCurrentThread
```

- 目标安装：`L:\mc\.minecraft\versions\26.1.2-Fabric_0.19.3`
- 产物：`injex build examples/33_jvm_attach.ix --dll`，依赖面仅 `KERNEL32.dll`。
- **localhost 红线**：所有游戏内功能（后续 KillAura 等）在激活前必须解析当前服务器地址，
  仅允许 `localhost` / `127.0.0.1` / `::1`；非本地拒绝、中文诊断、整体不激活。

## 2. JNI 函数指针表布局（本轮最难点：槽位偏移依据）

JNI 的 `JNIEnv` / `JavaVM` 不是导出符号，而是**函数指针表的指针**；只能通过 `JNI_GetCreatedJavaVMs`
（jvm.dll 的真实导出符号）取得 `JavaVM*`，再经 `JNIInvokeInterface_` 与 `JNINativeInterface_` 两张表间接调用。

**依据**：本机 JDK 25 头文件 `D:\Java25\include\jni.h`（`struct JNINativeInterface_` / `struct JNIInvokeInterface_`）。
x86_64 上每个槽位 8 字节，`槽位 N` 的字节偏移 = `N * 8`。

### 2.1 `JNIInvokeInterface_`（JavaVM 函数表）

**实测（JDK 25 / HotSpot）**：`JNI_GetCreatedJavaVMs(JavaVM **vmBuf, ...)` 写入 `vmBuf[0]` 的 `JavaVM`
是**双层句柄**：`JavaVM` → `JavaVM_.functions`（8 字节指针）→ `JNIInvokeInterface_` 函数表；
`AttachCurrentThread` 写出的 `JNIEnv` 同理（`JNIEnv_` → `functions` → `JNINativeInterface_`）。
实测 `fn[0..7] = [0,0,0,DestroyJavaVM,AttachCurrentThread,DetachCurrentThread,GetEnv,AttachCurrentThreadAsDaemon]`
与 `jni.h` 槽位一致。

Injex 用三层嵌套 `#[repr(C)] struct` 承接：`JavaVMSlot { vmobj: JavaVMObject }`、
`JavaVMObject { functions: JNIInvokeInterface }`；`vm.vmobj.functions` 解析为链式 `FieldLoad` +
`IndirectCall`。`let env_obj: *mut JNIEnvObject = env.envobj;` 经 `PtrFromStruct` 重定型为指针句柄，
避免 `copy_if_struct` 误把句柄当结构体拷贝（此为本轮修复的编译器真 bug）。

| 槽位 | 偏移 | 名称 | Injex 签名 |
| --- | --- | --- | --- |
| 0..2 | 0..16 | reserved0..2 | `i64`（填充） |
| 3 | 24 | DestroyJavaVM | `fn(i64) -> i32` |
| 4 | 32 | AttachCurrentThread | `fn(i64, *mut i64, *mut u8) -> i32` |
| 5 | 40 | DetachCurrentThread | `fn(i64) -> i32` |
| 6 | 48 | GetEnv | `fn(i64, *mut i64, i32) -> i32` |
| 7 | 56 | AttachCurrentThreadAsDaemon | `fn(i64, *mut i64, *mut u8) -> i32` |

### 2.2 `JNINativeInterface_`（JNIEnv 函数表，只列本批用到的槽位）

`AttachCurrentThread(vm, &env, null)` 把 `JNIEnv*`（即 `JNINativeInterface_*`）写入 `env`；
`JNIEnv` 在 Injex 中同样以 `#[repr(C)] struct` 承载，`env.slot_N(...)` 经 `IndirectCall` 调用。

| 槽位 | 偏移 | 名称 | Injex 签名 |
| --- | --- | --- | --- |
| 6 | 48 | FindClass | `fn(i64, *const u8) -> i64` |
| 23 | 184 | DeleteLocalRef | `fn(i64, i64)` (void) |
| 31 | 248 | GetObjectClass | `fn(i64, i64) -> i64` |
| 33 | 264 | GetMethodID | `fn(i64, i64, *const u8, *const u8) -> i64` |
| 61 | 488 | CallVoidMethod | `fn(i64, i64, i64, i64)` (void, x64 变参兼容) |
| 144 | 1152 | GetStaticFieldID | `fn(i64, i64, *const u8, *const u8) -> i64` |
| 145 | 1160 | GetStaticObjectField | `fn(i64, i64, i64) -> i64` |
| 167 | 1336 | NewStringUTF | `fn(i64, *const u8) -> i64` |

`System.out.println("injex-in-jvm")` 反射链：
`FindClass("java/lang/System")` → `GetStaticFieldID("out", "Ljava/io/PrintStream;")` →
`GetStaticObjectField` → `FindClass("java/lang/String")` → `NewStringUTF("injex-in-jvm")` →
`GetObjectClass(out)` → `GetMethodID("println", "(Ljava/lang/String;)V")` → `CallVoidMethod`。

### 2.3 jni.ix 生成与复核

- `libs/ext/jni.h`：手写最小 C 头（含 `JNI_GetCreatedJavaVMs` 声明、`#define JNI_OK 0` 等整数常量、
  不透明句柄 `typedef long long jobject;` 及 `JNINativeInterface` / `JNIInvokeInterface` 槽位表骨架）。
- `injex bindgen libs/ext/jni.h -o libs/ext/jni.ix` 生成主体，再**手写复核**把被调用槽位从占位 `i64`
  升级为 `fn(...) -> ...` 签名（bindgen 按 ISSUE-39 不做函数指针字段，此处人工复核是刻意边界）。

## 3. 三端纪律

- `examples/33_jvm_attach.ix` 仅 Windows native `--dll` 承诺实际调用；解释器 / WASM 维持既有
  `--dll 仅 native 后端支持；当前后端：<backend>` 诊断文本锁定。
- 注入场景本就无桌面 skip 语义沿用既有 `desktop_available()` 口径；CI 走导出表/依赖面断言，
  本机手测记录入本文档第 5 节。

## 4. 挂账边界

- 路线 A（游戏 tick 注入 / mixin）、其他加载器（Forge/NeoForge）移植、完整 JNI 表自动化生成：不做，登记挂账。
- 后续轮次（映射探针、localhost 守卫、KillAura、ClickGUI、合体）按史诗节拍逐轮拍板。

## 5. 本机手测记录

- **目标**：`D:\Java25\bin\javaw.exe`（JDK 25 HotSpot）运行最小宿主类 `Host`（`Thread.sleep(60s)`），
  `injex build examples/33_jvm_attach.ix --dll` 产出 `jvm_attach.dll`（导出 `DllMain`，依赖仅 `KERNEL32.dll`）。
- **注入器**：`CreateProcess` + `VirtualAllocEx`/`WriteProcessMemory` + `CreateRemoteThread(LoadLibraryA)`，
  按真实 JVM 进程 PID 注入（javaw.exe 启动器会派生子进程，须注入子进程）。
- **结果**：`DllMain` 起工作线程 → 轮询 `GetModuleHandleA("jvm.dll")` → `JNI_GetCreatedJavaVMs`
  返回 `rc=0, nVMs=1` → `AttachCurrentThread` → 反射链 `System.out.println("injex-in-jvm")`；
  宿主控制台可见 `injex-in-jvm`，标记文件 `C:\Windows\Temp\injex_jvm_attach.marker` 内容 `injex-in-jvm`。**PASS**。
- **过程中发现并修复的编译器真 bug**：
  1. `collect_struct_infos_with_customs` 单遍收集不支持前向/互引用 struct → 改两遍收集；
  2. `coerce_operand` 允许 `Struct→Ptr` 但返回原 struct 类型，`copy_if_struct` 误对指针句柄做结构体拷贝 →
     新增 `Instr::PtrFromStruct` 在原生后端重定型为零开销指针，WASM 报中文诊断。
