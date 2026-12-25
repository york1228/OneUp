<div align="center">

# OneUp

*One Updater Is All You Need*

**English** | [简体中文](README.zh-CN.md)

[![Latest Release][release-badge]][releases-latest]
[![License: GPL-3.0-only][license-badge]](LICENSE)
[![Platform: Windows 10/11 x64][platform-badge]][releases-latest]

Lightweight Windows desktop updater for GitHub apps, Agent CLIs, and AI Skills — with SHA-256 verification and one-click rollback.

</div>

---

<p align="center">
  <img src="docs/images/overview-apps.png" alt="OneUp Apps and Agent CLIs overview" width="100%" />
</p>

<p align="center">
  <img src="docs/images/overview-skills.png" alt="OneUp AI Skills manager with local edit protection and diff preview" width="100%" />
</p>

## Core Capabilities

### 1. GitHub Apps, Portables & CLIs
- **Auto-Discovery**: Scans Windows uninstall entries, portable app folders, and local CLI directories to match installed tools with their upstream GitHub Releases.
- **SHA-256 Verification**: Automatically verifies downloads against GitHub official asset digests and release checksum manifests before installing, halting immediately on mismatch.
- **Flexible Installation**: Choose between silent upgrades and interactive installer wizards, set a custom default install directory for new installs, or subscribe to any repository in **Watch-Only** mode to track releases without installing.

### 2. Agent CLIs (Zero GitHub Quota)
- **Native Package-Manager Tracking**: Detects globally installed `npm`, `pnpm`, and `bun` Agent CLIs — including Claude Code, Codex CLI, Gemini CLI, and OpenCode — alongside GitHub single-binary CLIs such as `rtk`.
- **Direct npm Registry Checks**: Checks npm-distributed CLIs directly against the public npm registry without spending GitHub API quota.
- **Live Logs & Version Rollback**: Upgrades through the original package manager with live terminal output and one-click rollback to the previous version.

### 3. AI Skills Manager (Safe by Design)
- **Multi-Directory Discovery & Deduplication**: Scans common skill directories (`.agents`, `.claude`, `.gemini`, `.codex`, `.cursor`, plus custom paths), parses `SKILL.md`, and automatically merges shared symlinks into a single entry.
- **Multi-Source Tracking**: Tracks upstream updates from Git repositories, skill lockfiles, or manually linked GitHub repositories and subpaths.
- **Edit Protection, Diff Preview & Snapshots**: Detects local edits before updating to block silent overwrites, lets you inspect a unified diff preview and choose **Backup & Overwrite** or **Keep Local & Skip**, and retains 14-day rollback snapshots.

### 4. Privacy, Quota & Control
- **Local-First Architecture**: Runs entirely on your machine with zero telemetry. Databases, logs, and settings stay under `%LOCALAPPDATA%\OneUp`, and GitHub credentials are stored securely in Windows Credential Manager.
- **Flexible Quota Tiers**: Works out of the box without signing in, and scales up effortlessly via 1-click GitHub OAuth Device Flow or a read-only Personal Access Token.
- **Storage & Backup Control**: Customize your download cache folder, auto-clean temporary installers after updates, and inspect or clear 14-day rollback backups at any time.

## Quick Start & Download

1. Download the latest Windows x64 per-user installer (`OneUp_*_x64-setup.exe`) and `SHA256SUMS.txt` from [GitHub Releases][releases-latest].
2. *(Optional)* Verify the installer checksum in PowerShell before running it:

```powershell
Get-FileHash .\OneUp_*_x64-setup.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

> Open-source builds are currently unsigned, so Windows SmartScreen may show a prompt on first launch. Verify `SHA256SUMS.txt`, then select **More info → Run anyway** once it matches.

3. Launch OneUp, click **Scan**, review newly matched sources, and optionally set a custom **Default Install Directory** in Settings for fresh portable or CLI installs.

### GitHub Request Quota Tiers

Agent CLIs installed via `npm` / `pnpm` / `bun` query the public npm registry directly and never use GitHub quota. For GitHub Releases, OneUp supports three modes:

| Mode | Rate Limit | Setup & Permissions |
| --- | --- | --- |
| **No Sign-In (Default)** | 60 req/hr + public-web fallback | Works immediately after install; shared proxies may hit rate limits faster. |
| **1-Click GitHub Login (Recommended)** | 5,000 req/hr | OAuth Device Flow in ~15 seconds; **zero** repository write scopes (public read-only). |
| **Personal Access Token (PAT)** | 5,000 req/hr | Create a classic token with no scopes selected and save it in Settings. |

<details>
<summary>Optional: Configure your own GitHub OAuth App (Device Flow) for custom builds</summary>

Regular users do not need this — the built-in **1-Click GitHub Login** and token flow work out of the box. If you build from source and want an independent OAuth App:

1. Open `https://github.com/settings/applications/new` (*Settings → Developer settings → OAuth Apps → New OAuth App*).
2. Fill in the fields:
   - **Application name**: `OneUp`
   - **Homepage URL**: `https://github.com/<owner>/OneUp`
   - **Application description**: `Windows updater for GitHub apps, Agent CLIs, and AI Skills` *(optional)*
   - **Authorization callback URL**: `http://localhost` *(required placeholder; unused by Device Flow)*
3. Check **Enable Device Flow**. You do **not** need to generate a Client Secret (desktop Device Flow uses only the public `Client ID`).
4. Copy the generated public `Client ID` (typically starting with `Ov23li...`) and either set the `ONEUP_GITHUB_CLIENT_ID` environment variable before running/building or update `GITHUB_OAUTH_CLIENT_ID` in [crates/oneup-core/src/oauth.rs](crates/oneup-core/src/oauth.rs).

</details>

## Security & Privacy

- **Mandatory Integrity Checks**: Verifies SHA-256 against official GitHub digests or release checksum files before replacing binaries; any mismatch aborts the update.
- **Program-Only Rollback**: Rolling back restores previous executables, packages, or skill snapshots without deleting or modifying your personal app data or settings.
- **Local Skill Edit Guard**: Modified AI Skills are never overwritten during batch updates; every forced update first saves a 14-day rollback snapshot.
- **Zero Telemetry & Local Secrets**: No analytics, no tracking, and no third-party servers. Tokens are stored exclusively in Windows Credential Manager.

## Development

**Prerequisites** (Windows 10/11 x64): Stable Rust (MSVC toolchain + Windows SDK), WebView2, Node.js, and pnpm.

```powershell
git clone https://github.com/<owner>/OneUp.git
cd OneUp
pnpm --dir ui install --frozen-lockfile

# Run backend & frontend tests
cargo test --workspace
pnpm --dir ui test

# Build the Windows NSIS installer
.\scripts\build-windows.ps1
```

You can also start desktop development with `pnpm --dir ui tauri dev` or build the standalone CLI with `cargo build -p oneup-cli`. See [docs/architecture.md](docs/architecture.md) for architecture notes.

## License

Copyright © OneUp Contributors. Licensed under the [GNU General Public License v3.0 only](LICENSE) (`GPL-3.0-only`).

<!-- Repository links: update these URLs if the repository is transferred -->
[releases-latest]: https://github.com/york1228/OneUp/releases/latest
[release-badge]: https://img.shields.io/github/v/release/york1228/OneUp?display_name=tag
[license-badge]: https://img.shields.io/badge/license-GPL--3.0--only-blue.svg
[platform-badge]: https://img.shields.io/badge/platform-Windows%2010%2F11%20x64-0078D4.svg
