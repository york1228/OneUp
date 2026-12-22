# OneUp — 技术架构

*One Updater Is All You Need*

OneUp 以 Windows 10/11 x64 为首个目标。所有客户端共享一个无 UI 依赖的 Rust 核心库。CLI 和 Tauri 只负责接收用户输入、调用核心、展示进度与结果。完整的产品范围见 [MVP PRD](prd/mvp-prd.md)。

## 仓库边界

```text
Cargo.toml
crates/
  oneup-core/src/
    scanner     注册表、目录发现、安装形态与内置更新器提示
    version     本地版本读取和比较
    rules       内置规则与外部覆盖
    resolver    仓库证据、置信度和资产匹配
    source      ReleaseSource 与 GitHub 客户端
    storage     SQLite、凭据、设置、管理清单与导入导出
    updater     下载校验、三种更新方式、进度、回滚与清理
    ai          AiEnhancer 接口
  oneup-cli/    oneup 命令行
src-tauri/      Tauri 2 命令与事件桥
ui/             React + TypeScript + Tailwind
docs/
```

Cargo 工作区包含核心库、CLI 和桌面端三个包。核心层不依赖前端运行时。React 前端通过 Tauri 命令提交选择，监听核心产生的进度事件，在「我的软件」统一展示更新、待核对项及未匹配软件，另设详情抽屉和设置页。

## 发现与查新

1. **定位程序**。通过 winreg 读取 HKCU 和 HKLM 的两种卸载视图，结合用户指定目录、`%USERPROFILE%\Apps` 及 `%USERPROFILE%\.local\bin`。根据实际可执行文件合并重复记录。明确的便携标记优先于过时的卸载信息。只读取内置更新器状态，避免输出配置原文。
2. **读取版本**。通过 windows 调用 GetFileVersionInfoW 读取 PE 版本资源。缺失时，仅对受信任的 CLI 限时探测 `--version`，随后检查目录元数据和注册表 DisplayVersion。保留原值和来源。比较时清洗前导 v、构建元数据和 Windows 末尾的零修订位，保留预发布顺序及非零修订位。解析失败时显示未知。
3. **收集证据**。优先使用 URLInfoAbout、HelpLink、更新清单、package.json 与 Git 远端。次选程序、卸载数据、许可证和 README 内的 UTF-8、UTF-16LE GitHub 链接。结构化规则排除编译器、运行库和框架仓库。
4. **交叉验证**。CLI 的 `scan` 只使用本地信息。桌面扫描和查新可通过 `ReleaseSource` 查询 GitHub。赞助链接只能证明作者线索，需要检查该作者公开项目的 Release 资产名，禁止按应用同名搜索直接绑定。多候选无法区分时保留证据，交给用户确认。独立判断仓库身份与资产适用性，检查操作系统、架构、安装形态和变体。标准 rtk 排除 oss 和 proxy，CC Switch 便携版选择压缩包。
5. **网络与输出**。使用 tokio、reqwest 和系统代理访问 GitHub API。支持可选令牌、ETag 条件请求和限额提示。CLI 输出逐应用状态与依据，不能把网络失败或无可比版本显示为已最新。

## 本地状态与更新

OneUp 通过 Tauri 2 NSIS 标准 Windows 安装程序分发，不提供便携版。用户数据独立于安装位置。AppPaths 使用 Windows 本地应用数据目录，测试可传入绝对路径 `ONEUP_HOME` 或使用 `AppPaths::new`。

| 默认路径 | 内容 |
| --- | --- |
| `%LOCALAPPDATA%\OneUp\data\oneup.db` | 内嵌 SQLite，管理绑定、忽略项、ETag 和响应、设置及更新历史 |
| `<下载目录>\.oneup-cache\job-<uuid>\` | 下载与解压工作区，默认下载目录为 `%LOCALAPPDATA%\OneUp\tmp`，结束后清理 |
| `<下载目录>\.oneup-cache\saved\<软件>-<版本>\` | 仅关闭自动清理后保留完整下载包，手动清空会跳过链接和重解析点 |
| `%LOCALAPPDATA%\OneUp\webview\` | 固定的 WebView2 用户数据目录，独立于下载目录 |
| `%LOCALAPPDATA%\OneUp\logs\` | 为诊断日志预留，更新结果写入数据库 |

- 新扫描的匹配项以 `verified = false` 加入列表。原有 0.1.0 记录迁移为已确认，忽略操作在同一个事务内移除列表项并保存忽略路径。首次更新需确认来源。提交的版本和安装包与重新获取的发布信息不一致时，记录 `PlanChanged`，刷新目标并等待用户再次确认。
- GitHub API 优先使用显式令牌和环境变量，随后读取 Windows 凭据管理器的 `OneUp/github_token`。公开资产用单独的 HTTPS 客户端下载。清单按 ID 合并绑定，保留变体、忽略项及非敏感设置，排除令牌、原始证据、响应缓存及历史。代理仅接受无凭据的 HTTP(S) 地址。
- `oneup check` 复用 SQLite 条件请求缓存。`--persist` 保存高置信度且匹配到资产的应用。已确认的绑定优先于重新推断。`add` 支持 `--mode user|system|portable|cli` 和文件名 glob。导入的绑定决定下一次更新的下载源和目标路径，仅导入可信清单。
- `update <名称或 ID> --dry-run --json` 输出计划。执行时 Engine 持有任务锁，按顺序发送可序列化的 UpdateProgressEvent。先下载并验证同一 Release 的 SHA-256，缺失记录 NotProvided，已提供却无法验证时中止。启动时 sweep 只清理无人使用的任务目录。
- 便携版先解包 ZIP、检查路径，再枚举目标目录内的进程，发送 WM_CLOSE。超时返回 ProcessInUse。保留 INI、配置及自定义目录，成功后可重启原来运行的应用。CLI 仅替换匹配的单个文件，限时执行 `--version`。两者在目标卷内建立临时备份，写入或验证失败按相反顺序恢复。系统阻止恢复时保留备份并报告路径。
- 安装版按 HKCU 直接启动或 HKLM 经 ShellExecuteExW 的 runas 提权。识别 Inno 和 NSIS 的静默参数，未知 EXE 交互运行。等待退出后检查原路径及版本。外部安装程序自行控制文件事务，OneUp 无法回滚其任意副作用。

## 桌面端与扩展

- **桌面端** 通过 Tauri 2 接入 `StateStore` 与 `Engine`。命令返回逐项结果，`oneup://update-progress` 推送操作进度。设置页从前端包元数据读取版本、许可证和仓库地址。`scripts/build-windows.ps1` 在编译时重映射本机路径，调用 Tauri 生成 NSIS 安装包。
- **阶段 2 计划** 通过 `AiEnhancer` 对接可选的 OpenAI 兼容服务或本地 Ollama。阶段 1 只保留接口。经同意仅提交脱敏元信息，按仓库与标签缓存摘要。候选仓库必须重新走本地资产验真和用户确认。AI 无权执行更新。

## 验证

按 [README](../README.md#build-from-source) 执行 Rust 与前端检查。测试使用临时目录、模拟发布源和内存凭据，覆盖网络故障、冲突证据、版本与变体、计划变化、回滚和清理。参照 [PRD](prd/mvp-prd.md) 的典型验证矩阵，在隔离环境核对安装流程。`ONEUP_HOME` 仅重定向应用数据，不能隔离 Windows 凭据或已安装的软件。
