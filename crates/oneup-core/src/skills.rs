//! AI Skills multi-directory scanning, SKILL.md parsing, symlink/junction deduplication,
//! three-layer source recognition (Git, Lockfile/Manifest, Local/Manual GitHub),
//! local modification protection, diff preview truncation, snapshot backup, and 14-day rollback.
use crate::{
    source::{GitHubReleaseSource, valid_repo, with_proxy},
    storage::{AppPaths, Settings, StateStore},
    updater::{self, cache},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use uuid::Uuid;

pub const SKILL_RETENTION: i64 = 14 * 24 * 60 * 60;
const MAX_DIFF_LINES: usize = 200;
const MAX_DIFF_BYTES: usize = 16 * 1024;
const MAX_SKILL_FILES: usize = 500;
const MAX_SKILL_FILE_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillPresetDir {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
    pub exists: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
struct PresetSpec {
    id: &'static str,
    label: &'static str,
    rel: &'static str,
}

const PRESET_DIRS: &[PresetSpec] = &[
    PresetSpec {
        id: "agents",
        label: "通用 (.agents)",
        rel: ".agents/skills",
    },
    PresetSpec {
        id: "claude",
        label: "Claude",
        rel: ".claude/skills",
    },
    PresetSpec {
        id: "gemini-config",
        label: "Gemini",
        rel: ".gemini/config/skills",
    },
    PresetSpec {
        id: "gemini",
        label: "Gemini",
        rel: ".gemini/skills",
    },
    PresetSpec {
        id: "codex",
        label: "Codex",
        rel: ".codex/skills",
    },
    PresetSpec {
        id: "cursor",
        label: "Cursor",
        rel: ".cursor/skills",
    },
];

fn user_home() -> Option<PathBuf> {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
}

pub fn preset_dirs(settings: &Settings) -> Vec<SkillPresetDir> {
    let Some(home) = user_home() else {
        return vec![];
    };
    PRESET_DIRS
        .iter()
        .map(|spec| {
            let path = spec
                .rel
                .split('/')
                .fold(home.clone(), |acc, seg| acc.join(seg));
            let path = strip_verbatim_prefix(&path);
            let exists = path.is_dir();
            let enabled = !settings
                .skill_presets_disabled
                .iter()
                .any(|id| id == spec.id);
            SkillPresetDir {
                id: spec.id.to_owned(),
                label: spec.label.to_owned(),
                path,
                exists,
                enabled,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillEntry {
    pub tool_label: String,
    pub preset_id: Option<String>,
    pub link_path: PathBuf,
    pub is_symlink: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SkillSource {
    Git {
        repo_root: PathBuf,
        subpath: String,
        remote_url: String,
        branch: String,
        head_commit: Option<String>,
        github_repo: Option<String>,
    },
    Lockfile {
        lockfile_path: PathBuf,
        github_repo: String,
        git_ref: String,
        subpath: String,
        tracked_ref: Option<String>,
    },
    ManualGithub {
        github_repo: String,
        git_ref: String,
        subpath: String,
        tracked_ref: Option<String>,
    },
    Local,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum SkillStatus {
    Local,
    UpToDate,
    UpdateAvailable,
    LocalModified,
    Skipped,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    pub canonical_path: PathBuf,
    pub entries: Vec<SkillEntry>,
    pub source: SkillSource,
    pub local_fingerprint: Option<String>,
    pub baseline_fingerprint: Option<String>,
    #[serde(default)]
    pub baseline_files: BTreeMap<String, String>,
    pub skipped_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillCheckRecord {
    pub skill_id: String,
    pub checked_at: i64,
    pub status: SkillStatus,
    pub remote_ref: Option<String>,
    pub remote_version: Option<String>,
    pub summary: Option<String>,
    pub changed_files: Vec<String>,
    pub diff_preview: Option<String>,
    pub diff_truncated: bool,
    pub local_modified: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillRollbackRecord {
    pub skill_id: String,
    pub created_at: i64,
    pub generation: String,
    pub from_ref: Option<String>,
    pub to_ref: Option<String>,
    pub snapshot_path: PathBuf,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillRollbackInfo {
    pub from_ref: Option<String>,
    pub expires_at: i64,
    pub generation: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub canonical_path: PathBuf,
    pub entries: Vec<SkillEntry>,
    pub shared_symlink: bool,
    pub source: SkillSource,
    pub status: SkillStatus,
    pub checked_at: Option<i64>,
    pub remote_ref: Option<String>,
    pub remote_version: Option<String>,
    pub summary: Option<String>,
    pub changed_files: Vec<String>,
    pub diff_preview: Option<String>,
    pub diff_truncated: bool,
    pub local_modified: Vec<String>,
    pub skipped_ref: Option<String>,
    pub error: Option<String>,
    pub rollback: Option<SkillRollbackInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillScanResult {
    pub skills: Vec<SkillView>,
    pub discovered_roots: Vec<SkillPresetDir>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkillUpdateResult {
    pub skill_id: String,
    pub name: String,
    pub updated: bool,
    pub message: String,
    pub rollback_available: bool,
}

/// Strip Windows extended-length path prefixes (`\\?\` and `\\?\UNC\`)
/// and normalize separators so Windows paths never mix `/` and `\`.
pub fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    let stripped = if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        s.into_owned()
    };
    #[cfg(windows)]
    {
        PathBuf::from(stripped.replace('/', "\\"))
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(stripped)
    }
}

pub fn is_reparse_or_symlink(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

pub fn canonical_clean(path: &Path) -> PathBuf {
    fs::canonicalize(path)
        .map(|p| strip_verbatim_prefix(&p))
        .unwrap_or_else(|_| strip_verbatim_prefix(path))
}

fn stable_skill_id(canonical: &Path) -> String {
    let norm = canonical
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    let digest = Sha256::digest(norm.as_bytes());
    format!("skill-{:x}", digest)[..22].to_owned()
}

/// Parse `SKILL.md` YAML frontmatter (`name`, `description`) with Markdown fallback.
pub fn parse_skill_md(dir: &Path) -> (String, String) {
    let fallback_name = dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("skill")
        .to_owned();
    let path = dir.join("SKILL.md");
    let Ok(file) = File::open(&path) else {
        return (fallback_name, String::new());
    };
    let mut text = String::new();
    if file.take(256 * 1024).read_to_string(&mut text).is_err() {
        return (fallback_name, String::new());
    }
    parse_skill_md_text(&text, &fallback_name)
}

pub fn parse_skill_md_text(raw: &str, fallback_name: &str) -> (String, String) {
    let content = raw.trim_start_matches('\u{feff}');
    let mut name = None::<String>;
    let mut description = None::<String>;
    let mut body = content;

    if let Some(after_open) = content
        .strip_prefix("---\r\n")
        .or_else(|| content.strip_prefix("---\n"))
        && let Some((yaml, rest)) = after_open
            .split_once("\r\n---")
            .or_else(|| after_open.split_once("\n---"))
    {
        body = rest.trim_start_matches(['\r', '\n']);
        if let Ok(Value::Object(map)) = serde_yaml_ng::from_str::<Value>(yaml) {
            name = map
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            description = map
                .get("description")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().lines().collect::<Vec<_>>().join(" "))
                .filter(|s| !s.is_empty());
        }
    }

    if name.is_none() {
        for line in body.lines() {
            if let Some(heading) = line.trim().strip_prefix("# ") {
                let h = heading.trim();
                if !h.is_empty() {
                    name = Some(h.to_owned());
                    break;
                }
            }
        }
    }
    if description.is_none() {
        let mut para = Vec::new();
        for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                if !para.is_empty() {
                    break;
                }
                continue;
            }
            if trimmed.starts_with('#') || trimmed.starts_with("```") {
                if !para.is_empty() {
                    break;
                }
                continue;
            }
            para.push(trimmed);
            if para.len() >= 2 {
                break;
            }
        }
        if !para.is_empty() {
            description = Some(para.join(" "));
        }
    }

    let final_name = name.unwrap_or_else(|| fallback_name.to_owned());
    let final_desc = description
        .unwrap_or_default()
        .chars()
        .take(240)
        .collect::<String>();
    (final_name, final_desc)
}

/// Safely truncate a unified diff preview by lines and bytes, marking binary files.
pub fn truncate_diff_preview(raw: &str) -> (String, bool) {
    let mut lines = Vec::new();
    let mut bytes = 0usize;
    let mut truncated = false;
    for line in raw.lines() {
        if lines.len() >= MAX_DIFF_LINES || bytes + line.len() + 1 > MAX_DIFF_BYTES {
            truncated = true;
            break;
        }
        if line.starts_with("Binary files ") || line.starts_with("GIT binary patch") {
            lines.push(line.to_owned());
            bytes += line.len() + 1;
            continue;
        }
        lines.push(line.to_owned());
        bytes += line.len() + 1;
    }
    (lines.join("\n"), truncated)
}

/// Parse a GitHub repository or `/tree/<branch>/<subpath>` URL cleanly and safely.
pub fn parse_github_skill_url(input: &str) -> Result<(String, String, String)> {
    let raw = input.trim().trim_end_matches('/');
    ensure!(!raw.is_empty(), "请输入 GitHub 仓库或子目录链接");
    let lower_raw = raw.to_ascii_lowercase();
    ensure!(
        !raw.contains("..") && !lower_raw.contains("%2e%2e") && !raw.contains('\\'),
        "链接包含不安全的路径片段"
    );

    // Bare owner/repo
    if !raw.contains("://") && !raw.starts_with("github.com/") {
        let clean = raw.strip_suffix(".git").unwrap_or(raw);
        ensure!(valid_repo(clean), "请输入 owner/repo 或 GitHub 仓库链接");
        return Ok((clean.to_owned(), "main".into(), String::new()));
    }

    let with_scheme = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("https://{raw}")
    };
    let url = reqwest::Url::parse(&with_scheme).context("GitHub 链接格式无效")?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url
                .host_str()
                .is_some_and(|h| h.eq_ignore_ascii_case("github.com")),
        "仅支持 https://github.com/ 链接"
    );
    let segs: Vec<&str> = url
        .path()
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    ensure!(segs.len() >= 2, "链接缺少仓库名");
    let owner = segs[0];
    let repo = segs[1].strip_suffix(".git").unwrap_or(segs[1]);
    let full = format!("{owner}/{repo}");
    ensure!(valid_repo(&full), "无效的 GitHub 仓库地址");

    if segs.len() == 2 {
        return Ok((full, "main".into(), String::new()));
    }
    if matches!(segs[2], "tree" | "blob") && segs.len() >= 4 {
        let git_ref = segs[3].to_owned();
        ensure!(
            !git_ref.is_empty()
                && !git_ref.contains("..")
                && git_ref
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b)),
            "分支或标签名称无效"
        );
        let subpath_segs = if segs[2] == "blob" && segs.len() > 4 {
            &segs[4..segs.len() - 1]
        } else {
            &segs[4..]
        };
        for seg in subpath_segs {
            ensure!(
                !seg.is_empty()
                    && *seg != "."
                    && *seg != ".."
                    && !seg.contains('\\')
                    && !seg.contains(':'),
                "子目录路径不安全"
            );
        }
        return Ok((full, git_ref, subpath_segs.join("/")));
    }
    bail!("支持仓库链接或 /tree/分支/子目录 链接");
}

fn github_repo_from_remote(remote: &str) -> Option<String> {
    let trimmed = remote
        .trim()
        .trim_start_matches("git+")
        .trim_start_matches("ssh://git@")
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let after = trimmed
        .strip_prefix("github.com/")
        .or_else(|| trimmed.strip_prefix("github.com:"))?;
    let clean = after
        .split(['?', '#'])
        .next()?
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let mut parts = clean.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let full = format!("{owner}/{repo}");
    valid_repo(&full).then_some(full)
}

/// Deterministic SHA-256 fingerprint + per-file hash map for a skill directory.
pub fn compute_fingerprint(root: &Path) -> Result<(String, BTreeMap<String, String>)> {
    let mut files = BTreeMap::new();
    collect_file_hashes(root, root, &mut files)?;
    let mut overall = Sha256::new();
    for (rel, hash) in &files {
        overall.update(rel.as_bytes());
        overall.update(b"\0");
        overall.update(hash.as_bytes());
        overall.update(b"\n");
    }
    Ok((format!("{:x}", overall.finalize()), files))
}

fn collect_file_hashes(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) -> Result<()> {
    if out.len() >= MAX_SKILL_FILES {
        return Ok(());
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(());
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if out.len() >= MAX_SKILL_FILES {
            break;
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        if matches!(name, ".git" | "node_modules" | "__pycache__") {
            continue;
        }
        if is_reparse_or_symlink(&path) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            collect_file_hashes(base, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if meta.len() > MAX_SKILL_FILE_BYTES {
                out.insert(rel, format!("size:{}", meta.len()));
                continue;
            }
            let mut hasher = Sha256::new();
            if let Ok(mut f) = File::open(&path) {
                let mut buf = [0u8; 8192];
                while let Ok(n) = f.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buf[..n]);
                }
                out.insert(rel, format!("{:x}", hasher.finalize()));
            }
        }
    }
    Ok(())
}

pub fn diff_baseline_files(
    baseline: &BTreeMap<String, String>,
    current: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut changed = Vec::new();
    for (k, v) in current {
        if baseline.get(k) != Some(v) {
            changed.push(k.clone());
        }
    }
    for k in baseline.keys() {
        if !current.contains_key(k) {
            changed.push(k.clone());
        }
    }
    changed.sort();
    changed
}

fn find_git_root(start: &Path) -> Option<(PathBuf, String)> {
    let home = user_home().map(|h| canonical_clean(&h));
    let mut cur = Some(start);
    let mut depth = 0;
    while let Some(dir) = cur {
        if depth > 6 {
            break;
        }
        if dir.join(".git").exists() {
            let rel = start
                .strip_prefix(dir)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/");
            return Some((dir.to_path_buf(), rel));
        }
        if home.as_deref() == Some(dir) {
            break;
        }
        cur = dir.parent();
        depth += 1;
    }
    None
}

async fn run_git(
    repo_root: &Path,
    args: &[&str],
    timeout_secs: u64,
) -> Result<std::process::Output> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("-C")
        .arg(repo_root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let output = tokio::time::timeout(Duration::from_secs(timeout_secs), cmd.output())
        .await
        .context("git 命令执行超时")?
        .context("无法运行 git，请确认已安装 git")?;
    Ok(output)
}

fn run_git_sync(repo_root: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C")
        .arg(repo_root)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!s.is_empty()).then_some(s)
}

#[derive(Debug, Clone)]
pub struct LockEntry {
    pub lockfile_path: PathBuf,
    pub github_repo: String,
    pub git_ref: String,
    pub subpath: String,
    pub tracked_ref: Option<String>,
}

/// Tolerantly parse `.skill-lock.json` / `skills-lock.json` into a lookup map keyed by skill dir name.
pub fn parse_lockfile_json(path: &Path, raw: &str) -> HashMap<String, LockEntry> {
    let mut map = HashMap::new();
    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return map;
    };
    let entries_obj = val
        .get("skills")
        .and_then(|v| v.as_object())
        .or_else(|| val.as_object());
    let Some(obj) = entries_obj else {
        return map;
    };
    for (key, item) in obj {
        let Some(entry) = item.as_object() else {
            continue;
        };
        let repo = entry
            .get("source")
            .or_else(|| entry.get("repo"))
            .or_else(|| entry.get("repository"))
            .or_else(|| entry.get("sourceUrl"))
            .or_else(|| entry.get("url"))
            .and_then(|v| v.as_str())
            .and_then(|s| {
                let s = s.trim();
                if valid_repo(s) {
                    Some(s.to_owned())
                } else {
                    github_repo_from_remote(s)
                }
            });
        let Some(github_repo) = repo else {
            continue;
        };
        let git_ref = entry
            .get("ref")
            .or_else(|| entry.get("branch"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "main".into());
        let subpath = entry
            .get("skillPath")
            .or_else(|| entry.get("subpath"))
            .or_else(|| entry.get("path"))
            .and_then(|v| v.as_str())
            .map(|s| {
                let norm = s.trim().trim_matches('/').replace('\\', "/");
                norm.strip_suffix("/SKILL.md")
                    .or_else(|| norm.strip_suffix("SKILL.md"))
                    .unwrap_or(&norm)
                    .trim_matches('/')
                    .to_owned()
            })
            .unwrap_or_default();
        let tracked_ref = entry
            .get("skillFolderHash")
            .or_else(|| entry.get("commit"))
            .or_else(|| entry.get("hash"))
            .or_else(|| entry.get("sha"))
            .or_else(|| entry.get("version"))
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        map.insert(
            key.to_ascii_lowercase(),
            LockEntry {
                lockfile_path: path.to_path_buf(),
                github_repo,
                git_ref,
                subpath,
                tracked_ref,
            },
        );
    }
    map
}

fn load_lockfiles(scan_roots: &[PathBuf]) -> HashMap<String, LockEntry> {
    let mut combined = HashMap::new();
    let mut candidates = Vec::new();
    if let Some(home) = user_home() {
        candidates.push(home.join(".agents/.skill-lock.json"));
        candidates.push(home.join(".agents/skills-lock.json"));
    }
    for root in scan_roots {
        candidates.push(root.join(".skill-lock.json"));
        candidates.push(root.join("skills-lock.json"));
        if let Some(parent) = root.parent() {
            candidates.push(parent.join(".skill-lock.json"));
            candidates.push(parent.join("skills-lock.json"));
        }
    }
    for path in candidates {
        if let Some(text) = crate::read_small(&path) {
            for (k, v) in parse_lockfile_json(&path, &text) {
                combined.entry(k).or_insert(v);
            }
        }
    }
    combined
}

/// Scan multiple skill roots, deduplicating symlink/junction aliases by canonical path.
pub fn scan_roots(
    roots: &[(String, Option<String>, PathBuf)],
    existing: &[SkillRecord],
    lockfiles: &HashMap<String, LockEntry>,
) -> Vec<SkillRecord> {
    let mut by_canonical: BTreeMap<String, SkillRecord> = BTreeMap::new();
    let existing_by_id: HashMap<&str, &SkillRecord> =
        existing.iter().map(|s| (s.id.as_str(), s)).collect();
    let mut git_repo_cache: HashMap<PathBuf, (String, String, Option<String>, Option<String>)> =
        HashMap::new();

    for (tool_label, preset_id, root) in roots {
        if !root.is_dir() {
            continue;
        }
        let Ok(children) = fs::read_dir(root) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = children.flatten().map(|e| e.path()).collect();
        paths.sort();

        for entry_path in paths {
            let file_name = entry_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if file_name.starts_with('.') {
                continue;
            }
            let is_link = is_reparse_or_symlink(&entry_path);
            let canonical = canonical_clean(&entry_path);
            if !canonical.is_dir() {
                continue;
            }
            // Consider a directory a skill if it has SKILL.md (or matches existing record / lockfile).
            let has_skill_md = canonical.join("SKILL.md").is_file();
            let dir_key = file_name.to_ascii_lowercase();
            let id = stable_skill_id(&canonical);
            if !has_skill_md
                && !existing_by_id.contains_key(id.as_str())
                && !lockfiles.contains_key(&dir_key)
            {
                continue;
            }

            let entry = SkillEntry {
                tool_label: tool_label.clone(),
                preset_id: preset_id.clone(),
                link_path: strip_verbatim_prefix(&entry_path),
                is_symlink: is_link,
            };

            let key = canonical.to_string_lossy().to_ascii_lowercase();
            if let Some(rec) = by_canonical.get_mut(&key) {
                if !rec.entries.iter().any(|e| {
                    e.link_path
                        .to_string_lossy()
                        .eq_ignore_ascii_case(&entry.link_path.to_string_lossy())
                }) {
                    rec.entries.push(entry);
                }
                continue;
            }

            let (name, description) = parse_skill_md(&canonical);
            let prev = existing_by_id.get(id.as_str()).copied();
            let (local_fp, current_files) = compute_fingerprint(&canonical).unwrap_or_default();

            let source = if let Some((repo_root, subpath)) = find_git_root(&canonical) {
                let (remote_url, branch, head_commit, github_repo) = git_repo_cache
                    .entry(repo_root.clone())
                    .or_insert_with(|| {
                        let remote_url =
                            run_git_sync(&repo_root, &["config", "--get", "remote.origin.url"])
                                .unwrap_or_default();
                        let branch =
                            run_git_sync(&repo_root, &["rev-parse", "--abbrev-ref", "HEAD"])
                                .unwrap_or_else(|| "main".into());
                        let head_commit = run_git_sync(&repo_root, &["rev-parse", "HEAD"]);
                        let github_repo = github_repo_from_remote(&remote_url);
                        (remote_url, branch, head_commit, github_repo)
                    })
                    .clone();
                SkillSource::Git {
                    repo_root: strip_verbatim_prefix(&repo_root),
                    subpath,
                    remote_url,
                    branch,
                    head_commit,
                    github_repo,
                }
            } else if let Some(lock) = lockfiles
                .get(&dir_key)
                .or_else(|| lockfiles.get(&name.to_ascii_lowercase()))
            {
                SkillSource::Lockfile {
                    lockfile_path: lock.lockfile_path.clone(),
                    github_repo: lock.github_repo.clone(),
                    git_ref: lock.git_ref.clone(),
                    subpath: lock.subpath.clone(),
                    tracked_ref: lock.tracked_ref.clone(),
                }
            } else if let Some(SkillSource::ManualGithub { .. }) = prev.map(|p| &p.source) {
                prev.unwrap().source.clone()
            } else {
                SkillSource::Local
            };

            let (baseline_fingerprint, baseline_files) = match prev {
                Some(p) if p.baseline_fingerprint.is_some() => {
                    (p.baseline_fingerprint.clone(), p.baseline_files.clone())
                }
                _ => (Some(local_fp.clone()), current_files),
            };

            by_canonical.insert(
                key,
                SkillRecord {
                    id,
                    name,
                    description,
                    canonical_path: canonical,
                    entries: vec![entry],
                    source,
                    local_fingerprint: Some(local_fp),
                    baseline_fingerprint,
                    baseline_files,
                    skipped_ref: prev.and_then(|p| p.skipped_ref.clone()),
                },
            );
        }
    }

    let mut out: Vec<SkillRecord> = by_canonical.into_values().collect();
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

pub fn scan_and_persist(store: &StateStore) -> Result<SkillScanResult> {
    let settings = store.settings()?;
    let presets = preset_dirs(&settings);
    let mut roots: Vec<(String, Option<String>, PathBuf)> = presets
        .iter()
        .filter(|p| p.exists && p.enabled)
        .map(|p| (p.label.clone(), Some(p.id.clone()), p.path.clone()))
        .collect();
    for custom in &settings.skill_custom_dirs {
        if custom.is_dir() {
            let label = custom
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("自定义")
                .to_owned();
            roots.push((label, None, custom.clone()));
        }
    }
    let root_paths: Vec<PathBuf> = roots.iter().map(|(_, _, p)| p.clone()).collect();
    let lockfiles = load_lockfiles(&root_paths);
    let existing = store.skills()?;
    let scanned = scan_roots(&roots, &existing, &lockfiles);
    let keep_ids: Vec<String> = scanned.iter().map(|s| s.id.clone()).collect();
    store.save_skills(&scanned)?;
    store.delete_missing_skills(&keep_ids)?;
    Ok(SkillScanResult {
        skills: list_views(store)?,
        discovered_roots: presets,
    })
}

fn rollback_info(store: &StateStore, skill_id: &str) -> Result<Option<SkillRollbackInfo>> {
    let Some(rec) = store.skill_rollback(skill_id)? else {
        return Ok(None);
    };
    if rec.created_at.saturating_add(SKILL_RETENTION) <= updater::now()
        || !rec.snapshot_path.is_file()
    {
        return Ok(None);
    }
    Ok(Some(SkillRollbackInfo {
        from_ref: rec.from_ref,
        expires_at: rec.created_at + SKILL_RETENTION,
        generation: rec.generation,
        size_bytes: rec.size_bytes,
    }))
}

pub fn list_views(store: &StateStore) -> Result<Vec<SkillView>> {
    let skills = store.skills()?;
    let mut views = Vec::with_capacity(skills.len());
    for s in skills {
        let check = store.skill_check(&s.id)?;
        let shared_symlink = s.entries.len() > 1 || s.entries.iter().any(|e| e.is_symlink);
        let default_status = match s.source {
            SkillSource::Local => SkillStatus::Local,
            _ => SkillStatus::UpToDate,
        };
        let (
            status,
            checked_at,
            remote_ref,
            remote_version,
            summary,
            changed_files,
            diff_preview,
            diff_truncated,
            local_modified,
            error,
        ) = match check {
            Some(c) => {
                let eff_status = if c.status == SkillStatus::UpdateAvailable
                    && s.skipped_ref.is_some()
                    && s.skipped_ref == c.remote_ref
                {
                    SkillStatus::Skipped
                } else {
                    c.status
                };
                (
                    eff_status,
                    Some(c.checked_at),
                    c.remote_ref,
                    c.remote_version,
                    c.summary,
                    c.changed_files,
                    c.diff_preview,
                    c.diff_truncated,
                    c.local_modified,
                    c.error,
                )
            }
            None => (
                default_status,
                None,
                None,
                None,
                None,
                vec![],
                None,
                false,
                vec![],
                None,
            ),
        };
        let rollback = rollback_info(store, &s.id)?;
        let entries = s
            .entries
            .into_iter()
            .map(|mut e| {
                e.link_path = strip_verbatim_prefix(&e.link_path);
                e
            })
            .collect();
        views.push(SkillView {
            id: s.id,
            name: s.name,
            description: s.description,
            canonical_path: strip_verbatim_prefix(&s.canonical_path),
            entries,
            shared_symlink,
            source: s.source,
            status,
            checked_at,
            remote_ref,
            remote_version,
            summary,
            changed_files,
            diff_preview,
            diff_truncated,
            local_modified,
            skipped_ref: s.skipped_ref,
            error,
            rollback,
        });
    }
    Ok(views)
}

pub fn bind_github_source(store: &StateStore, skill_id: &str, url: &str) -> Result<SkillView> {
    let mut skill = store.skill(skill_id)?.context("找不到该技能，请重新扫描")?;
    let (github_repo, git_ref, subpath) = parse_github_skill_url(url)?;
    skill.source = SkillSource::ManualGithub {
        github_repo,
        git_ref,
        subpath,
        tracked_ref: None,
    };
    skill.skipped_ref = None;
    let (fp, files) = compute_fingerprint(&skill.canonical_path)?;
    skill.local_fingerprint = Some(fp.clone());
    skill.baseline_fingerprint = Some(fp);
    skill.baseline_files = files;
    store.save_skill(&skill)?;
    list_views(store)?
        .into_iter()
        .find(|v| v.id == skill_id)
        .context("技能已移除")
}

pub fn skip_update(store: &StateStore, skill_id: &str, remote_ref: &str) -> Result<SkillView> {
    let mut skill = store.skill(skill_id)?.context("找不到该技能")?;
    skill.skipped_ref = Some(remote_ref.to_owned());
    store.save_skill(&skill)?;
    list_views(store)?
        .into_iter()
        .find(|v| v.id == skill_id)
        .context("技能已移除")
}

/// Check a single skill (read-only — never mutates user working files!).
pub async fn check_skill(
    store: &StateStore,
    github: &GitHubReleaseSource,
    skill_id: &str,
) -> Result<SkillCheckRecord> {
    let mut skill = store.skill(skill_id)?.context("找不到该技能")?;
    let now = updater::now();
    let rec = match skill.source.clone() {
        SkillSource::Local => SkillCheckRecord {
            skill_id: skill.id,
            checked_at: now,
            status: SkillStatus::Local,
            remote_ref: None,
            remote_version: None,
            summary: None,
            changed_files: vec![],
            diff_preview: None,
            diff_truncated: false,
            local_modified: vec![],
            error: None,
        },
        SkillSource::Git {
            repo_root,
            subpath,
            branch,
            head_commit,
            ..
        } => {
            let status_args: Vec<&str> = if subpath.is_empty() {
                vec!["status", "--porcelain"]
            } else {
                vec!["status", "--porcelain", "--", &subpath]
            };
            let local_modified = run_git(&repo_root, &status_args, 10)
                .await
                .ok()
                .filter(|o| o.status.success())
                .map(|o| {
                    String::from_utf8_lossy(&o.stdout)
                        .lines()
                        .filter(|l| l.len() > 3)
                        .map(|l| l[3..].trim().to_owned())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            let fetch = run_git(&repo_root, &["fetch", "--quiet", "origin"], 20).await;
            if let Err(e) = fetch {
                return save_and_return(
                    store,
                    SkillCheckRecord {
                        skill_id: skill.id,
                        checked_at: now,
                        status: if local_modified.is_empty() {
                            SkillStatus::Error
                        } else {
                            SkillStatus::LocalModified
                        },
                        remote_ref: None,
                        remote_version: head_commit.map(|h| h.chars().take(7).collect()),
                        summary: None,
                        changed_files: vec![],
                        diff_preview: None,
                        diff_truncated: false,
                        local_modified,
                        error: Some(format!("拉取远端失败：{e:#}")),
                    },
                );
            }
            let target = format!("origin/{branch}");
            let range = format!("HEAD..{target}");
            let count_args: Vec<&str> = if subpath.is_empty() {
                vec!["rev-list", "--count", &range]
            } else {
                vec!["rev-list", "--count", &range, "--", &subpath]
            };
            let behind: usize = run_git(&repo_root, &count_args, 10)
                .await
                .ok()
                .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
                .unwrap_or(0);
            let remote_sha = run_git(&repo_root, &["rev-parse", &target], 10)
                .await
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());

            let (summary, changed_files, diff_preview, diff_truncated) = if behind > 0 {
                let log_args: Vec<&str> = if subpath.is_empty() {
                    vec!["log", "-1", "--format=%s", &target]
                } else {
                    vec!["log", "-1", "--format=%s", &target, "--", &subpath]
                };
                let summary = run_git(&repo_root, &log_args, 10)
                    .await
                    .ok()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .map(|s| format!("落后 {behind} 个提交：{s}"))
                    .or_else(|| Some(format!("远端有 {behind} 个新提交")));
                let names_args: Vec<&str> = if subpath.is_empty() {
                    vec!["diff", "--name-only", &range]
                } else {
                    vec!["diff", "--name-only", &range, "--", &subpath]
                };
                let files = run_git(&repo_root, &names_args, 10)
                    .await
                    .ok()
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .map(|l| l.trim().to_owned())
                            .filter(|l| !l.is_empty())
                            .take(100)
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                let diff_args: Vec<&str> = if subpath.is_empty() {
                    vec!["diff", "--no-color", &range]
                } else {
                    vec!["diff", "--no-color", &range, "--", &subpath]
                };
                let raw_diff = run_git(&repo_root, &diff_args, 10)
                    .await
                    .ok()
                    .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                    .unwrap_or_default();
                let (preview, truncated) = truncate_diff_preview(&raw_diff);
                (
                    summary,
                    files,
                    Some(preview).filter(|s| !s.is_empty()),
                    truncated,
                )
            } else {
                (None, vec![], None, false)
            };

            let status = if !local_modified.is_empty() {
                SkillStatus::LocalModified
            } else if behind > 0 {
                if skill.skipped_ref.is_some() && skill.skipped_ref == remote_sha {
                    SkillStatus::Skipped
                } else {
                    SkillStatus::UpdateAvailable
                }
            } else {
                SkillStatus::UpToDate
            };
            SkillCheckRecord {
                skill_id: skill.id,
                checked_at: now,
                status,
                remote_ref: remote_sha.clone(),
                remote_version: remote_sha.map(|s| s.chars().take(7).collect()),
                summary,
                changed_files,
                diff_preview,
                diff_truncated,
                local_modified,
                error: None,
            }
        }
        SkillSource::Lockfile {
            github_repo,
            git_ref,
            subpath,
            tracked_ref,
            ..
        }
        | SkillSource::ManualGithub {
            github_repo,
            git_ref,
            subpath,
            tracked_ref,
        } => {
            let (cur_fp, cur_files) =
                compute_fingerprint(&skill.canonical_path).unwrap_or_default();
            let local_modified = if let Some(ref base_fp) = skill.baseline_fingerprint
                && base_fp != &cur_fp
            {
                diff_baseline_files(&skill.baseline_files, &cur_files)
            } else {
                vec![]
            };
            skill.local_fingerprint = Some(cur_fp);
            store.save_skill(&skill)?;

            let api_path = if subpath.is_empty() {
                format!("repos/{github_repo}/commits/{git_ref}")
            } else {
                format!("repos/{github_repo}/commits?sha={git_ref}&path={subpath}&per_page=1")
            };
            let result: Result<Option<Value>, String> = github.get(api_path).await;
            let commit_val = match result {
                Ok(Some(v)) => {
                    if let Some(arr) = v.as_array() {
                        arr.first().cloned()
                    } else {
                        Some(v)
                    }
                }
                Ok(None) => None,
                Err(e) => {
                    return save_and_return(
                        store,
                        SkillCheckRecord {
                            skill_id: skill.id,
                            checked_at: now,
                            status: if local_modified.is_empty() {
                                SkillStatus::Error
                            } else {
                                SkillStatus::LocalModified
                            },
                            remote_ref: None,
                            remote_version: None,
                            summary: None,
                            changed_files: vec![],
                            diff_preview: None,
                            diff_truncated: false,
                            local_modified,
                            error: Some(e),
                        },
                    );
                }
            };
            let Some(commit) = commit_val else {
                return save_and_return(
                    store,
                    SkillCheckRecord {
                        skill_id: skill.id,
                        checked_at: now,
                        status: if local_modified.is_empty() {
                            SkillStatus::Error
                        } else {
                            SkillStatus::LocalModified
                        },
                        remote_ref: None,
                        remote_version: None,
                        summary: None,
                        changed_files: vec![],
                        diff_preview: None,
                        diff_truncated: false,
                        local_modified,
                        error: Some("未找到远端分支或子目录提交".into()),
                    },
                );
            };
            let remote_sha = commit
                .get("sha")
                .and_then(|s| s.as_str())
                .map(str::to_owned);
            let commit_msg = commit
                .get("commit")
                .and_then(|c| c.get("message"))
                .and_then(|m| m.as_str())
                .and_then(|m| m.lines().next())
                .map(str::to_owned);
            let has_update = match (&tracked_ref, &remote_sha) {
                (Some(local_sha), Some(rem)) => {
                    !rem.eq_ignore_ascii_case(local_sha) && !rem.starts_with(local_sha.as_str())
                }
                (None, Some(_)) => true,
                _ => false,
            };

            let mut changed_files = Vec::new();
            let mut diff_preview = None;
            let mut diff_truncated = false;
            if has_update
                && let (Some(base), Some(head)) = (&tracked_ref, &remote_sha)
                && base.len() >= 7
                && base.bytes().all(|b| b.is_ascii_hexdigit())
                && let Ok(Some(cmp)) = github
                    .get::<Value>(format!("repos/{github_repo}/compare/{base}...{head}"))
                    .await
                && let Some(files) = cmp.get("files").and_then(|f| f.as_array())
            {
                let mut raw_diff = String::new();
                for f in files {
                    let fname = f
                        .get("filename")
                        .and_then(|n| n.as_str())
                        .unwrap_or_default();
                    if !subpath.is_empty() && !fname.starts_with(&subpath) {
                        continue;
                    }
                    changed_files.push(fname.to_owned());
                    if let Some(patch) = f.get("patch").and_then(|p| p.as_str()) {
                        raw_diff.push_str(&format!("--- a/{fname}\n+++ b/{fname}\n{patch}\n"));
                    }
                }
                if !raw_diff.is_empty() {
                    let (p, t) = truncate_diff_preview(&raw_diff);
                    diff_preview = Some(p);
                    diff_truncated = t;
                }
            }

            let status = if !local_modified.is_empty() {
                SkillStatus::LocalModified
            } else if has_update {
                if skill.skipped_ref.is_some() && skill.skipped_ref == remote_sha {
                    SkillStatus::Skipped
                } else {
                    SkillStatus::UpdateAvailable
                }
            } else {
                SkillStatus::UpToDate
            };
            SkillCheckRecord {
                skill_id: skill.id,
                checked_at: now,
                status,
                remote_ref: remote_sha.clone(),
                remote_version: remote_sha.map(|s| s.chars().take(7).collect()),
                summary: commit_msg,
                changed_files,
                diff_preview,
                diff_truncated,
                local_modified,
                error: None,
            }
        }
    };
    save_and_return(store, rec)
}

fn save_and_return(store: &StateStore, rec: SkillCheckRecord) -> Result<SkillCheckRecord> {
    store.save_skill_check(&rec)?;
    Ok(rec)
}

pub async fn check_all(store: &StateStore, github: &GitHubReleaseSource) -> Result<Vec<SkillView>> {
    for skill in store.skills()? {
        if matches!(skill.source, SkillSource::Local) {
            continue;
        }
        let _ = check_skill(store, github, &skill.id).await;
    }
    list_views(store)
}

/// Safe relative path check preventing Zip-Slip and path traversal.
pub fn is_safe_relative_path(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && !path.is_absolute()
        && path.components().all(|c| matches!(c, Component::Normal(_)))
}

fn add_dir_to_zip<W: Write + io::Seek>(
    zip: &mut zip::ZipWriter<W>,
    base: &Path,
    dir: &Path,
) -> Result<()> {
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        if is_reparse_or_symlink(&path) {
            continue;
        }
        let rel = path
            .strip_prefix(base)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            zip.add_directory(format!("{rel}/"), options)?;
            add_dir_to_zip(zip, base, &path)?;
        } else if meta.is_file() {
            zip.start_file(rel, options)?;
            let mut f = File::open(&path)?;
            io::copy(&mut f, zip)?;
        }
    }
    Ok(())
}

/// Create a zip snapshot of a skill directory inside `<cache_root>/.oneup-cache/skill-rollback/<id>/`.
pub fn create_snapshot(
    paths: &AppPaths,
    store: &StateStore,
    skill: &SkillRecord,
    from_ref: Option<String>,
    to_ref: Option<String>,
) -> Result<SkillRollbackRecord> {
    let settings = store.settings()?;
    let cache_root = cache::root(paths, &settings)?;
    let dir = cache_root.join("skill-rollback").join(&skill.id);
    cache::directory(&dir, true)?;

    let generation = Uuid::new_v4().to_string();
    let zip_path = dir.join(format!("{generation}.zip"));
    let file = File::create(&zip_path)?;
    let mut writer = zip::ZipWriter::new(file);
    add_dir_to_zip(&mut writer, &skill.canonical_path, &skill.canonical_path)?;
    writer.finish()?;
    let size_bytes = fs::metadata(&zip_path)?.len();

    // Remove previous snapshot file after new one is persisted.
    let previous = store.skill_rollback(&skill.id)?;
    let rec = SkillRollbackRecord {
        skill_id: skill.id.clone(),
        created_at: updater::now(),
        generation,
        from_ref,
        to_ref,
        snapshot_path: zip_path,
        size_bytes,
    };
    store.save_skill_rollback(&rec)?;
    if let Some(old) = previous
        && old.snapshot_path != rec.snapshot_path
        && old.snapshot_path.is_file()
    {
        let _ = fs::remove_file(&old.snapshot_path);
    }
    Ok(rec)
}

fn clear_dir_except_git(dir: &Path) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name() == ".git" {
            continue;
        }
        let path = entry.path();
        if is_reparse_or_symlink(&path) {
            continue;
        }
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_dir() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// Restore a zip snapshot safely into `target_dir` (strict Zip-Slip protection).
pub fn restore_snapshot_zip(zip_path: &Path, target_dir: &Path) -> Result<()> {
    ensure!(zip_path.is_file(), "找不到回退快照文件");
    let file = File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file).context("回退快照已损坏")?;

    // Validate every entry BEFORE touching target_dir.
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let raw_name = entry.name();
        let rel = Path::new(raw_name);
        if raw_name.ends_with('/') {
            let trimmed = raw_name.trim_end_matches('/');
            if !trimmed.is_empty() {
                ensure!(
                    is_safe_relative_path(Path::new(trimmed)),
                    "快照包含不安全目录路径：{raw_name}"
                );
            }
            continue;
        }
        ensure!(
            is_safe_relative_path(rel),
            "快照包含不安全文件路径：{raw_name}"
        );
    }

    fs::create_dir_all(target_dir)?;
    clear_dir_except_git(target_dir)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let raw_name = entry.name().to_owned();
        if raw_name.ends_with('/') {
            let trimmed = raw_name.trim_end_matches('/');
            if !trimmed.is_empty() {
                fs::create_dir_all(target_dir.join(trimmed))?;
            }
            continue;
        }
        let out_path = target_dir.join(&raw_name);
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = File::create(&out_path)?;
        io::copy(&mut entry, &mut out)?;
    }
    Ok(())
}

pub fn rollback_skill(store: &StateStore, skill_id: &str, generation: &str) -> Result<SkillView> {
    let mut skill = store.skill(skill_id)?.context("找不到该技能")?;
    let rec = store
        .skill_rollback(skill_id)?
        .context("没有可用的回退快照")?;
    ensure!(
        rec.generation == generation
            && rec.created_at.saturating_add(SKILL_RETENTION) > updater::now(),
        "回退快照已过期"
    );
    restore_snapshot_zip(&rec.snapshot_path, &skill.canonical_path)?;
    let (fp, files) = compute_fingerprint(&skill.canonical_path)?;
    skill.local_fingerprint = Some(fp.clone());
    skill.baseline_fingerprint = Some(fp);
    skill.baseline_files = files;
    let (name, desc) = parse_skill_md(&skill.canonical_path);
    skill.name = name;
    skill.description = desc;
    store.save_skill(&skill)?;
    store.delete_skill_rollback(skill_id)?;
    let _ = fs::remove_file(&rec.snapshot_path);
    if let Some(parent) = rec.snapshot_path.parent() {
        let _ = fs::remove_dir(parent);
    }
    // Reset check state to clean UpToDate after rollback.
    store.save_skill_check(&SkillCheckRecord {
        skill_id: skill.id.clone(),
        checked_at: updater::now(),
        status: SkillStatus::UpToDate,
        remote_ref: rec.to_ref,
        remote_version: None,
        summary: Some("已回退到更新前版本".into()),
        changed_files: vec![],
        diff_preview: None,
        diff_truncated: false,
        local_modified: vec![],
        error: None,
    })?;
    list_views(store)?
        .into_iter()
        .find(|v| v.id == skill_id)
        .context("技能已移除")
}

pub fn expire_rollbacks(store: &StateStore, all: bool) -> Result<()> {
    let through = if all {
        i64::MAX
    } else {
        updater::now() - SKILL_RETENTION
    };
    for rec in store.all_skill_rollbacks(through)? {
        if rec.snapshot_path.is_file() {
            let _ = fs::remove_file(&rec.snapshot_path);
        }
        if let Some(parent) = rec.snapshot_path.parent() {
            let _ = fs::remove_dir(parent);
        }
        store.delete_skill_rollback(&rec.skill_id)?;
    }
    Ok(())
}

async fn download_and_extract_github_skill(
    store: &StateStore,
    github_repo: &str,
    git_ref: &str,
    subpath: &str,
    target_dir: &Path,
) -> Result<()> {
    let proxy = store.settings()?.proxy;
    let client = with_proxy(reqwest::Client::builder(), &proxy)
        .map_err(anyhow::Error::msg)?
        .user_agent(concat!("OneUp/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()?;
    let url = format!("https://codeload.github.com/{github_repo}/zip/{git_ref}");
    let resp = client
        .get(&url)
        .send()
        .await
        .context("下载 GitHub 技能包失败")?;
    ensure!(
        resp.status().is_success(),
        "下载技能包返回状态 {}",
        resp.status().as_u16()
    );
    let bytes = resp.bytes().await.context("读取技能压缩包失败")?;
    ensure!(bytes.len() <= 50 * 1024 * 1024, "技能压缩包超出 50MB 上限");

    let mut archive = zip::ZipArchive::new(io::Cursor::new(bytes))?;
    let norm_sub = subpath.trim_matches('/').replace('\\', "/");
    let mut staged = Vec::<(PathBuf, Vec<u8>)>::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let full = entry.name().replace('\\', "/");
        // Strip top-level GitHub zip root folder (`repo-sha/...`)
        let Some((_, inner)) = full.split_once('/') else {
            continue;
        };
        let rel_str = if norm_sub.is_empty() {
            inner
        } else if let Some(rest) = inner.strip_prefix(&format!("{norm_sub}/")) {
            rest
        } else {
            continue;
        };
        let rel = PathBuf::from(rel_str);
        ensure!(is_safe_relative_path(&rel), "远端压缩包包含不安全路径");
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        staged.push((rel, data));
    }
    ensure!(!staged.is_empty(), "远端对应路径下未找到任何技能文件");

    clear_dir_except_git(target_dir)?;
    for (rel, data) in staged {
        let dest = target_dir.join(&rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(dest, data)?;
    }
    Ok(())
}

/// Safely update a single skill. Refuses to overwrite local modifications unless
/// `force_with_backup == true` (in which case a full snapshot is ALWAYS created first).
pub async fn update_skill(
    paths: &AppPaths,
    store: &StateStore,
    skill_id: &str,
    force_with_backup: bool,
) -> Result<SkillUpdateResult> {
    let mut skill = store.skill(skill_id)?.context("找不到该技能")?;
    let check = store.skill_check(skill_id)?;
    let has_local_mod = check
        .as_ref()
        .is_some_and(|c| !c.local_modified.is_empty() || c.status == SkillStatus::LocalModified);
    if has_local_mod && !force_with_backup {
        bail!("检测到本地修改，已暂停自动更新。请在详情中先留备份再覆盖，或跳过此次更新。");
    }
    let from_ref = match &skill.source {
        SkillSource::Git { head_commit, .. } => head_commit.clone(),
        SkillSource::Lockfile { tracked_ref, .. }
        | SkillSource::ManualGithub { tracked_ref, .. } => tracked_ref.clone(),
        SkillSource::Local => bail!("纯本地技能无法联网更新，请先关联 GitHub 来源"),
    };
    let to_ref = check.as_ref().and_then(|c| c.remote_ref.clone());

    // Step 1: ALWAYS create snapshot BEFORE mutating any file.
    let snapshot = create_snapshot(paths, store, &skill, from_ref, to_ref.clone())?;

    let apply_res = match &skill.source {
        SkillSource::Git {
            repo_root,
            subpath,
            branch,
            ..
        } => {
            let target = format!("origin/{branch}");
            if force_with_backup {
                let args: Vec<&str> = if subpath.is_empty() {
                    vec!["checkout", &target, "--", "."]
                } else {
                    vec!["checkout", &target, "--", subpath]
                };
                let out = run_git(repo_root, &args, 30).await?;
                if !out.status.success() {
                    Err(anyhow::anyhow!(
                        "git 覆盖更新失败：{}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ))
                } else {
                    Ok(())
                }
            } else if subpath.is_empty() {
                let out = run_git(repo_root, &["merge", "--ff-only", &target], 30).await?;
                if !out.status.success() {
                    Err(anyhow::anyhow!(
                        "git 快进更新失败：{}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ))
                } else {
                    Ok(())
                }
            } else {
                let out = run_git(repo_root, &["checkout", &target, "--", subpath], 30).await?;
                if !out.status.success() {
                    Err(anyhow::anyhow!(
                        "git 更新子目录失败：{}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ))
                } else {
                    Ok(())
                }
            }
        }
        SkillSource::Lockfile {
            github_repo,
            git_ref,
            subpath,
            ..
        }
        | SkillSource::ManualGithub {
            github_repo,
            git_ref,
            subpath,
            ..
        } => {
            let ref_to_dl = to_ref.as_deref().unwrap_or(git_ref.as_str());
            download_and_extract_github_skill(
                store,
                github_repo,
                ref_to_dl,
                subpath,
                &skill.canonical_path,
            )
            .await
        }
        SkillSource::Local => unreachable!(),
    };

    if let Err(err) = apply_res {
        // Auto-restore original snapshot on ANY failure.
        let _ = restore_snapshot_zip(&snapshot.snapshot_path, &skill.canonical_path);
        return Err(err.context("更新失败，已自动恢复更新前版本"));
    }

    // Update skill metadata & baseline fingerprint.
    let (name, desc) = parse_skill_md(&skill.canonical_path);
    skill.name = name.clone();
    skill.description = desc;
    let (fp, files) = compute_fingerprint(&skill.canonical_path).unwrap_or_default();
    skill.local_fingerprint = Some(fp.clone());
    skill.baseline_fingerprint = Some(fp);
    skill.baseline_files = files;
    skill.skipped_ref = None;
    match &mut skill.source {
        SkillSource::Git {
            repo_root,
            head_commit,
            ..
        } => {
            *head_commit = run_git_sync(repo_root, &["rev-parse", "HEAD"]);
        }
        SkillSource::Lockfile { tracked_ref, .. }
        | SkillSource::ManualGithub { tracked_ref, .. } => {
            if to_ref.is_some() {
                *tracked_ref = to_ref.clone();
            }
        }
        SkillSource::Local => {}
    }
    store.save_skill(&skill)?;
    store.save_skill_check(&SkillCheckRecord {
        skill_id: skill.id.clone(),
        checked_at: updater::now(),
        status: SkillStatus::UpToDate,
        remote_ref: to_ref,
        remote_version: None,
        summary: Some("已更新到最新版本".into()),
        changed_files: vec![],
        diff_preview: None,
        diff_truncated: false,
        local_modified: vec![],
        error: None,
    })?;

    Ok(SkillUpdateResult {
        skill_id: skill.id,
        name,
        updated: true,
        message: "更新完成，已自动保留 14 天回退快照".into(),
        rollback_available: true,
    })
}

/// Update ONLY safe skills (`UpdateAvailable`, NO local modifications).
pub async fn update_all_safe(
    paths: &AppPaths,
    store: &StateStore,
) -> Result<Vec<SkillUpdateResult>> {
    let views = list_views(store)?;
    let mut results = Vec::new();
    for v in views {
        if v.status != SkillStatus::UpdateAvailable || !v.local_modified.is_empty() {
            continue;
        }
        match update_skill(paths, store, &v.id, false).await {
            Ok(r) => results.push(r),
            Err(e) => results.push(SkillUpdateResult {
                skill_id: v.id,
                name: v.name,
                updated: false,
                message: format!("{e:#}"),
                rollback_available: false,
            }),
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_skill_md_frontmatter_and_fallback() {
        let md = "---\nname: my-skill\ndescription: Helps organize notes cleanly.\n---\n# Ignored Heading\nBody text.";
        let (name, desc) = parse_skill_md_text(md, "fallback");
        assert_eq!(name, "my-skill");
        assert_eq!(desc, "Helps organize notes cleanly.");

        let md_no_fm =
            "# Awesome Tool\n\nFirst summary line.\nSecond summary line.\n\nOther paragraph.";
        let (name2, desc2) = parse_skill_md_text(md_no_fm, "fallback");
        assert_eq!(name2, "Awesome Tool");
        assert_eq!(desc2, "First summary line. Second summary line.");
    }

    #[test]
    fn parses_github_skill_urls_and_rejects_traversal() {
        assert_eq!(
            parse_github_skill_url("owner/repo").unwrap(),
            ("owner/repo".into(), "main".into(), "".into())
        );
        assert_eq!(
            parse_github_skill_url("https://github.com/owner/repo/tree/dev/skills/demo").unwrap(),
            ("owner/repo".into(), "dev".into(), "skills/demo".into())
        );
        assert!(
            parse_github_skill_url("https://github.com/owner/repo/tree/main/../secret").is_err()
        );
        assert!(parse_github_skill_url("https://evil.example/owner/repo").is_err());
    }

    #[test]
    fn parses_lockfile_tolerantly() {
        let raw = r#"{
            "version": 1,
            "skills": {
                "alpha": {
                    "source": "org/skills-repo",
                    "skillPath": "skills/alpha/SKILL.md",
                    "skillFolderHash": "abc1234567"
                }
            }
        }"#;
        let map = parse_lockfile_json(Path::new("lock.json"), raw);
        let alpha = map.get("alpha").unwrap();
        assert_eq!(alpha.github_repo, "org/skills-repo");
        assert_eq!(alpha.subpath, "skills/alpha");
        assert_eq!(alpha.tracked_ref.as_deref(), Some("abc1234567"));
    }

    #[test]
    fn truncates_diff_preview_cleanly() {
        let lines: Vec<String> = (0..300).map(|i| format!("+line {i}")).collect();
        let (preview, truncated) = truncate_diff_preview(&lines.join("\n"));
        assert!(truncated);
        assert_eq!(preview.lines().count(), MAX_DIFF_LINES);
    }

    #[test]
    fn prevents_zip_slip_and_roundtrips_snapshot_rollback() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths::new(dir.path().join("home"));
        let store = StateStore::open(&paths)?;
        let skill_dir = dir.path().join("demo-skill");
        fs::create_dir_all(&skill_dir)?;
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: Demo\ndescription: v1\n---\nlocal mod",
        )?;

        let (fp, files) = compute_fingerprint(&skill_dir)?;
        let skill = SkillRecord {
            id: "skill-demo".into(),
            name: "Demo".into(),
            description: "v1".into(),
            canonical_path: skill_dir.clone(),
            entries: vec![],
            source: SkillSource::Local,
            local_fingerprint: Some(fp.clone()),
            baseline_fingerprint: Some(fp),
            baseline_files: files,
            skipped_ref: None,
        };
        store.save_skill(&skill)?;
        let snap = create_snapshot(&paths, &store, &skill, Some("v1".into()), Some("v2".into()))?;
        assert!(snap.snapshot_path.is_file());

        // Overwrite with "v2"
        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: Demo\ndescription: v2\n---\nnew",
        )?;
        // Rollback restores local mod!
        let restored = rollback_skill(&store, "skill-demo", &snap.generation)?;
        assert_eq!(restored.description, "v1");
        assert!(fs::read_to_string(skill_dir.join("SKILL.md"))?.contains("local mod"));

        // Verify Zip-Slip archive is rejected before touching target dir.
        let evil_zip = dir.path().join("evil.zip");
        {
            let mut zw = zip::ZipWriter::new(File::create(&evil_zip)?);
            zw.start_file("../escape.txt", zip::write::SimpleFileOptions::default())?;
            zw.write_all(b"evil")?;
            zw.finish()?;
        }
        assert!(restore_snapshot_zip(&evil_zip, &skill_dir).is_err());
        assert!(!dir.path().join("escape.txt").exists());
        Ok(())
    }

    #[test]
    fn detects_local_modification_via_baseline_fingerprint() -> Result<()> {
        let dir = tempfile::tempdir()?;
        fs::write(dir.path().join("SKILL.md"), "v1 content")?;
        let (fp1, files1) = compute_fingerprint(dir.path())?;
        fs::write(dir.path().join("SKILL.md"), "v1 modified by user")?;
        let (fp2, files2) = compute_fingerprint(dir.path())?;
        assert_ne!(fp1, fp2);
        assert_eq!(diff_baseline_files(&files1, &files2), vec!["SKILL.md"]);
        Ok(())
    }

    #[test]
    fn deduplicates_symlink_entries_by_canonical_path() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let real_root = dir.path().join("agents-skills");
        let real_skill = real_root.join("my-skill");
        fs::create_dir_all(&real_skill)?;
        fs::write(
            real_skill.join("SKILL.md"),
            "---\nname: SharedSkill\ndescription: ok\n---\n",
        )?;

        let second_root = dir.path().join("claude-skills");
        fs::create_dir_all(&second_root)?;
        let link_path = second_root.join("my-skill");
        #[cfg(windows)]
        let linked = {
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link_path)
                .arg(&real_skill)
                .output()
                .is_ok_and(|o| o.status.success())
        };
        #[cfg(not(windows))]
        let linked = std::os::unix::fs::symlink(&real_skill, &link_path).is_ok();

        if linked {
            let roots = vec![
                ("通用 (.agents)".into(), Some("agents".into()), real_root),
                ("Claude".into(), Some("claude".into()), second_root),
            ];
            let scanned = scan_roots(&roots, &[], &HashMap::new());
            assert_eq!(scanned.len(), 1);
            assert_eq!(scanned[0].entries.len(), 2);
            assert!(scanned[0].entries.iter().any(|e| e.is_symlink));
        }
        Ok(())
    }

    #[test]
    fn normalizes_windows_path_separators_and_strips_verbatim_prefix() {
        #[cfg(windows)]
        {
            assert_eq!(
                strip_verbatim_prefix(Path::new(r"\\?\C:\Users\demo\.codex/skills\codex-ppt")),
                PathBuf::from(r"C:\Users\demo\.codex\skills\codex-ppt")
            );
            assert_eq!(
                strip_verbatim_prefix(Path::new(r"\\?\UNC\server\share/skills\demo")),
                PathBuf::from(r"\\server\share\skills\demo")
            );
        }
        #[cfg(not(windows))]
        {
            assert_eq!(
                strip_verbatim_prefix(Path::new("/home/demo/.codex/skills/codex-ppt")),
                PathBuf::from("/home/demo/.codex/skills/codex-ppt")
            );
        }
    }

    #[tokio::test]
    async fn list_views_normalizes_persisted_paths_and_runs_in_spawn_blocking() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths::new(dir.path().join("home"));
        let store = StateStore::open(&paths)?;
        let skill = SkillRecord {
            id: "skill-norm".into(),
            name: "codex-ppt".into(),
            description: "desc".into(),
            canonical_path: PathBuf::from(r"\\?\C:\Users\demo\.codex/skills\codex-ppt"),
            entries: vec![SkillEntry {
                tool_label: "Codex".into(),
                preset_id: Some("codex".into()),
                link_path: PathBuf::from(r"C:\Users\demo\.codex/skills\codex-ppt"),
                is_symlink: false,
            }],
            source: SkillSource::Local,
            local_fingerprint: None,
            baseline_fingerprint: None,
            baseline_files: BTreeMap::new(),
            skipped_ref: None,
        };
        store.save_skill(&skill)?;
        let store_clone = store.clone();
        let views = tokio::task::spawn_blocking(move || list_views(&store_clone)).await??;
        assert_eq!(views.len(), 1);
        #[cfg(windows)]
        {
            assert_eq!(
                views[0].canonical_path,
                PathBuf::from(r"C:\Users\demo\.codex\skills\codex-ppt")
            );
            assert_eq!(
                views[0].entries[0].link_path,
                PathBuf::from(r"C:\Users\demo\.codex\skills\codex-ppt")
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn blocks_auto_update_when_local_modified() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths::new(dir.path().join("home"));
        let store = StateStore::open(&paths)?;
        let skill_dir = dir.path().join("mod-skill");
        fs::create_dir_all(&skill_dir)?;
        fs::write(skill_dir.join("SKILL.md"), "local")?;
        let skill = SkillRecord {
            id: "skill-mod".into(),
            name: "ModSkill".into(),
            description: "desc".into(),
            canonical_path: skill_dir,
            entries: vec![],
            source: SkillSource::ManualGithub {
                github_repo: "owner/repo".into(),
                git_ref: "main".into(),
                subpath: "".into(),
                tracked_ref: Some("1111111".into()),
            },
            local_fingerprint: None,
            baseline_fingerprint: None,
            baseline_files: BTreeMap::new(),
            skipped_ref: None,
        };
        store.save_skill(&skill)?;
        store.save_skill_check(&SkillCheckRecord {
            skill_id: skill.id.clone(),
            checked_at: updater::now(),
            status: SkillStatus::LocalModified,
            remote_ref: Some("2222222".into()),
            remote_version: Some("2222222".into()),
            summary: Some("new commit".into()),
            changed_files: vec!["SKILL.md".into()],
            diff_preview: None,
            diff_truncated: false,
            local_modified: vec!["SKILL.md".into()],
            error: None,
        })?;
        // Safe batch update MUST skip locally modified skill.
        let safe_results = update_all_safe(&paths, &store).await?;
        assert!(safe_results.is_empty());
        // Direct update without force_with_backup MUST fail!
        assert!(
            update_skill(&paths, &store, "skill-mod", false)
                .await
                .is_err()
        );
        Ok(())
    }
}
