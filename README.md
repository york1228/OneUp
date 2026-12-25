# OneUp — One Updater Is All You Need

[![License: GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue.svg)](LICENSE)
[![Latest Release](https://img.shields.io/github/v/release/york1228/OneUp?display_name=tag)](https://github.com/york1228/OneUp/releases/latest)
[![Platform: Windows x64](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0078D4.svg)](https://github.com/york1228/OneUp/releases/latest)

OneUp brings Windows apps distributed through GitHub Releases into one update list. Check an installed app, a portable ZIP and a command-line tool side by side. See the local version, upstream repository and proposed download before you approve an update.

OneUp targets **Windows 10 and 11 x64**. The desktop interface is in Simplified Chinese. The CLI shares the same Rust engine and local database.

## Download

Get the latest Windows x64 per-user installer (`OneUp_*_x64-setup.exe`) and `SHA256SUMS.txt` from [GitHub Releases](https://github.com/york1228/OneUp/releases/latest).

Verify the downloaded installer in PowerShell before running it:

```powershell
Get-FileHash .\OneUp_*_x64-setup.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

> Initial open-source builds are unsigned, so Windows SmartScreen may show a warning on first launch. Verify `SHA256SUMS.txt`, then choose **More info → Run anyway** if it matches.

## Get started

1. Download the per-user `OneUp_*_x64-setup.exe` from [Latest Release](https://github.com/york1228/OneUp/releases/latest), or [build from source](#build-from-source).
2. In **我的软件**, select **扫描本机**. OneUp reads Windows uninstall records, checks app folders under `%USERPROFILE%\Apps` and looks for command-line tools in `%USERPROFILE%\.local\bin`. Add folders in **设置 → 扫描目录与忽略名单** or select **手动添加** for a single executable.
3. Review entries marked **新发现 · 请核对**. Open the project link and compare it with the software publisher. Use **改绑** to fix a match or **忽略** to hide it. Unmatched programs are grouped below the list.
4. Select **检查更新**, review the release and choose **更新** or **全部更新**. For each unconfirmed match, review the install path, repository and exact filename before proceeding. If the tag or file changes during the final check, OneUp refreshes the target and waits for another click.

## How updates work

- **Three layers of matching.** OneUp checks uninstall links and app manifests first. It then examines embedded project links and compares candidate releases with the app's name, architecture and installation type. A sponsor link only identifies a possible author. You can resolve ambiguous matches manually.
- **Installed versions.** OneUp reads PE version resources, falls back to a time-limited `--version` probe for trusted CLI tools, then checks directory metadata and uninstall records. Only `%USERPROFILE%\.local\bin\rtk.exe` is trusted for that scan-time probe by default.
- **Integrity and recovery.** OneUp checks SHA-256 when a supported checksum file accompanies a release. A failed verification stops the update. Missing checksums are recorded separately. Review the publisher and source before running third-party software.

| Installation | What happens after download |
| --- | --- |
| Windows installer | Runs the upstream installer, requesting elevation for machine-wide installs, then checks the original executable and version. The installer controls its own rollback. |
| Portable ZIP | Checks archive paths, requests a graceful close, preserves configuration and backs up files before replacement. Failed writes or verification trigger a restore attempt. |
| Single-binary CLI | Selects the matching variant, backs up and replaces the executable, then checks `--version`. A failed check triggers a restore attempt. |

**设置 → 下载缓存与空间清理** shows the current cache size and lets you choose another drive. OneUp removes temporary downloads by default. Turn off automatic cleanup to keep packages under `.oneup-cache\saved`. Changing the folder leaves the previous cache in place. Select that folder again to clear it.

## CLI

Build the CLI with `cargo build -p oneup-cli`. From the repository root in PowerShell, try a local scan, query GitHub or inspect saved entries.

```powershell
.\target\debug\oneup.exe scan --dirs "C:\Apps"
.\target\debug\oneup.exe check --only "rtk" --json
.\target\debug\oneup.exe list --json
```

Both `--dirs` and `--only` accept comma-separated lists. Extra directories extend the default roots. Use `check --persist` to save matches and `update <id> --dry-run --json` to preview an update.

## Data and privacy

- The CLI's `scan` runs locally. Desktop discovery and release checks can query GitHub for candidate projects, releases and downloads. Requests can use the system proxy. A GitHub token is optional. The desktop saves it in Windows Credential Manager and the CLI also accepts `GITHUB_TOKEN`.
- OneUp stores its SQLite database, logs, default download directory and WebView2 profile under `%LOCALAPPDATA%\OneUp`. Exported configurations include local paths and repository bindings. Review them before sharing and only import configurations you trust.
- For development, set `$env:ONEUP_HOME = Join-Path $PWD 'target\dev-home'` before launch to redirect app data. Windows credentials and installed software remain accessible. Use synthetic fixtures for update tests.

## Build from source

Use stable Rust with the MSVC toolchain, Visual Studio C++ Build Tools, the Windows SDK, WebView2, Node.js 24 and pnpm 10. Run these commands in PowerShell from the repository root.

```powershell
pnpm --dir ui install --frozen-lockfile
pnpm --dir ui tauri dev
```

Run the checks below before packaging.

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
pnpm --dir ui test
pnpm --dir ui typecheck
pnpm --dir ui build
.\scripts\build-windows.ps1
```

The script runs `pnpm --dir ui tauri build --bundles nsis` with compiler flags that remap local source paths. The Windows installer appears under `target\release\bundle\nsis\`. The first build may download NSIS tools.

### 可选：创建自己的 GitHub OAuth App（Device Flow）

普通用户不需要自己创建，直接点软件里的「一键登录 GitHub」或「去创建 GitHub Token」即可。以下仅给自编译源码或想使用独立 OAuth App 的用户参考：

1. 打开 `https://github.com/settings/applications/new`（或路径：右上角头像 → Settings → 左侧最底部 Developer settings → OAuth Apps → New OAuth App）。
2. 照抄填写以下内容：
   - Application name：`OneUp`
   - Homepage URL：`https://github.com/york1228/OneUp`
   - Application description：`Windows GitHub 软件一键更新工具`（选填）
   - Authorization callback URL：`http://localhost`（必填占位项，桌面端设备登录实际用不到）
3. **务必勾选 `Enable Device Flow`**；**不需要**点击生成 Client Secret（桌面端设备登录只用公开的 `Client ID`）。
4. 创建后会获得公开的 `Client ID`（通常以 `Ov23li...` 开头）。运行或编译前设置环境变量 `ONEUP_GITHUB_CLIENT_ID`，或填入 `crates/oneup-core/src/oauth.rs` 的 `GITHUB_OAUTH_CLIENT_ID` 常量即可启用。

## Roadmap

- **Phase 1** includes discovery, release checks, update history, recovery, the CLI and a Tauri desktop app. See the [architecture](docs/architecture.md) and [product requirements](docs/prd/mvp-prd.md) in Chinese.
- **Phase 2** will explore optional AI release summaries and repository suggestions using your own key (BYOK) or local Ollama. Local checks and user approval will still govern updates.
- **Later** plans include additional installer formats and community contributions to the [matching rules](crates/oneup-core/src/rules.json).

## License

OneUp is licensed under the [GNU General Public License, version 3 only](LICENSE) (`GPL-3.0-only`).
