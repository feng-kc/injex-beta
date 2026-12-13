# Injex 安全模型（v0.4 阶段 3）

Injex 的注入/进程操控能力只用于合法调试、自动化测试、热更新与逆向学习。所有此类能力都必须经过
声明式权限检查；权限默认全部拒绝。

## 1. 单一权威层

`injex-std` 是权限检查的唯一权威层：

- `API_PERMISSIONS`：宿主 API → 所需内置权限类，一次定型。
- `PermissionSet::check(api)`：内置 API 的唯一检查入口。
- `PermissionSet::check_extra(api, permission)`：库自定义权限的唯一检查入口。
- `HostContext` 只持有权限集合与句柄表，不提供任何绕过检查的通道。

解释器和 WASM runtime 只做参数/返回值适配，不得自行判断权限。原生后端（`-m elf/exe`）的宿主 API stub
默认拒绝并写 `PermissionDenied` 错误槽，消息与解释器/WASM 一致，不得作为权限绕过路径。

## 2. 权限身份与授权集

- 内置权限类：`ProcessRead` / `Inject` / `Network`，对应旧 manifest 字段 `process_read` / `inject` / `network`。
- 自定义权限：`<库名>.<权限名>`，对应 manifest `[permissions].extra`。
- `PermissionSet` 的内部字段私有；授权写入只能通过：
  1. `PermissionSet::grant`（内置类）
  2. `PermissionSet::grant_extra`（自定义类）
  3. `PermissionSet::from_flags`（旧三布尔的 CLI/manifest 兼容入口）
  4. `PermissionSet::allow_all`（仅测试使用，生产路径不可达）
- 默认 `PermissionSet::deny_all()` 是空集；不存在“默认允许”或“未配置即允许”。

## 3. 权限授予入口清单（安全自查）

| 入口 | 位置 | 说明 |
| --- | --- | --- |
| CLI `--allow`（内置） | `crates/injex-cli/src/main.rs` `PermissionArg::Builtin` → `PermissionSet::grant` | 用户显式授予，旧字段名兼容 |
| CLI `--allow`（自定义） | `PermissionArg::Extra` → `PermissionSet::grant_extra` | 用户显式授予 `<库名>.<权限名>` |
| manifest `[permissions]` 旧字段 | `crates/injex-runtime/src/main.rs` `parse_permissions` → `from_flags` | 包作者显式声明，缺省 `false` |
| manifest `[permissions].extra` | `parse_permissions` → `grant_extra` | 包作者显式声明，缺省空 |
| manifest 写出 | `crates/injex-codegen/src/pkg.rs` `make_manifest` | 仅记录授权，不执行授权 |
| 库权限登记 | `crates/injex-runtime/src/main.rs` `load_library_registry` ← `LibraryPermissions::register_into` | 只登记库 `[exports].permissions` 声明的子集 |
| 测试构造器 | `deny_all` / `from_flags` / `allow_all` | 仅测试或兼容适配，非运行时授予入口 |

**自查结论**：当前没有隐式授权路径。所有生产路径的授权最终都落到 `grant` 或 `grant_extra`；
`PermissionSet` 字段私有，外部无法直接写集合；库权限必须先由库清单定义并导出，再由使用者显式授权。

## 4. 库自定义权限威胁模型

- **定义**：库必须在本库 manifest `[permissions].defined` 列出全部权限定义；未列出的定义无效。
- **导出**：库必须在 `[exports].permissions` 列出允许使用者申请的子集；导出集合必须是定义集合的子集。
- **授权**：使用者必须写 `[permissions] extra = ["stringx.NetProxy"]`，或传 `--allow stringx.NetProxy`。
- **校验**：runtime 加载 `.injx` 时从 `lib/*/manifest.toml` 建立注册表；`extra` 中每个限定名都必须在对应库
  的导出清单中。拼错、未定义、未导出或没有库清单，一律拒绝运行并指出缺失的 `<库名>.<权限名>`。
- **拒绝面**：权限类默认拒绝，且不支持继承/组合、权限参数化或运行时权限升降级。

该模型防止两类攻击：使用者误拼权限名导致“以为已授权”，以及恶意包伪造一个不存在的库权限名试图提权。

## 5. 自定义异常类

库可以定义 `class ProxyError : Error` 并 `throw`；使用者可按普通类型链 `catch`（包括 `Error` 兜底）。
异常按类型传播，不携带权限含义，不需要也不允许通过权限系统授权。本阶段用静态链接模拟夹具
`tests/exceptions_crosslib.ix` 验证解释器与 WASM 行为一致；真实 `.ixlib` 边界留待库系统阶段。

## 6. 明确不做

- 权限继承、组合与参数化（如 `NetProxy(host="x")`）。
- 运行时权限升降级。
- 任何形式的默认授权或隐式授权。
- 权限系统处理异常类；异常类不参与授权。
