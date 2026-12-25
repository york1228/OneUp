<div align="center">

# OneUp

*One Updater Is All You Need*

[English](README.md) | **简体中文**

[![最新版本][release-badge]][releases-latest]
[![开源协议: GPL-3.0-only][license-badge]](LICENSE)
[![适用平台: Windows 10/11 x64][platform-badge]][releases-latest]

轻量级 Windows 桌面更新管理工具，一站管理 GitHub 软件、Agent CLI 与 AI Skills——内置 SHA-256 校验与一键回退保护。

</div>

---

<p align="center">
  <img src="docs/images/overview-apps.png" alt="OneUp 我的软件与 Agent CLI 主界面" width="100%" />
</p>

<p align="center">
  <img src="docs/images/overview-skills.png" alt="OneUp AI Skills 技能库与本地修改保护抽屉" width="100%" />
</p>

## 核心能力

### 1. GitHub 软件、便携版与命令行工具
- **自动扫描发现**：一键识别本机已安装软件、便携版文件夹和常用命令行工具，并自动匹配对应的 GitHub 项目发布页。
- **下载即做 SHA-256 校验**：安装前自动核对 GitHub 官方文件摘要与发布校验清单，摘要不一致立即中止，避免装错或损坏。
- **灵活安装与仅关注模式**：支持静默更新或弹出安装向导，可自定义新装软件的默认目录；对暂不想安装的开源项目，也能通过「仅关注」模式订阅新版本提醒。

### 2. Agent CLI 管理（不占 GitHub 额度）
- **原包管理器精准追踪**：自动识别通过 `npm` / `pnpm` / `bun` 全局安装的 Agent CLI（Claude Code、Codex CLI、Gemini CLI、OpenCode 等）以及 `rtk` 等 GitHub 命令行工具。
- **直连 npm 源查更新**：npm 系 Agent CLI 直接查询公开 npm 源，完全不消耗 GitHub API 额度。
- **实时升级日志与一键回退**：调用原包管理器升级并实时展示过程日志，新版不顺手时可一键回退到上一个版本。

### 3. AI Skills 技能库（更新前先保护）
- **多目录扫描与软链接去重**：自动扫描 `.agents`、`.claude`、`.gemini`、`.codex`、`.cursor` 及自定义目录中的 `SKILL.md`，并将多个工具共享的软链接合并为同一条目。
- **多种更新来源**：支持自动识别 Git 仓库、技能清单（lockfile），也支持为本地技能手动关联 GitHub 仓库或子目录链接。
- **防误覆盖、Diff 预览与 14 天快照**：检测到本地有修改时自动暂停覆盖，先看清增删变更预览，再选择「先留备份，再覆盖更新」或「保留本地，跳过此次」，并保留 14 天一键恢复快照。

### 4. 隐私安全、额度与空间掌控
- **本地优先，零遥测**：数据、日志与配置全部保存在本机 `%LOCALAPPDATA%\OneUp`，登录凭据加密存放在 Windows 凭据管理器，不收集、不上传任何使用数据。
- **免登录也能用，按需提额**：支持免登录公开网页兜底查更新，也支持 15 秒一键登录 GitHub（只读公开信息、零写权限）或手动配置个人令牌，将额度提升至 5,000 次/小时。
- **缓存与回退空间可控**：支持自定义下载缓存目录、更新后自动清理临时安装包，并可在设置页随时查看或清空 14 天内的回退备份。

## 快速开始与下载

1. 前往 [GitHub Releases][releases-latest] 下载最新的 Windows x64 安装包（`OneUp_*_x64-setup.exe`）与校验文件 `SHA256SUMS.txt`。
2. *（可选）* 运行前可在 PowerShell 中核对安装包的 SHA-256 摘要：

```powershell
Get-FileHash .\OneUp_*_x64-setup.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

> 开源构建目前未附加商业代码签名，首次运行时 Windows SmartScreen 可能会弹出提示。核对 `SHA256SUMS.txt` 一致后，点击「更多信息 → 仍要运行」即可。

3. 打开 OneUp，点击「扫描本机」并核对新发现的软件来源；如需集中存放新下载的便携版或命令行工具，可在「设置 → 默认新装目录」中指定目标文件夹。

### GitHub 查询额度说明

通过 `npm` / `pnpm` / `bun` 安装的 Agent CLI 直连公开 npm 源，**不消耗 GitHub 额度**。针对 GitHub 软件更新，OneUp 提供三档方式：

| 使用方式 | 查询额度 | 说明与权限 |
| --- | --- | --- |
| **免登录（默认）** | 60 次/小时 + 公开网页兜底 | 装完即用；使用共享代理节点时较容易触发限流。 |
| **一键登录 GitHub（推荐）** | 5,000 次/小时 | 浏览器输入短码约 15 秒完成，**零仓库写权限**，仅读取公开版本信息。 |
| **手动配置令牌（PAT）** | 5,000 次/小时 | 无需勾选任何敏感权限，保存于本机 Windows 凭据管理器。 |

<details>
<summary>可选：自编译用户如何配置自己的 GitHub OAuth App（Device Flow）</summary>

普通用户无需自己创建，直接使用软件内置的「一键登录 GitHub」或手动令牌即可。以下仅面向自行编译源码、希望使用独立 OAuth App 的开发者：

1. 打开 `https://github.com/settings/applications/new`（路径：右上角头像 → Settings → 左侧最底部 Developer settings → OAuth Apps → New OAuth App）。
2. 填写以下信息：
   - **Application name**：`OneUp`
   - **Homepage URL**：`https://github.com/<owner>/OneUp`
   - **Application description**：`Windows GitHub 软件、Agent CLI 与 AI Skills 一键更新工具`（选填）
   - **Authorization callback URL**：`http://localhost`（必填占位项，桌面端设备登录实际用不到）
3. **务必勾选 `Enable Device Flow`**；**不需要**生成 Client Secret（桌面端设备登录仅使用公开的 `Client ID`）。
4. 获取公开的 `Client ID`（通常以 `Ov23li...` 开头）后，可在运行或编译前设置环境变量 `ONEUP_GITHUB_CLIENT_ID`，或填入 [crates/oneup-core/src/oauth.rs](crates/oneup-core/src/oauth.rs) 中的 `GITHUB_OAUTH_CLIENT_ID` 常量。

</details>

## 安全与隐私承诺

- **安装前必做校验**：自动核对 GitHub 官方摘要或发布校验文件，校验失败立即停止更新。
- **只退程序，不删个人数据**：无论是桌面软件、Agent CLI 还是 AI Skills，回退只恢复程序本体或技能快照，不删改你的个人配置与业务数据。
- **本地改动保护**：AI Skills 存在本地修改时默认跳过批量更新，每次覆盖更新前均保留 14 天回退快照。
- **本地优先、零数据上报**：无埋点、无第三方中转服务器，GitHub 凭据仅存于 Windows 凭据管理器。

## 本地开发与构建

**环境要求**（Windows 10/11 x64）：Stable Rust（MSVC 工具链与 Windows SDK）、WebView2、Node.js 与 pnpm。

```powershell
git clone https://github.com/<owner>/OneUp.git
cd OneUp
pnpm --dir ui install --frozen-lockfile

# 运行后端与前端测试
cargo test --workspace
pnpm --dir ui test

# 构建 Windows NSIS 安装包
.\scripts\build-windows.ps1
```

开发调试可运行 `pnpm --dir ui tauri dev`，也可通过 `cargo build -p oneup-cli` 单独构建命令行版本。架构设计说明见 [docs/architecture.md](docs/architecture.md)。

## 开源协议

Copyright © OneUp Contributors。本项目基于 [GNU General Public License v3.0 only](LICENSE)（`GPL-3.0-only`）协议开源。

<!-- Repository links: update these URLs if the repository is transferred -->
[releases-latest]: https://github.com/york1228/OneUp/releases/latest
[release-badge]: https://img.shields.io/github/v/release/york1228/OneUp?display_name=tag
[license-badge]: https://img.shields.io/badge/license-GPL--3.0--only-blue.svg
[platform-badge]: https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0078D4.svg
