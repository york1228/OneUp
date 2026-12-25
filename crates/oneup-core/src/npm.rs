//! Agent CLI discovery, npm Registry update checks (zero GitHub API quota),
//! safe exact-version upgrades, live logs, one-click rollback, and CLI env checks.
use crate::{
    source::{valid_repo, with_proxy},
    storage::{History, ManagedApp, NpmCacheEntry, NpmRollbackRecord, Outcome, StateStore},
    updater, version,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, BufReader};
use uuid::Uuid;

const NPM_TTL: i64 = 300;
const NPM_RETENTION: i64 = 14 * 24 * 60 * 60;
const MAX_LOG_LINES: usize = 200;
const MAX_LOG_LINE_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageManager {
    Npm,
    Pnpm,
    Bun,
}

impl PackageManager {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Bun => "bun",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Npm => "npm 全局",
            Self::Pnpm => "pnpm 全局",
            Self::Bun => "bun 全局",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "npm" => Ok(Self::Npm),
            "pnpm" => Ok(Self::Pnpm),
            "bun" => Ok(Self::Bun),
            other => bail!("不支持的包管理器：{other}"),
        }
    }

    pub fn executable(self) -> &'static str {
        #[cfg(windows)]
        {
            match self {
                Self::Npm => "npm.cmd",
                Self::Pnpm => "pnpm.cmd",
                Self::Bun => "bun.exe",
            }
        }
        #[cfg(not(windows))]
        {
            self.as_str()
        }
    }
}

#[derive(Debug, Clone)]
pub struct KnownAgentCli {
    pub display_name: &'static str,
    pub package: &'static str,
    pub command: &'static str,
    pub github_repo: Option<&'static str>,
}

pub const KNOWN_AGENT_CLIS: &[KnownAgentCli] = &[
    KnownAgentCli {
        display_name: "Claude Code",
        package: "@anthropic-ai/claude-code",
        command: "claude",
        github_repo: Some("anthropics/claude-code"),
    },
    KnownAgentCli {
        display_name: "Codex CLI",
        package: "@openai/codex",
        command: "codex",
        github_repo: Some("openai/codex"),
    },
    KnownAgentCli {
        display_name: "Gemini CLI",
        package: "@google/gemini-cli",
        command: "gemini",
        github_repo: Some("google-gemini/gemini-cli"),
    },
    KnownAgentCli {
        display_name: "OpenCode",
        package: "opencode-ai",
        command: "opencode",
        github_repo: Some("sst/opencode"),
    },
];

pub fn known_cli_by_package(pkg: &str) -> Option<&'static KnownAgentCli> {
    KNOWN_AGENT_CLIS
        .iter()
        .find(|k| k.package.eq_ignore_ascii_case(pkg.trim()))
}

/// Strictly validate an npm package name (scoped or unscoped).
/// Rejects shell metacharacters, traversal segments, leading dashes, and whitespace.
pub fn validate_package_name(pkg: &str) -> Result<()> {
    let s = pkg.trim();
    ensure!(!s.is_empty() && s.len() <= 214, "请输入有效的 npm 包名");
    ensure!(
        !s.starts_with('-') && !s.starts_with('.') && !s.starts_with('_'),
        "npm 包名格式无效"
    );
    ensure!(
        !s.contains("..") && !s.contains('\\') && !s.contains(' '),
        "npm 包名包含非法字符"
    );
    let check_part = |part: &str| {
        !part.is_empty()
            && !part.starts_with('.')
            && !part.starts_with('_')
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-._".contains(&b))
    };
    if let Some(rest) = s.strip_prefix('@') {
        let (scope, name) = rest
            .split_once('/')
            .context("作用域包名格式应为 @scope/name")?;
        ensure!(
            !name.contains('/') && check_part(scope) && check_part(name),
            "npm 包名格式无效"
        );
    } else {
        ensure!(!s.contains('/') && check_part(s), "npm 包名格式无效");
    }
    Ok(())
}

pub fn validate_version_spec(ver: &str) -> Result<String> {
    let cleaned = ver.trim().trim_start_matches(['v', 'V']);
    ensure!(!cleaned.is_empty() && cleaned.len() <= 64, "版本号格式无效");
    ensure!(
        version::normalize(cleaned).is_some()
            && cleaned
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b)),
        "版本号包含非法字符"
    );
    Ok(cleaned.to_owned())
}

/// Accept bare npm package names or `https://www.npmjs.com/package/<pkg>` links.
pub fn parse_npm_input(input: &str) -> Result<String> {
    let raw = input.trim();
    ensure!(!raw.is_empty(), "请输入 npm 包名或 npmjs.com 链接");
    let pkg = if raw.starts_with("http://") || raw.starts_with("https://") {
        let url = reqwest::Url::parse(raw).context("npm 链接格式无效")?;
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        ensure!(
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && matches!(host.as_str(), "www.npmjs.com" | "npmjs.com"),
            "仅支持 npmjs.com 的包链接"
        );
        let path = url.path().trim_matches('/');
        let rest = path
            .strip_prefix("package/")
            .context("链接缺少 /package/ 路径")?;
        // Strip optional trailing /v/1.2.3
        let pkg_part = match rest.split_once("/v/") {
            Some((head, _)) => head,
            None => rest,
        };
        let decoded = pkg_part
            .replace("%40", "@")
            .replace("%2F", "/")
            .replace("%2f", "/");
        decoded.trim_matches('/').to_owned()
    } else {
        raw.to_owned()
    };
    let pkg = pkg.to_ascii_lowercase();
    validate_package_name(&pkg)?;
    Ok(pkg)
}

pub fn encode_package_name(pkg: &str) -> String {
    pkg.replace('/', "%2F")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NpmPackageInfo {
    pub name: String,
    pub version: String,
    pub integrity: Option<String>,
    pub description: Option<String>,
    pub homepage: Option<String>,
    pub repository_github: Option<String>,
}

fn extract_github_repo(val: &Value) -> Option<String> {
    let raw = val
        .get("repository")
        .and_then(|r| r.as_str().or_else(|| r.get("url").and_then(|u| u.as_str())))
        .or_else(|| val.get("homepage").and_then(|h| h.as_str()))?;
    let trimmed = raw
        .trim()
        .trim_start_matches("git+")
        .trim_start_matches("ssh://git@")
        .trim_start_matches("git://")
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    let after_host = trimmed
        .strip_prefix("github.com/")
        .or_else(|| trimmed.strip_prefix("github.com:"))?;
    let clean = after_host
        .split(['#', '?'])
        .next()?
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let mut parts = clean.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let candidate = format!("{owner}/{repo}");
    valid_repo(&candidate).then_some(candidate)
}

pub fn parse_registry_response(pkg: &str, json: &Value) -> Result<NpmPackageInfo> {
    let raw_version = json
        .get("version")
        .and_then(|v| v.as_str())
        .context("npm 返回缺少版本号")?;
    let ver = validate_version_spec(raw_version)?;
    let integrity = json
        .get("dist")
        .and_then(|d| d.get("integrity"))
        .and_then(|i| i.as_str())
        .map(str::to_owned);
    let description = json
        .get("description")
        .and_then(|d| d.as_str())
        .map(|s| s.trim().chars().take(400).collect::<String>())
        .filter(|s| !s.is_empty());
    let homepage = json
        .get("homepage")
        .and_then(|h| h.as_str())
        .filter(|u| u.starts_with("https://"))
        .map(str::to_owned);
    let repository_github = extract_github_repo(json);
    let name = json
        .get("name")
        .and_then(|n| n.as_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| pkg.to_ascii_lowercase());
    Ok(NpmPackageInfo {
        name,
        version: ver,
        integrity,
        description,
        homepage,
        repository_github,
    })
}

pub struct NpmClient {
    client: reqwest::Client,
    store: StateStore,
    base_url: String,
}

impl NpmClient {
    pub fn configured(store: StateStore) -> Result<Self> {
        let proxy = store.settings()?.proxy;
        let client = with_proxy(reqwest::Client::builder(), &proxy)
            .map_err(anyhow::Error::msg)?
            .user_agent(concat!("OneUp/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(12))
            .build()?;
        Ok(Self {
            client,
            store,
            base_url: "https://registry.npmjs.org".into(),
        })
    }

    #[cfg(test)]
    pub(crate) fn with_base_url(store: StateStore, base_url: String) -> Result<Self> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()?;
        Ok(Self {
            client,
            store,
            base_url,
        })
    }

    pub fn cached(&self, pkg: &str) -> Result<Option<(NpmPackageInfo, i64, bool)>> {
        let key = pkg.to_ascii_lowercase();
        let Some(entry) = self.store.npm_cache(&key)? else {
            return Ok(None);
        };
        let info: NpmPackageInfo = serde_json::from_str(&entry.payload_json)?;
        let fresh =
            updater::now().saturating_sub(entry.checked_at) < NPM_TTL && entry.problem.is_none();
        Ok(Some((info, entry.checked_at, fresh)))
    }

    pub async fn fetch_latest(&self, pkg: &str, force: bool) -> Result<(NpmPackageInfo, bool)> {
        let normalized = pkg.trim().to_ascii_lowercase();
        validate_package_name(&normalized)?;
        if !force
            && let Some((info, _checked_at, fresh)) = self.cached(&normalized)?
            && fresh
        {
            return Ok((info, true));
        }
        let encoded = encode_package_name(&normalized);
        let url = format!("{}/{encoded}/latest", self.base_url.trim_end_matches('/'));
        let resp = self
            .client
            .get(&url)
            .send()
            .await
            .context("无法连接 npm 源，请检查网络或代理设置")?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            bail!("在 npm 源上找不到包 {normalized}");
        }
        ensure!(
            resp.status().is_success(),
            "npm 源返回状态 {}",
            resp.status().as_u16()
        );
        let json: Value = resp.json().await.context("无法解析 npm 返回数据")?;
        let info = parse_registry_response(&normalized, &json)?;
        let payload_json = serde_json::to_string(&info)?;
        self.store.save_npm_cache(&NpmCacheEntry {
            pkg_key: normalized,
            version: info.version.clone(),
            payload_json,
            checked_at: updater::now(),
            problem: None,
        })?;
        Ok((info, false))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredNpmCli {
    pub display_name: String,
    pub package: String,
    pub manager: PackageManager,
    pub version: String,
    pub package_dir: PathBuf,
    pub executable: PathBuf,
    pub command: String,
    pub github_repo: Option<String>,
}

/// Read version directly from `<pkg_dir>/package.json` (fast, zero subprocess overhead).
pub fn read_package_json_version(pkg_dir: &Path) -> Option<String> {
    let text = crate::read_small(&pkg_dir.join("package.json"))?;
    let val: Value = serde_json::from_str(&text).ok()?;
    let raw = val.get("version")?.as_str()?;
    Some(version::normalize(raw)?.to_string())
}

fn find_shim_on_dirs(dirs: &[PathBuf], command: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) {
        &[".cmd", ".exe", ".ps1", ""]
    } else {
        &[""]
    };
    for dir in dirs {
        for ext in exts {
            let candidate = dir.join(format!("{command}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn global_roots() -> Vec<(PackageManager, PathBuf, Vec<PathBuf>)> {
    let mut roots = Vec::new();
    let path_dirs: Vec<PathBuf> = env::var_os("PATH")
        .map(|p| env::split_paths(&p).collect())
        .unwrap_or_default();

    // npm global roots
    if let Some(prefix) = env::var_os("NPM_CONFIG_PREFIX") {
        let p = PathBuf::from(prefix);
        roots.push((PackageManager::Npm, p.join("node_modules"), vec![p]));
    }
    if let Some(appdata) = env::var_os("APPDATA") {
        let npm_dir = PathBuf::from(appdata).join("npm");
        roots.push((
            PackageManager::Npm,
            npm_dir.join("node_modules"),
            vec![npm_dir],
        ));
    }
    if let Some(pf) = env::var_os("ProgramFiles") {
        let node_dir = PathBuf::from(pf).join("nodejs");
        roots.push((
            PackageManager::Npm,
            node_dir.join("node_modules"),
            vec![node_dir],
        ));
    }
    if let Some(home) = env::var_os("HOME") {
        let home = PathBuf::from(home);
        roots.push((
            PackageManager::Npm,
            home.join(".npm-global/lib/node_modules"),
            vec![home.join(".npm-global/bin")],
        ));
    }

    // pnpm global roots
    let mut pnpm_bases = Vec::new();
    if let Some(p) = env::var_os("PNPM_HOME") {
        pnpm_bases.push(PathBuf::from(p));
    }
    if let Some(local) = env::var_os("LOCALAPPDATA") {
        pnpm_bases.push(PathBuf::from(local).join("pnpm"));
    }
    for base in pnpm_bases {
        let global_dir = base.join("global");
        if let Ok(entries) = fs::read_dir(&global_dir) {
            for entry in entries.flatten() {
                let nm = entry.path().join("node_modules");
                if nm.is_dir() {
                    roots.push((PackageManager::Pnpm, nm, vec![base.clone()]));
                }
            }
        }
    }

    // bun global roots
    if let Some(home) = env::var_os("USERPROFILE").or_else(|| env::var_os("HOME")) {
        let bun_base = PathBuf::from(home).join(".bun");
        let nm = bun_base.join("install/global/node_modules");
        if nm.is_dir() {
            roots.push((PackageManager::Bun, nm, vec![bun_base.join("bin")]));
        }
    }

    // Include PATH dirs as fallback shim lookup
    let mut dedup = Vec::new();
    for (pm, nm, mut bins) in roots {
        if !nm.is_dir() {
            continue;
        }
        let key = (pm, nm.to_string_lossy().to_ascii_lowercase());
        if dedup
            .iter()
            .any(|(epm, enm, _): &(PackageManager, PathBuf, Vec<PathBuf>)| {
                (*epm, enm.to_string_lossy().to_ascii_lowercase()) == key
            })
        {
            continue;
        }
        bins.extend(path_dirs.iter().take(64).cloned());
        dedup.push((pm, nm, bins));
    }
    dedup
}

pub fn discover_in_roots(
    roots: &[(PackageManager, PathBuf, Vec<PathBuf>)],
    extra_packages: &[String],
) -> Vec<DiscoveredNpmCli> {
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut targets: Vec<(String, String, String, Option<String>)> = KNOWN_AGENT_CLIS
        .iter()
        .map(|k| {
            (
                k.package.to_owned(),
                k.display_name.to_owned(),
                k.command.to_owned(),
                k.github_repo.map(str::to_owned),
            )
        })
        .collect();

    for pkg in extra_packages {
        let lower = pkg.trim().to_ascii_lowercase();
        if validate_package_name(&lower).is_ok()
            && !targets
                .iter()
                .any(|(p, _, _, _)| p.eq_ignore_ascii_case(&lower))
        {
            let short = lower.rsplit('/').next().unwrap_or(&lower).to_owned();
            targets.push((lower, short.clone(), short, None));
        }
    }

    for (pm, nm, bin_dirs) in roots {
        for (pkg, display_name, cmd, github_repo) in &targets {
            let pkg_dir = pkg.split('/').fold(nm.clone(), |acc, seg| acc.join(seg));
            if !pkg_dir.is_dir() {
                continue;
            }
            let Some(ver) = read_package_json_version(&pkg_dir) else {
                continue;
            };
            let dedup_key = format!("{}:{}", pm.as_str(), pkg.to_ascii_lowercase());
            if !seen.insert(dedup_key) {
                continue;
            }
            let executable =
                find_shim_on_dirs(bin_dirs, cmd).unwrap_or_else(|| pkg_dir.join("package.json"));
            found.push(DiscoveredNpmCli {
                display_name: display_name.clone(),
                package: pkg.clone(),
                manager: *pm,
                version: ver,
                package_dir: pkg_dir,
                executable,
                command: cmd.clone(),
                github_repo: github_repo.clone(),
            });
        }
    }
    found
}

pub fn discover_global_clis(extra_packages: &[String]) -> Vec<DiscoveredNpmCli> {
    discover_in_roots(&global_roots(), extra_packages)
}

/// Find the installed package directory for a tracked npm app (or locate it in global roots).
pub fn resolve_installed_dir(app: &ManagedApp) -> Option<PathBuf> {
    if app.install_path.join("package.json").is_file() {
        return Some(app.install_path.clone());
    }
    let pkg = app.npm_package.as_deref()?;
    let pm = app
        .package_manager
        .as_deref()
        .and_then(|s| PackageManager::parse(s).ok());
    let roots = global_roots();
    for (rpm, nm, _) in &roots {
        if pm.is_some() && pm != Some(*rpm) {
            continue;
        }
        let dir = pkg.split('/').fold(nm.clone(), |acc, seg| acc.join(seg));
        if dir.join("package.json").is_file() {
            return Some(dir);
        }
    }
    None
}

/// Pure helper constructing exact-version global install command and arguments.
pub fn build_install_command(
    manager: PackageManager,
    pkg: &str,
    target_version: &str,
) -> Result<(String, Vec<String>)> {
    let clean_pkg = pkg.trim().to_ascii_lowercase();
    validate_package_name(&clean_pkg)?;
    let clean_ver = validate_version_spec(target_version)?;
    let spec = format!("{clean_pkg}@{clean_ver}");
    let args = match manager {
        PackageManager::Npm => vec!["install".into(), "-g".into(), spec],
        PackageManager::Pnpm => vec!["add".into(), "-g".into(), spec],
        PackageManager::Bun => vec!["add".into(), "-g".into(), spec],
    };
    Ok((manager.executable().into(), args))
}

#[derive(Debug, Clone, Serialize)]
pub struct NpmUpgradeResult {
    pub app_id: String,
    pub from_version: Option<String>,
    pub to_version: String,
    pub logs: Vec<String>,
    pub rollback_available: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct NpmLogEvent {
    pub id: String,
    pub line: String,
}

fn sanitize_log_line(raw: &str) -> String {
    let trimmed = raw.trim_end();
    if trimmed.len() <= MAX_LOG_LINE_BYTES {
        trimmed.to_owned()
    } else {
        let mut s: String = trimmed.chars().take(MAX_LOG_LINE_BYTES).collect();
        s.push('…');
        s
    }
}

pub async fn run_manager_command(
    manager: PackageManager,
    pkg: &str,
    target_version: &str,
    emit: &(dyn Fn(String) + Send + Sync),
) -> Result<Vec<String>> {
    let (program, args) = build_install_command(manager, pkg, target_version)?;
    let display_cmd = format!("> {} {}", manager.as_str(), args.join(" "));
    emit(display_cmd.clone());
    let mut logs = vec![display_cmd];

    let mut cmd = tokio::process::Command::new(&program);
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW

    let mut child = cmd
        .spawn()
        .with_context(|| format!("无法启动 {}，请确认已安装并加入 PATH", manager.as_str()))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();

    let t1 = stdout.map(|out| {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(line);
            }
        })
    });
    let t2 = stderr.map(|err| {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(line);
            }
        })
    });
    drop(tx);

    let result = tokio::time::timeout(Duration::from_secs(300), async {
        while let Some(line) = rx.recv().await {
            let clean = sanitize_log_line(&line);
            if !clean.is_empty() {
                emit(clean.clone());
                if logs.len() < MAX_LOG_LINES {
                    logs.push(clean);
                }
            }
        }
        child.wait().await
    })
    .await;

    if let Some(h) = t1 {
        let _ = h.await;
    }
    if let Some(h) = t2 {
        let _ = h.await;
    }

    let status = result
        .context("安装超时（超过 5 分钟），请检查网络后重试")?
        .context("等待包管理器退出失败")?;
    ensure!(
        status.success(),
        "{} 执行失败（退出码 {}）",
        manager.as_str(),
        status.code().unwrap_or(-1)
    );
    Ok(logs)
}

pub async fn upgrade_npm_app(
    store: &StateStore,
    app: &ManagedApp,
    target_version: &str,
    emit: &(dyn Fn(String) + Send + Sync),
) -> Result<NpmUpgradeResult> {
    ensure!(app.watch.is_none(), "仅关注项目不能执行更新");
    let pkg = app.npm_package.as_deref().context("缺少 npm 包名信息")?;
    let pm = PackageManager::parse(app.package_manager.as_deref().unwrap_or("npm"))?;
    let clean_target = validate_version_spec(target_version)?;
    let started_at = updater::now();
    let previous = resolve_installed_dir(app)
        .and_then(|dir| read_package_json_version(&dir))
        .or_else(|| app.last_known_version.clone());

    let res = run_manager_command(pm, pkg, &clean_target, emit).await;
    let logs = match res {
        Ok(l) => l,
        Err(e) => {
            store.record(&History {
                app_id: app.id.clone(),
                from_version: previous.clone(),
                to_version: clean_target.clone(),
                asset_name: format!("{pkg}@{clean_target}"),
                checksum_status: "NpmRegistry".into(),
                outcome: Outcome::Failed,
                message: format!("{e:#}"),
                started_at,
                finished_at: updater::now(),
            })?;
            return Err(e);
        }
    };

    let installed_dir = resolve_installed_dir(app);
    let actual = installed_dir.as_deref().and_then(read_package_json_version);
    if let Some(ref found) = actual
        && version::normalize(found) != version::normalize(&clean_target)
    {
        let msg = format!("安装后版本不符：预期 {clean_target}，实际 {found}");
        store.record(&History {
            app_id: app.id.clone(),
            from_version: previous,
            to_version: clean_target,
            asset_name: format!("{pkg} ({})", pm.as_str()),
            checksum_status: "NpmRegistry".into(),
            outcome: Outcome::Failed,
            message: msg.clone(),
            started_at,
            finished_at: updater::now(),
        })?;
        bail!("{msg}");
    }

    let final_version = actual.unwrap_or_else(|| clean_target.clone());
    let summary_msg = format!("已通过 {} 升级至 v{final_version}", pm.as_str());
    emit(format!("✓ {summary_msg}"));
    store.record(&History {
        app_id: app.id.clone(),
        from_version: previous.clone(),
        to_version: final_version.clone(),
        asset_name: format!("{pkg} ({})", pm.as_str()),
        checksum_status: "Verified(NpmRegistry)".into(),
        outcome: Outcome::Succeeded,
        message: summary_msg,
        started_at,
        finished_at: updater::now(),
    })?;

    let mut rollback_available = false;
    if let Some(prev) = previous.as_deref()
        && version::normalize(prev) != version::normalize(&final_version)
    {
        store.save_npm_rollback(&NpmRollbackRecord {
            app_id: app.id.clone(),
            created_at: updater::now(),
            generation: Uuid::new_v4().to_string(),
            npm_package: pkg.to_owned(),
            package_manager: pm.as_str().to_owned(),
            from_version: prev.to_owned(),
            to_version: final_version.clone(),
        })?;
        rollback_available = true;
    }

    Ok(NpmUpgradeResult {
        app_id: app.id.clone(),
        from_version: previous,
        to_version: final_version,
        logs,
        rollback_available,
    })
}

pub fn available_rollback(
    store: &StateStore,
    app: &ManagedApp,
) -> Result<Option<updater::rollback::Info>> {
    let Some(rec) = store.npm_rollback(&app.id)? else {
        return Ok(None);
    };
    if rec.created_at.saturating_add(NPM_RETENTION) <= updater::now() {
        return Ok(None);
    }
    Ok(Some(updater::rollback::Info {
        from_version: rec.from_version,
        expires_at: rec.created_at + NPM_RETENTION,
        generation: rec.generation,
    }))
}

pub async fn rollback_npm_app(
    store: &StateStore,
    app: &ManagedApp,
    generation: &str,
    emit: &(dyn Fn(String) + Send + Sync),
) -> Result<String> {
    let rec = store.npm_rollback(&app.id)?.context("没有可用的回退记录")?;
    ensure!(
        rec.generation == generation
            && rec.created_at.saturating_add(NPM_RETENTION) > updater::now(),
        "回退记录已失效或已过期"
    );
    let pm = PackageManager::parse(&rec.package_manager)?;
    let started_at = updater::now();
    let _logs = run_manager_command(pm, &rec.npm_package, &rec.from_version, emit).await?;

    let actual = resolve_installed_dir(app)
        .and_then(|d| read_package_json_version(&d))
        .unwrap_or_else(|| rec.from_version.clone());
    ensure!(
        version::normalize(&actual) == version::normalize(&rec.from_version),
        "回退后版本不符：预期 {}，实际 {actual}",
        rec.from_version
    );

    let activity = History {
        app_id: app.id.clone(),
        from_version: Some(rec.to_version.clone()),
        to_version: actual.clone(),
        asset_name: format!("{} ({})", rec.npm_package, pm.as_str()),
        checksum_status: "Verified(NpmRegistry)".into(),
        outcome: Outcome::ManualRollback,
        message: format!("已通过 {} 回退到旧版本", pm.as_str()),
        started_at,
        finished_at: updater::now(),
    };
    store.consume_npm_rollback(&app.id, Some(&activity))?;
    emit(format!("✓ 已回退至 v{actual}"));
    Ok(actual)
}

#[derive(Debug, Clone, Serialize)]
pub struct CliEnvItem {
    pub name: String,
    pub available: bool,
    pub version: Option<String>,
    pub path: Option<String>,
}

async fn probe_tool(name: &str) -> CliEnvItem {
    let bin = if cfg!(windows) {
        match name {
            "npm" => "npm.cmd",
            "pnpm" => "pnpm.cmd",
            "bun" => "bun.exe",
            "git" => "git.exe",
            other => other,
        }
    } else {
        name
    };
    let mut cmd = tokio::process::Command::new(bin);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let output = tokio::time::timeout(Duration::from_secs(2), cmd.output()).await;
    let ver = match output {
        Ok(Ok(out)) if out.status.success() => {
            let text = String::from_utf8_lossy(&out.stdout);
            text.lines()
                .next()
                .map(|l| l.trim().chars().take(64).collect::<String>())
                .filter(|s| !s.is_empty())
        }
        _ => None,
    };
    CliEnvItem {
        name: name.to_owned(),
        available: ver.is_some(),
        version: ver,
        path: None,
    }
}

pub async fn env_status() -> Vec<CliEnvItem> {
    let (npm, pnpm, bun, git) = tokio::join!(
        probe_tool("npm"),
        probe_tool("pnpm"),
        probe_tool("bun"),
        probe_tool("git"),
    );
    vec![npm, pnpm, bun, git]
}

#[derive(Debug, Clone, Serialize)]
pub struct NpmInspectPreview {
    pub package: String,
    pub display_name: String,
    pub version: String,
    pub integrity: Option<String>,
    pub description: Option<String>,
    pub homepage: Option<String>,
    pub repository_github: Option<String>,
    pub available_managers: Vec<String>,
    pub already_tracked_id: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::AppPaths;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn validates_and_parses_npm_inputs() {
        assert_eq!(
            parse_npm_input("@anthropic-ai/claude-code").unwrap(),
            "@anthropic-ai/claude-code"
        );
        assert_eq!(
            parse_npm_input("https://www.npmjs.com/package/@openai/codex").unwrap(),
            "@openai/codex"
        );
        assert_eq!(
            parse_npm_input("https://npmjs.com/package/opencode-ai/v/0.1.0").unwrap(),
            "opencode-ai"
        );
        assert_eq!(
            encode_package_name("@anthropic-ai/claude-code"),
            "@anthropic-ai%2Fclaude-code"
        );
        for bad in [
            "",
            "-g",
            "../evil",
            "pkg;rm -rf /",
            "@scope/a/b",
            "https://evil.example/package/foo",
            "https://user@www.npmjs.com/package/foo",
            "pkg name",
        ] {
            assert!(parse_npm_input(bad).is_err(), "expected error for {bad}");
        }
    }

    #[test]
    fn constructs_exact_manager_commands_without_shell_injection() {
        let (p1, a1) =
            build_install_command(PackageManager::Npm, "@openai/codex", "v0.39.0").unwrap();
        assert!(p1.starts_with("npm"));
        assert_eq!(a1, vec!["install", "-g", "@openai/codex@0.39.0"]);

        let (p2, a2) = build_install_command(PackageManager::Pnpm, "opencode-ai", "1.2.3").unwrap();
        assert!(p2.starts_with("pnpm"));
        assert_eq!(a2, vec!["add", "-g", "opencode-ai@1.2.3"]);

        let (p3, a3) =
            build_install_command(PackageManager::Bun, "@google/gemini-cli", "0.5.0-beta.1")
                .unwrap();
        assert!(p3.starts_with("bun"));
        assert_eq!(a3, vec!["add", "-g", "@google/gemini-cli@0.5.0-beta.1"]);

        assert!(build_install_command(PackageManager::Npm, "foo", "1.0.0 && whoami").is_err());
    }

    #[test]
    fn parses_registry_json_and_extracts_github_repo() {
        let raw = serde_json::json!({
            "name": "@openai/codex",
            "version": "0.40.0",
            "description": "Codex CLI agent",
            "homepage": "https://github.com/openai/codex#readme",
            "repository": { "type": "git", "url": "git+https://github.com/openai/codex.git" },
            "dist": { "integrity": "sha512-abc123" }
        });
        let info = parse_registry_response("@openai/codex", &raw).unwrap();
        assert_eq!(info.name, "@openai/codex");
        assert_eq!(info.version, "0.40.0");
        assert_eq!(info.integrity.as_deref(), Some("sha512-abc123"));
        assert_eq!(info.repository_github.as_deref(), Some("openai/codex"));
    }

    #[test]
    fn discovers_agent_clis_from_package_json_roots() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let nm = dir.path().join("node_modules");
        let bin = dir.path().join("bin");
        fs::create_dir_all(&bin)?;
        let claude_dir = nm.join("@anthropic-ai").join("claude-code");
        fs::create_dir_all(&claude_dir)?;
        fs::write(
            claude_dir.join("package.json"),
            r#"{"name":"@anthropic-ai/claude-code","version":"1.0.50"}"#,
        )?;
        fs::write(bin.join("claude.cmd"), b"@echo off")?;
        let found = discover_in_roots(&[(PackageManager::Npm, nm, vec![bin])], &[]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].display_name, "Claude Code");
        assert_eq!(found[0].version, "1.0.50");
        assert_eq!(found[0].manager, PackageManager::Npm);
        Ok(())
    }

    #[tokio::test]
    async fn npm_client_fetches_and_reuses_ttl_cache() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = StateStore::open(&AppPaths::new(dir.path()))?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let handle = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /@openai%2Fcodex/latest "));
            let body =
                r#"{"name":"@openai/codex","version":"0.41.0","dist":{"integrity":"sha512-xyz"}}"#;
            write!(
                sock,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        });
        let client = NpmClient::with_base_url(store, format!("http://{addr}"))?;
        let (info1, cached1) = client.fetch_latest("@openai/codex", false).await?;
        assert!(!cached1);
        assert_eq!(info1.version, "0.41.0");
        let (info2, cached2) = client.fetch_latest("@openai/codex", false).await?;
        assert!(cached2);
        assert_eq!(info2.version, "0.41.0");
        handle.join().unwrap();
        Ok(())
    }

    #[tokio::test]
    async fn npm_rollback_records_manual_rollback_history() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = StateStore::open(&AppPaths::new(dir.path()))?;
        let app = ManagedApp::npm(
            "Codex CLI".into(),
            "@openai/codex".into(),
            "npm".into(),
            PathBuf::new(),
            dir.path().to_path_buf(),
            Some("codex".into()),
            Some("openai/codex".into()),
            None,
        )?;
        store.save(&app)?;
        let rec = NpmRollbackRecord {
            app_id: app.id.clone(),
            created_at: updater::now(),
            generation: Uuid::new_v4().to_string(),
            npm_package: "@openai/codex".into(),
            package_manager: "npm".into(),
            from_version: "0.39.0".into(),
            to_version: "0.40.0".into(),
        };
        store.save_npm_rollback(&rec)?;
        assert_eq!(
            available_rollback(&store, &app)?.unwrap().from_version,
            "0.39.0"
        );
        let activity = History {
            app_id: app.id.clone(),
            from_version: Some("0.40.0".into()),
            to_version: "0.39.0".into(),
            asset_name: "@openai/codex (npm)".into(),
            checksum_status: "Verified(NpmRegistry)".into(),
            outcome: Outcome::ManualRollback,
            message: "已通过 npm 回退到旧版本".into(),
            started_at: updater::now(),
            finished_at: updater::now(),
        };
        store.consume_npm_rollback(&app.id, Some(&activity))?;
        assert!(available_rollback(&store, &app)?.is_none());
        let hist = store.history()?;
        assert_eq!(hist[0].outcome, Outcome::ManualRollback);
        assert_eq!(hist[0].from_version.as_deref(), Some("0.40.0"));
        assert_eq!(hist[0].to_version, "0.39.0");
        Ok(())
    }
}
