# 包管理格式（最小面，挂账⑤）

> 本文件拍板 Injex 包的最小格式与依赖解析语义。仍是 `.ix` 源码库纪律，无预编译、无新库格式。
> 库加载是编译期行为，解释器 / WASM 无新面，既有诊断文本锁不动。

## 1. 包格式：目录约定 + `pkg.toml`

元数据文件 `pkg.toml` 与 `.ix` 库同目录，按 `[package.<name>]` 分节登记同目录下的多个包
（单包目录也可写单个 `[package]` 节并用 `name` 字段）：

```toml
[package.fastgdi]
version = "0.1.0"
dependencies = ["fastwinapi@0.1.0"]

[package.fastshell32]
version = "0.1.0"
dependencies = []
```

- 节名 `<name>`（或 `[package]` 的 `name` 字段）须与 `import` 使用的库名一致（允许分层路径）。
- `version`：精确版本字符串（本轮不做语义化版本约束求解）。
- `dependencies`：一层依赖列表；每项为 `"<name>"` 或 `"<name>@<version>"`（精确版本锁定）。
- 无 `pkg.toml` 的目录保持零配置兼容；`find_source_library` 的搜索路径不变。

## 2. 依赖解析：一层

- 零配置 `import "foo";` 保持兼容：若 `<lib-path>/foo.ix` 存在则直接装载，无 `pkg.toml` 时与现状完全一致。
- 若装载的库同目录存在 `pkg.toml`：读取 `dependencies`，逐项按搜索路径定位依赖库；
  声明 `@version` 时校验被依赖包 `pkg.toml` 的 `version` 精确相等。
- 依赖库项在消费者 AST 注入阶段一并装载（与 `import` 走同一 `taken` 冲突检测）。
- **一层**：只解析被直接装载库的 `dependencies`，不递归解析依赖的依赖（递归留 ISSUE-38）。
- 中文诊断：
  - 依赖未找到：`包 '<name>' 的依赖 '<dep>' 未找到`
  - 版本不符：`包 '<dep>' 版本不符：需要 <expected>，实际 <actual>`
  - 元数据错误：`包元数据 '<path>' 解析失败：<原因>`

## 3. 安装形态

- 仍是 `.ix` 源码库，无预编译分发（真要分发二进制时才另开账，见 ISSUE-38）。
- 本地包目录 + 路径依赖：通过 `--lib-path` 指定包根目录，不做网络拉取。

## 4. release 打包清单

- `pkg/libs/` 按元数据清单打包：以 `pkg.toml` 为清单，收拢每个包目录内的 `pkg.toml` 与 `.ix` 文件，
  不再整目录 `cp -R libs/.`（顺带兑现退役轮埋下的「glob 防误收」点）。
- 清单化打包避免误收临时文件、头文件或其他非分发物。

## 5. 明确不做（新挂账 ISSUE-38）

- 嵌套递归依赖解析（本轮只做一层）。
- 中央仓库 / 网络拉取（先做本地包目录 + 路径依赖）。
- 语义化版本约束求解（`^` / `~` / 区间；先做精确版本锁定）。
- 预编译二进制分发（本轮分发 `.ix` 源码库）。

## 6. 挂账状态

- 挂账⑤（包管理格式）：本轮关闭（最小面）。
- ISSUE-38（嵌套递归依赖/中央仓库/语义化版本约束求解/预编译分发）：**开放**（本轮新挂账）。
- ISSUE-36（DLL 热卸载/资源 DLL/自定义 DllMain）、ISSUE-37（bindgen 完整 C 预处理器等）、
  显式 `align(N)`、网站：保持不动。
