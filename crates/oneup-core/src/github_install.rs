//! Paste a GitHub repo or release URL to verify, match Windows packages, and install safely.
use crate::{
    InstallMode,
    desktop::Desktop,
    key,
    scanner::{self, ScanOptions},
    source::{Release, valid_part, valid_repo},
    storage::ManagedApp,
    updater::{
        self, ChecksumStatus, Engine, InstallerLauncher, InstallerPlan, NativeLauncher, Progress,
        UpdatePlan, cache, download, files,
    },
    version,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedGitHubRef {
    pub repository: String,
    pub tag: Option<String>,
    pub release_url: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ChecksumState {
    OfficialDigest,
    ManifestMatched,
    Missing,
    Ambiguous,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallCandidate {
    pub name: String,
    pub mode: InstallMode,
    pub recommended: bool,
    pub label: String,
    pub arch: String,
    pub checksum: ChecksumState,
    pub checksum_note: String,
    pub digest: Option<String>,
    pub checksum_candidates: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status")]
pub enum LocalInstallState {
    NotInstalled,
    UpToDate {
        app_id: String,
        name: String,
        local_version: String,
        verified: bool,
    },
    UpdateAvailable {
        app_id: String,
        name: String,
        local_version: String,
        latest_version: String,
        verified: bool,
    },
    Ahead {
        app_id: String,
        name: String,
        local_version: String,
        latest_version: String,
        verified: bool,
    },
    InstalledUnknownVersion {
        app_id: String,
        name: String,
        verified: bool,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct GitHubInstallPreview {
    pub repository: String,
    pub repo_name: String,
    pub tag_name: String,
    pub release_url: String,
    pub published_at: Option<String>,
    pub release_notes: String,
    pub default_install_dir: PathBuf,
    pub suggested_dir: Option<PathBuf>,
    pub watching: bool,
    pub local_state: LocalInstallState,
    pub candidates: Vec<InstallCandidate>,
    pub used_web_fallback: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InstallRequest {
    pub url: String,
    pub asset_name: String,
    pub mode: InstallMode,
    pub install_dir: Option<PathBuf>,
    pub installer_mode: Option<crate::storage::InstallerExecutionMode>,
    pub display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallResult {
    pub app_id: String,
    pub name: String,
    pub version: String,
    pub executable: PathBuf,
    pub mode: InstallMode,
    pub registered: bool,
    pub message: String,
    pub cleaned_bytes: u64,
}

/// Parse a GitHub repository URL, releases URL, release tag URL, or bare `owner/repo`.
pub fn parse_github_url(input: &str) -> Result<ParsedGitHubRef> {
    let raw = input.trim();
    ensure!(!raw.is_empty(), "请输入 GitHub 仓库或发布页链接");
    ensure!(
        !raw.chars().any(char::is_whitespace),
        "链接格式无效，请勿包含空格"
    );

    let without_fragment = raw.split('#').next().unwrap_or(raw);
    let without_query = without_fragment
        .split('?')
        .next()
        .unwrap_or(without_fragment);
    let trimmed = without_query.trim_end_matches('/');

    let path = if let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
    {
        let (host, rest_path) = rest
            .split_once('/')
            .context("请输入完整的 GitHub 仓库或发布页链接")?;
        ensure!(
            !host.contains('@') && !host.contains(':'),
            "仅支持标准 GitHub 链接"
        );
        ensure!(
            host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com"),
            "仅支持 github.com 链接或 owner/repo"
        );
        rest_path
    } else if let Some(rest) = trimmed
        .strip_prefix("github.com/")
        .or_else(|| trimmed.strip_prefix("www.github.com/"))
        .or_else(|| trimmed.strip_prefix("GITHUB.COM/"))
    {
        rest
    } else {
        ensure!(
            !trimmed.contains("://") && !trimmed.contains('@'),
            "仅支持 github.com 链接或 owner/repo"
        );
        trimmed
    };

    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    ensure!(
        segments.len() >= 2,
        "请输入 owner/repo 或 GitHub 仓库/发布页链接"
    );

    let owner = segments[0];
    let project = segments[1].strip_suffix(".git").unwrap_or(segments[1]);
    let repository = format!("{owner}/{project}");
    ensure!(valid_repo(&repository), "仓库名称格式无效，请检查链接");

    let tag = match segments.get(2..) {
        None | Some([]) => None,
        Some(["releases"]) | Some(["releases", "latest"]) => None,
        Some(["releases", "tag", t]) => {
            ensure!(valid_part(t), "发布版本号标签无效，请检查链接");
            Some((*t).to_owned())
        }
        _ => bail!("暂不支持该 GitHub 子路径，请粘贴仓库或 Releases 页面链接"),
    };

    let release_url = match &tag {
        Some(t) => format!("https://github.com/{repository}/releases/tag/{t}"),
        None => format!("https://github.com/{repository}/releases/latest"),
    };

    Ok(ParsedGitHubRef {
        repository,
        tag,
        release_url,
    })
}

fn host_is_arm64() -> bool {
    cfg!(target_arch = "aarch64")
}

fn detect_arch(tokens: &[&str], lower: &str) -> &'static str {
    if tokens.iter().any(|t| matches!(*t, "arm64" | "aarch64")) {
        "arm64"
    } else if tokens
        .iter()
        .any(|t| matches!(*t, "x64" | "amd64" | "win64"))
        || lower.contains("x86_64")
    {
        "x64"
    } else if tokens
        .iter()
        .any(|t| matches!(*t, "x86" | "i386" | "i686" | "win32" | "ia32"))
    {
        "x86"
    } else {
        "universal"
    }
}

fn mode_display(mode: InstallMode) -> &'static str {
    match mode {
        InstallMode::UserInstaller | InstallMode::SystemInstaller => "安装版",
        InstallMode::Portable => "便携版",
        InstallMode::SingleBinaryCli => "命令行工具",
    }
}

struct ResolvedChecksum {
    state: ChecksumState,
    note: String,
    digest: Option<String>,
    candidates: Vec<(String, Option<String>)>,
}

fn resolve_checksum(release: &Release, asset_name: &str) -> ResolvedChecksum {
    let digest = download::digest(release, asset_name).ok().flatten();
    let candidates = download::candidates(release, asset_name);
    match (digest, candidates) {
        (Some(d), Ok(list)) => ResolvedChecksum {
            state: ChecksumState::OfficialDigest,
            note: "官方 SHA-256 校验就绪".into(),
            digest: Some(d),
            candidates: list,
        },
        (Some(d), Err(_)) => ResolvedChecksum {
            state: ChecksumState::OfficialDigest,
            note: "官方 SHA-256 校验就绪（额外校验清单存在冲突，安装时仅以官方摘要为准或请核对）"
                .into(),
            digest: Some(d),
            candidates: vec![],
        },
        (None, Ok(list)) if !list.is_empty() => ResolvedChecksum {
            state: ChecksumState::ManifestMatched,
            note: "校验清单已匹配".into(),
            digest: None,
            candidates: list,
        },
        (None, Err(_)) => ResolvedChecksum {
            state: ChecksumState::Ambiguous,
            note: "作者提供了多份冲突或无法确认的校验文件，建议前往发布页手动下载".into(),
            digest: None,
            candidates: vec![],
        },
        (None, Ok(_)) => ResolvedChecksum {
            state: ChecksumState::Missing,
            note: "作者未提供校验信息，建议前往发布页手动下载".into(),
            digest: None,
            candidates: vec![],
        },
    }
}

/// Rank compatible Windows packages for the specified host architecture.
pub fn rank_candidates_for_arch(
    repo_name: &str,
    release: &Release,
    host_arm64: bool,
) -> Vec<InstallCandidate> {
    let repo_key = key(repo_name);
    let mut scored: Vec<(i32, InstallCandidate)> = Vec::new();

    for asset in &release.assets {
        let lower = asset.name.to_ascii_lowercase();
        let is_exe = lower.ends_with(".exe");
        let is_msi = lower.ends_with(".msi");
        let is_zip = lower.ends_with(".zip");
        if !(is_exe || is_msi || is_zip) {
            continue;
        }

        let tokens: Vec<&str> = lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect();
        let has = |opts: &[&str]| tokens.iter().any(|t| opts.contains(t));

        // Filter out non-Windows packages and developer/debug artifacts.
        if has(&[
            "darwin",
            "macos",
            "mac",
            "osx",
            "linux",
            "ubuntu",
            "debian",
            "fedora",
            "archlinux",
            "android",
            "ios",
            "freebsd",
            "openbsd",
            "netbsd",
            "firmware",
            "source",
            "sources",
            "src",
            "debug",
            "symbols",
            "pdb",
            "blockmap",
        ]) {
            continue;
        }

        let arch = detect_arch(&tokens, &lower);
        if !host_arm64 && arch == "arm64" {
            continue;
        }
        let setup = has(&["setup", "installer", "install", "nsis", "inno"]) || is_msi;
        let portable = has(&["portable"]);
        let win = has(&["windows", "win", "win64", "win32", "msvc"]);
        let cli_hint = has(&["cli", "bin", "console", "tool"]);

        let mode = if (is_exe || is_msi) && setup && !portable {
            InstallMode::UserInstaller
        } else if is_zip || portable {
            InstallMode::Portable
        } else if cli_hint || is_exe {
            InstallMode::SingleBinaryCli
        } else {
            InstallMode::Portable
        };

        let resolved = resolve_checksum(release, &asset.name);
        let has_checksum = matches!(
            resolved.state,
            ChecksumState::OfficialDigest | ChecksumState::ManifestMatched
        );

        let mut score: i32 = 0;

        // Architecture match score.
        score += match (host_arm64, arch) {
            (false, "x64") | (true, "arm64") => 20,
            (_, "universal") => 10,
            (_, "x86") => 2,
            _ => -10,
        };

        // Explicit Windows hint.
        if win {
            score += 6;
        }

        // Strongly prefer verifiable packages.
        if has_checksum {
            score += 15;
        }

        // Format preference: Setup/MSI > Portable zip > Standalone CLI exe.
        score += match mode {
            InstallMode::UserInstaller if is_exe => 9,
            InstallMode::UserInstaller => 8,
            InstallMode::Portable if portable => 7,
            InstallMode::Portable => 5,
            InstallMode::SingleBinaryCli => 4,
            InstallMode::SystemInstaller => 8,
        };

        // Prefer assets matching repository name.
        if !repo_key.is_empty() {
            let asset_key = key(&asset.name);
            if asset_key.starts_with(&repo_key) {
                score += 4;
            } else if asset_key.contains(&repo_key) {
                score += 2;
            }
        }

        let arch_suffix = match arch {
            "x64" => " · x64",
            "arm64" => " · ARM64",
            "x86" => " · x86",
            _ => "",
        };

        scored.push((
            score,
            InstallCandidate {
                name: asset.name.clone(),
                mode,
                recommended: false,
                label: format!("{}{}", mode_display(mode), arch_suffix),
                arch: arch.into(),
                checksum: resolved.state,
                checksum_note: resolved.note,
                digest: resolved.digest,
                checksum_candidates: resolved.candidates,
            },
        ));
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()))
    });

    // Mark the top compatible candidate as recommended.
    if let Some((top_score, top)) = scored.first_mut()
        && *top_score >= 0
    {
        top.recommended = true;
        top.label = format!("推荐 · {}", top.label);
    }

    scored.into_iter().map(|(_, c)| c).collect()
}

pub fn classify_local_state(
    app: Option<(&ManagedApp, Option<String>)>,
    latest_tag: &str,
) -> LocalInstallState {
    let Some((app, detected_version)) = app else {
        return LocalInstallState::NotInstalled;
    };
    let local_raw = detected_version.or_else(|| app.last_known_version.clone());
    let Some(local_raw) = local_raw else {
        return LocalInstallState::InstalledUnknownVersion {
            app_id: app.id.clone(),
            name: app.name.clone(),
            verified: app.verified,
        };
    };
    let Some(local_ver) = version::normalize(&local_raw) else {
        return LocalInstallState::InstalledUnknownVersion {
            app_id: app.id.clone(),
            name: app.name.clone(),
            verified: app.verified,
        };
    };
    let Some(latest_ver) = version::normalize(latest_tag) else {
        return LocalInstallState::InstalledUnknownVersion {
            app_id: app.id.clone(),
            name: app.name.clone(),
            verified: app.verified,
        };
    };
    if local_ver < latest_ver {
        LocalInstallState::UpdateAvailable {
            app_id: app.id.clone(),
            name: app.name.clone(),
            local_version: local_ver.to_string(),
            latest_version: latest_ver.to_string(),
            verified: app.verified,
        }
    } else if local_ver == latest_ver {
        LocalInstallState::UpToDate {
            app_id: app.id.clone(),
            name: app.name.clone(),
            local_version: local_ver.to_string(),
            verified: app.verified,
        }
    } else {
        LocalInstallState::Ahead {
            app_id: app.id.clone(),
            name: app.name.clone(),
            local_version: local_ver.to_string(),
            latest_version: latest_ver.to_string(),
            verified: app.verified,
        }
    }
}

pub fn default_install_dir(repo_name: &str) -> PathBuf {
    let safe = sanitize_folder_name(repo_name);
    directories::BaseDirs::new()
        .map(|d| d.data_local_dir().join("Programs").join(&safe))
        .unwrap_or_else(|| PathBuf::from("Programs").join(&safe))
}

fn sanitize_folder_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.').trim_matches('_');
    if trimmed.is_empty() || files::safe_name(Path::new(trimmed)).is_err() {
        "GitHubApp".into()
    } else {
        trimmed.to_owned()
    }
}

pub fn truncate_notes(notes: &str, max_chars: usize) -> String {
    let trimmed = notes.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    format!("{prefix}…")
}

/// Safely extract a ZIP archive with Zip-Slip, symlink, size, and Windows name guards.
pub fn safe_extract_zip(archive_path: &Path, dest_dir: &Path) -> Result<Vec<PathBuf>> {
    cache::validate_path(dest_dir)?;
    cache::directory(dest_dir, true).context("无法创建安装目录")?;

    let f = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(f).context("无法打开压缩包")?;
    ensure!(archive.len() <= 50_000, "压缩包文件数量过多");

    let staging = tempfile::Builder::new()
        .prefix(".oneup-extract-")
        .tempdir_in(dest_dir)
        .context("无法创建临时解压目录")?;

    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut remaining: u64 = 4 * 1024 * 1024 * 1024;

    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        ensure!(!entry.is_symlink(), "压缩包包含符号链接，已拒绝解压");

        let raw_name = entry.name().replace('\\', "/");
        ensure!(
            !raw_name.starts_with('/') && !raw_name.contains('\0'),
            "压缩包包含不安全的路径"
        );
        let rel = PathBuf::from(&raw_name);
        files::safe_name(&rel).context("压缩包包含不安全的文件路径")?;

        let staged_path = staging.path().join(format!("stage-{i}"));
        let mut out = File::create_new(&staged_path)?;
        let n = io::copy(&mut entry.take(remaining + 1), &mut out)?;
        remaining = remaining
            .checked_sub(n)
            .context("解压后文件总大小超过 4 GiB")?;
        files.push((rel, staged_path));
    }

    ensure!(!files.is_empty(), "压缩包内没有可解压的文件");

    // Strip a single common top-level wrapper folder if present.
    let first_root = files[0].0.components().next().and_then(|c| match c {
        Component::Normal(s) => Some(s.to_owned()),
        _ => None,
    });
    if let Some(root) = first_root
        && files
            .iter()
            .all(|(p, _)| p.starts_with(&root) && p.components().count() > 1)
    {
        for (rel, _) in &mut files {
            *rel = rel.strip_prefix(&root)?.into();
        }
    }

    // Verify no duplicate target paths and no traversal or symlink targets.
    let mut seen = HashSet::new();
    for (rel, _) in &files {
        files::safe_name(rel)?;
        ensure!(
            seen.insert(rel.to_string_lossy().to_lowercase()),
            "压缩包内存在重复路径"
        );
        let mut cursor = dest_dir.to_owned();
        for part in rel.iter() {
            cursor.push(part);
            files::regular(&cursor)?;
        }
    }

    let mut extracted = Vec::with_capacity(files.len());
    for (rel, staged_path) in files {
        let target = dest_dir.join(&rel);
        if let Some(parent) = target.parent() {
            cache::directory(parent, true)?;
        }
        let mut out = File::create(&target)?;
        io::copy(&mut File::open(&staged_path)?, &mut out)?;
        out.sync_all()?;
        #[cfg(unix)]
        if target
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = out.set_permissions(fs::Permissions::from_mode(0o755));
        }
        extracted.push(target);
    }

    Ok(extracted)
}

fn is_helper_exe(stem_lower: &str, repo_key: &str) -> bool {
    let prefixes = [
        "unins",
        "uninstall",
        "crashpad",
        "crashreport",
        "elevate",
        "vc_redist",
        "dxsetup",
        "squirrel",
        "updated",
    ];
    if prefixes.iter().any(|p| stem_lower.starts_with(p)) {
        return true;
    }
    stem_lower.starts_with("update") && !repo_key.starts_with("update")
}

/// Find the best main `.exe` inside an extracted portable directory.
pub fn detect_main_executable(root: &Path, repo_name: &str) -> Result<PathBuf> {
    let repo_key = key(repo_name);
    let mut candidates: Vec<(i32, usize, u64, PathBuf)> = Vec::new();
    let mut stack = vec![(root.to_owned(), 0usize)];

    while let Some((dir, depth)) = stack.pop() {
        if depth > 4 {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_symlink() {
                continue;
            }
            if meta.is_dir() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if !name.starts_with(".oneup-") {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !meta.is_file()
                || !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
            {
                continue;
            }
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if is_helper_exe(&stem, &repo_key) {
                continue;
            }
            let stem_key = key(&stem);
            let name_score = if !repo_key.is_empty() && stem_key == repo_key {
                30
            } else if !repo_key.is_empty() && stem_key.starts_with(&repo_key) {
                20
            } else if !repo_key.is_empty() && stem_key.contains(&repo_key) {
                12
            } else {
                0
            };
            candidates.push((name_score, depth, meta.len(), path));
        }
    }

    candidates.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| a.3.cmp(&b.3))
    });

    candidates
        .into_iter()
        .next()
        .map(|(_, _, _, p)| p)
        .context("解压后未找到主程序（.exe），请手动选择目录添加")
}

fn target_cli_filename(asset_name: &str, repo_name: &str) -> String {
    let lower = asset_name.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        let stem = Path::new(asset_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(repo_name);
        let cleaned = sanitize_folder_name(stem);
        let repo_clean = sanitize_folder_name(repo_name);
        if key(&cleaned).starts_with(&key(&repo_clean)) && cleaned.len() > repo_clean.len() + 2 {
            format!("{repo_clean}.exe")
        } else {
            format!("{cleaned}.exe")
        }
    } else {
        format!("{}.exe", sanitize_folder_name(repo_name))
    }
}

impl Desktop {
    pub fn subscribe(&self, url: &str, notes: String) -> Result<String> {
        let parsed = parse_github_url(url)?;
        let app =
            ManagedApp::subscription(parsed.repository, parsed.tag.unwrap_or_default(), notes)?;
        ensure!(
            !self
                .store
                .apps()?
                .iter()
                .any(|a| a.watch.is_some() && a.repository.eq_ignore_ascii_case(&app.repository)),
            "已关注该项目"
        );
        self.store.save(&app)?;
        Ok(app.id)
    }

    pub async fn inspect_github_install(&self, url: &str) -> Result<GitHubInstallPreview> {
        self.inspect_with(url, &self.github()?).await
    }
    pub(crate) async fn inspect_with(
        &self,
        url: &str,
        client: &crate::source::GitHubReleaseSource,
    ) -> Result<GitHubInstallPreview> {
        let parsed = parse_github_url(url)?;
        let release_info = client
            .release_by_tag(&parsed.repository, parsed.tag.as_deref())
            .await
            .map_err(anyhow::Error::msg)?;
        let (release, notes, published_at, used_web_fallback) = match release_info {
            Some(info) => info,
            None if parsed.tag.is_none() => {
                // GitHub returns 404 both for an unknown repo and for one awaiting its first release.
                let info = client
                    .get::<serde_json::Value>(format!("repos/{}", parsed.repository))
                    .await
                    .map_err(anyhow::Error::msg)?
                    .context("找不到仓库，请检查链接和访问权限")?;
                ensure!(
                    info["full_name"]
                        .as_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case(&parsed.repository)),
                    "无法确认 GitHub 仓库"
                );
                (
                    Release {
                        tag_name: String::new(),
                        assets: vec![],
                    },
                    None,
                    None,
                    false,
                )
            }
            None => bail!("未找到对应的发布版本，请检查链接"),
        };

        let repo_name = parsed
            .repository
            .split_once('/')
            .map(|(_, r)| r)
            .unwrap_or(&parsed.repository)
            .to_owned();

        let apps = self.store.apps()?;
        let watching = apps
            .iter()
            .any(|a| a.watch.is_some() && a.repository.eq_ignore_ascii_case(&parsed.repository));
        let existing = apps
            .into_iter()
            .filter(|a| a.watch.is_none())
            .find(|a| a.repository.eq_ignore_ascii_case(&parsed.repository));
        let local_info = if let Some(ref app) = existing {
            let detected = version::detect(&app.as_app()).await.map(|v| v.normalized);
            Some((app, detected))
        } else {
            None
        };
        let local_state = classify_local_state(local_info, &release.tag_name);

        let candidates = rank_candidates_for_arch(&repo_name, &release, host_is_arm64());
        let release_url = crate::storage::release_link(&parsed.repository, &release.tag_name);

        let suggested_dir = self
            .store
            .settings()?
            .default_install_dir
            .map(|p| p.join(sanitize_folder_name(&repo_name)));
        Ok(GitHubInstallPreview {
            watching,
            suggested_dir: suggested_dir.clone(),
            repository: parsed.repository,
            repo_name: repo_name.clone(),
            tag_name: release.tag_name,
            release_url,
            published_at,
            release_notes: notes.unwrap_or_default(),
            default_install_dir: suggested_dir.unwrap_or_else(|| default_install_dir(&repo_name)),
            local_state,
            candidates,
            used_web_fallback,
        })
    }

    pub async fn install_from_github_release(
        &self,
        req: InstallRequest,
        emit: &Progress<'_>,
    ) -> Result<InstallResult> {
        let parsed = parse_github_url(&req.url)?;
        let client = self.github()?;
        let (release, _, _, _) = client
            .release_by_tag(&parsed.repository, parsed.tag.as_deref())
            .await
            .map_err(anyhow::Error::msg)?
            .context("未找到对应的发布版，请重新检查链接")?;

        let repo_name = parsed
            .repository
            .split_once('/')
            .map(|(_, r)| r)
            .unwrap_or(&parsed.repository)
            .to_owned();
        let display_name = req
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&repo_name)
            .to_owned();

        let asset_name = req.asset_name.trim().to_owned();
        let lower = asset_name.to_ascii_lowercase();
        ensure!(
            release
                .assets
                .iter()
                .filter(|a| a.name == asset_name)
                .count()
                == 1,
            "安装包已变化或不存在，请重新检查链接"
        );
        ensure!(
            lower.ends_with(".exe") || lower.ends_with(".msi") || lower.ends_with(".zip"),
            "暂不支持该安装包格式"
        );

        let digest = download::digest(&release, &asset_name)?;
        let checksum_candidates = match download::candidates(&release, &asset_name) {
            Ok(list) => list,
            Err(_) if digest.is_some() => vec![],
            Err(e) => return Err(e),
        };
        ensure!(
            digest.is_some() || !checksum_candidates.is_empty(),
            "作者未提供 SHA-256 校验信息，已停止自动安装，请前往发布页手动下载"
        );
        let (checksum_asset, checksum_digest) = if checksum_candidates.len() == 1 {
            let (name, h) = &checksum_candidates[0];
            (Some(name.clone()), h.clone())
        } else {
            (None, None)
        };

        let _guard = updater::lock(&self.paths)?;
        let settings = self.store.settings()?;
        let root = cache::root(&self.paths, &settings)?;
        let job = tempfile::Builder::new()
            .prefix(&format!("job-{}", Uuid::new_v4()))
            .rand_bytes(0)
            .tempdir_in(&root)?
            .keep();

        let install_dir = req
            .install_dir
            .clone()
            .or_else(|| {
                settings
                    .default_install_dir
                    .as_ref()
                    .map(|p| p.join(sanitize_folder_name(&repo_name)))
            })
            .unwrap_or_else(|| default_install_dir(&repo_name));
        let placeholder_exe = install_dir.join(format!("{}.exe", sanitize_folder_name(&repo_name)));
        let download_app = ManagedApp::new(
            display_name.clone(),
            placeholder_exe,
            req.mode,
            parsed.repository.clone(),
        )?;
        let plan = UpdatePlan {
            app_id: download_app.id.clone(),
            mode: req.mode,
            target: download_app.executable.clone(),
            asset: asset_name.clone(),
            from_version: None,
            to_version: release.tag_name.clone(),
            elevated: false,
            checksum_digest,
            checksum_asset,
            checksum_candidates,
            digest,
        };

        let engine = Engine::new(&self.paths, &self.store, &NativeLauncher)?;
        let result = async {
            let (package, status) = engine.download(&download_app, &plan, &job, emit).await?;
            ensure!(
                matches!(status, ChecksumStatus::Verified(_)),
                "安装包校验未通过，已停止安装"
            );

            if !settings.auto_clean_downloads {
                let _ = cache::retain(&root, &package, &display_name, &release.tag_name, &asset_name);
            }

            let outcome = match req.mode {
                InstallMode::Portable => {
                    ensure!(lower.ends_with(".zip"), "便携版安装仅支持 .zip 压缩包");
                    cache::validate_path(&install_dir)?;
                    emit(updater::UpdateProgressEvent::Installing);
                    safe_extract_zip(&package, &install_dir)?;
                    let main_exe = detect_main_executable(&install_dir, &repo_name)?;
                    let mut app = ManagedApp::new(
                        display_name.clone(),
                        main_exe.clone(),
                        InstallMode::Portable,
                        parsed.repository.clone(),
                    )?;
                    app.verified = true;
                    app.evidence = vec![("GitHub".into(), "从 GitHub 链接安装".into())];
                    app.last_known_version = version::detect(&app.as_app())
                        .await
                        .map(|v| v.normalized)
                        .or_else(|| version::normalize(&release.tag_name).map(|v| v.to_string()));
                    if updater::matched_asset(&app, &release).is_none() {
                        app.asset_pattern = None;
                    }
                    self.store.register_install(&mut app)?;
                    (
                        app.id,
                        main_exe,
                        InstallMode::Portable,
                        true,
                        format!("已校验并安装 {display_name} {}", release.tag_name),
                    )
                }
                InstallMode::SingleBinaryCli => {
                    ensure!(lower.ends_with(".exe"), "单文件命令行工具仅支持 .exe");
                    cache::validate_path(&install_dir)?;
                    cache::directory(&install_dir, true).context("无法创建安装目录")?;
                    emit(updater::UpdateProgressEvent::Installing);
                    let target_exe = install_dir.join(target_cli_filename(&asset_name, &repo_name));
                    files::regular(&target_exe)?;
                    fs::copy(&package, &target_exe).context("无法写入目标程序文件")?;
                    let mut app = ManagedApp::new(
                        display_name.clone(),
                        target_exe.clone(),
                        InstallMode::SingleBinaryCli,
                        parsed.repository.clone(),
                    )?;
                    app.verified = true;
                    app.evidence = vec![("GitHub".into(), "从 GitHub 链接安装".into())];
                    app.last_known_version = version::detect(&app.as_app())
                        .await
                        .map(|v| v.normalized)
                        .or_else(|| version::normalize(&release.tag_name).map(|v| v.to_string()));
                    self.store.register_install(&mut app)?;
                    (
                        app.id,
                        target_exe,
                        InstallMode::SingleBinaryCli,
                        true,
                        format!("已校验并安装 {display_name} {}", release.tag_name),
                    )
                }
                InstallMode::UserInstaller | InstallMode::SystemInstaller => {
                    ensure!(
                        lower.ends_with(".exe") || lower.ends_with(".msi"),
                        "安装版仅支持 .exe 或 .msi"
                    );
                    let opts = ScanOptions::default();
                    let before_exes: HashSet<String> = scanner::discover(&opts)
                        .into_iter()
                        .map(|a| a.executable.to_string_lossy().to_lowercase())
                        .collect();

                    let installer_plan = InstallerPlan::fresh(
                        &package,
                        &asset_name,
                        req.mode,
                        req.installer_mode.unwrap_or(crate::storage::InstallerExecutionMode::Interactive),
                        req.install_dir.as_deref(),
                    )?;
                    emit(updater::UpdateProgressEvent::Installing);
                    let code = NativeLauncher.launch(&installer_plan)?;
                    ensure!(
                        code == 0 || (installer_plan.flavor == updater::InstallerFlavor::Msi && code == 3010),
                        "安装程序退出，错误代码 {code}"
                    );

                    emit(updater::UpdateProgressEvent::VerifyingInstall);
                    let after_apps = scanner::discover(&opts);
                    let name_key = key(&display_name);
                    let repo_key = key(&repo_name);
                    let matches_name = |a: &scanner::App| {
                        let ak = key(&a.name);
                        let ek = a
                            .executable
                            .file_stem()
                            .map(|s| key(&s.to_string_lossy()))
                            .unwrap_or_default();
                        (!repo_key.is_empty() && (ak.contains(&repo_key) || ek.contains(&repo_key)))
                            || (!name_key.is_empty()
                                && (ak.contains(&name_key) || ek.contains(&name_key)))
                    };
                    let new_apps: Vec<_> = after_apps
                        .iter()
                        .filter(|a| !before_exes.contains(&a.executable.to_string_lossy().to_lowercase()))
                        .collect();

                    let found = new_apps
                        .iter()
                        .copied()
                        .find(|a| matches_name(a))
                        .or_else(|| after_apps.iter().find(|a| matches_name(a)))
                        .or_else(|| (new_apps.len() == 1).then(||new_apps[0]));

                    if let Some(detected) = found {
                        let mut app = ManagedApp::new(
                            display_name.clone(),
                            detected.executable.clone(),
                            detected.mode,
                            parsed.repository.clone(),
                        )?;
                        app.verified = true;
                        app.evidence = vec![("GitHub".into(), "从 GitHub 链接安装".into())];
                        app.last_known_version = version::detect(&app.as_app())
                            .await
                            .map(|v| v.normalized)
                            .or_else(|| version::normalize(&release.tag_name).map(|v| v.to_string()));
                        self.store.register_install(&mut app)?;
                        (
                            app.id,
                            detected.executable.clone(),
                            detected.mode,
                            true,
                            format!("已安装并自动跟踪 {display_name} {}", release.tag_name),
                        )
                    } else {
                        (
                            String::new(),
                            PathBuf::new(),
                            req.mode,
                            false,
                            "安装程序已完成，暂未自动定位主程序。请点击「扫描本机」或手动选择已安装的 .exe。"
                                .into(),
                        )
                    }
                }
            };

            Ok::<_, anyhow::Error>(outcome)
        }
        .await;

        emit(updater::UpdateProgressEvent::CleaningUp);
        let cleaned_bytes = cache::finish(&job).unwrap_or(0);

        let (app_id, executable, mode, registered, message) = result?;
        Ok(InstallResult {
            app_id,
            name: display_name,
            version: release.tag_name,
            executable,
            mode,
            registered,
            message,
            cleaned_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::Asset;
    use std::io::Write;

    #[test]
    fn parses_valid_and_rejects_invalid_github_urls() {
        assert_eq!(
            parse_github_url("owner/repo").unwrap(),
            ParsedGitHubRef {
                repository: "owner/repo".into(),
                tag: None,
                release_url: "https://github.com/owner/repo/releases/latest".into(),
            }
        );
        assert_eq!(
            parse_github_url("https://github.com/york1228/OneUp/")
                .unwrap()
                .repository,
            "york1228/OneUp"
        );
        assert_eq!(
            parse_github_url("https://github.com/york1228/OneUp.git")
                .unwrap()
                .repository,
            "york1228/OneUp"
        );
        assert_eq!(
            parse_github_url("https://github.com/york1228/OneUp/releases")
                .unwrap()
                .tag,
            None
        );
        assert_eq!(
            parse_github_url("https://github.com/york1228/OneUp/releases/latest")
                .unwrap()
                .tag,
            None
        );
        let tagged = parse_github_url(
            "https://github.com/york1228/OneUp/releases/tag/v0.2.2?tab=readme#top",
        )
        .unwrap();
        assert_eq!(tagged.repository, "york1228/OneUp");
        assert_eq!(tagged.tag.as_deref(), Some("v0.2.2"));
        assert_eq!(
            tagged.release_url,
            "https://github.com/york1228/OneUp/releases/tag/v0.2.2"
        );

        for invalid in [
            "",
            "owner",
            "https://evil.com/owner/repo",
            "https://github.com.evil.com/owner/repo",
            "https://user@github.com/owner/repo",
            "https://github.com/owner/repo/releases/tag/../../evil",
            "https://github.com/owner/repo/issues/12",
            "owner/repo with space",
        ] {
            assert!(
                parse_github_url(invalid).is_err(),
                "expected err for {invalid}"
            );
        }
    }

    #[test]
    fn ranks_windows_candidates_by_arch_checksum_and_mode() {
        let digest = Some(format!("sha256:{}", "a".repeat(64)));
        let release = Release {
            tag_name: "v1.2.3".into(),
            assets: vec![
                Asset {
                    name: "Demo-1.2.3-macos-arm64.dmg".into(),
                    digest: digest.clone(),
                },
                Asset {
                    name: "Demo-1.2.3-linux-x86_64.AppImage".into(),
                    digest: digest.clone(),
                },
                Asset {
                    name: "Demo-1.2.3-win-arm64-setup.exe".into(),
                    digest: digest.clone(),
                },
                Asset {
                    name: "Demo-1.2.3-win-x64-portable.zip".into(),
                    digest: digest.clone(),
                },
                Asset {
                    name: "Demo-1.2.3-win-x64-setup.exe".into(),
                    digest: digest.clone(),
                },
                Asset {
                    name: "Demo-1.2.3-win-x64-cli.exe".into(),
                    digest: None,
                },
            ],
        };

        let x64 = rank_candidates_for_arch("Demo", &release, false);
        assert_eq!(x64.len(), 3);
        assert_eq!(x64[0].name, "Demo-1.2.3-win-x64-setup.exe");
        assert!(x64[0].recommended);
        assert_eq!(x64[0].checksum, ChecksumState::OfficialDigest);
        assert_eq!(x64[1].name, "Demo-1.2.3-win-x64-portable.zip");
        assert!(!x64[1].recommended);
        assert_eq!(x64[2].name, "Demo-1.2.3-win-x64-cli.exe");
        assert_eq!(x64[2].checksum, ChecksumState::Missing);
        assert!(x64.iter().all(|c| !c.name.contains("arm64")));

        let arm64 = rank_candidates_for_arch("Demo", &release, true);
        assert_eq!(arm64[0].name, "Demo-1.2.3-win-arm64-setup.exe");
        assert!(arm64[0].recommended);
    }

    #[test]
    fn prefers_verified_manifest_over_unverified_setup() {
        let release = Release {
            tag_name: "v2.0.0".into(),
            assets: vec![
                Asset {
                    name: "Tool-Setup.exe".into(),
                    digest: None,
                },
                Asset {
                    name: "Tool-Portable-x64.zip".into(),
                    digest: None,
                },
                Asset {
                    name: "Tool-Portable-x64.zip.sha256".into(),
                    digest: None,
                },
            ],
        };
        let ranked = rank_candidates_for_arch("Tool", &release, false);
        assert_eq!(ranked[0].name, "Tool-Portable-x64.zip");
        assert_eq!(ranked[0].checksum, ChecksumState::ManifestMatched);
        assert!(ranked[0].recommended);
        assert_eq!(ranked[1].name, "Tool-Setup.exe");
        assert_eq!(ranked[1].checksum, ChecksumState::Missing);
    }

    #[test]
    fn safe_extract_zip_blocks_zip_slip_and_strips_single_root() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let evil_zip = dir.path().join("evil.zip");
        {
            let mut w = zip::ZipWriter::new(File::create(&evil_zip)?);
            let opts = zip::write::SimpleFileOptions::default();
            w.start_file("../escape.exe", opts)?;
            w.write_all(b"boom")?;
            w.finish()?;
        }
        assert!(safe_extract_zip(&evil_zip, &dir.path().join("out-evil")).is_err());

        let reserved_zip = dir.path().join("reserved.zip");
        {
            let mut w = zip::ZipWriter::new(File::create(&reserved_zip)?);
            let opts = zip::write::SimpleFileOptions::default();
            w.start_file("CON.exe", opts)?;
            w.write_all(b"bad")?;
            w.finish()?;
        }
        assert!(safe_extract_zip(&reserved_zip, &dir.path().join("out-reserved")).is_err());

        let good_zip = dir.path().join("good.zip");
        {
            let mut w = zip::ZipWriter::new(File::create(&good_zip)?);
            let opts = zip::write::SimpleFileOptions::default();
            w.start_file("MyApp-v1.0/uninstall.exe", opts)?;
            w.write_all(b"uninstaller-bigger-file-data")?;
            w.start_file("MyApp-v1.0/MyApp.exe", opts)?;
            w.write_all(b"main-binary")?;
            w.start_file("MyApp-v1.0/sub/helper.exe", opts)?;
            w.write_all(b"helper")?;
            w.finish()?;
        }
        let dest = dir.path().join("installed");
        let files = safe_extract_zip(&good_zip, &dest)?;
        assert_eq!(files.len(), 3);
        assert!(dest.join("MyApp.exe").is_file());
        let main = detect_main_executable(&dest, "MyApp")?;
        assert_eq!(main, dest.join("MyApp.exe"));
        Ok(())
    }

    #[test]
    fn classifies_local_install_states_accurately() -> Result<()> {
        assert_eq!(
            classify_local_state(None, "v1.0.0"),
            LocalInstallState::NotInstalled
        );

        let dir = tempfile::tempdir()?;
        let mut app = ManagedApp::new(
            "Sample".into(),
            dir.path().join("Sample.exe"),
            InstallMode::Portable,
            "owner/Sample".into(),
        )?;
        app.last_known_version = Some("1.2.0".into());

        assert!(matches!(
            classify_local_state(Some((&app, Some("1.2.0".into()))), "v1.2.0"),
            LocalInstallState::UpToDate { .. }
        ));
        assert!(matches!(
            classify_local_state(Some((&app, Some("1.2.0".into()))), "v1.3.0"),
            LocalInstallState::UpdateAvailable { .. }
        ));
        assert!(matches!(
            classify_local_state(Some((&app, Some("1.5.0".into()))), "v1.3.0"),
            LocalInstallState::Ahead { .. }
        ));
        app.last_known_version = None;
        assert!(matches!(
            classify_local_state(Some((&app, None)), "v1.3.0"),
            LocalInstallState::InstalledUnknownVersion { .. }
        ));
        Ok(())
    }
}
