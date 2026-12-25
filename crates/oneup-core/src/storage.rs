mod github;
mod rollback;
mod secrets;
mod v030;
pub(crate) use rollback::*;
pub use secrets::*;
pub use v030::{NpmCacheEntry, NpmRollbackRecord};

use crate::{InstallMode, SourceKind, scanner::App, source::valid_repo};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub database: PathBuf,
    pub tmp: PathBuf,
    pub webview: PathBuf,
    pub logs: PathBuf,
}
impl AppPaths {
    pub fn standard() -> Result<Self> {
        let root = std::env::var_os("ONEUP_HOME")
            .map(PathBuf::from)
            .or_else(|| directories::BaseDirs::new().map(|d| d.data_local_dir().join("OneUp")))
            .context("Local app data unavailable")?;
        ensure!(root.is_absolute(), "Expected absolute OneUp home");
        Ok(Self::new(root))
    }
    pub fn new(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            database: root.join("data/oneup.db"),
            tmp: root.join("tmp"),
            webview: root.join("webview"),
            logs: root.join("logs"),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetRule {
    pub architecture: String,
    pub required: Vec<String>,
    pub excluded: Vec<String>,
    pub extension: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Watch {
    pub seen_version: String,
    pub latest_version: String,
    pub release_notes: String,
    pub release_url: String,
    pub repo_icon: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedApp {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<Watch>,
    pub id: String,
    pub name: String,
    pub executable: PathBuf,
    pub install_path: PathBuf,
    pub mode: InstallMode,
    pub repository: String,
    pub asset_pattern: Option<String>,
    pub asset_rule: Option<AssetRule>,
    pub include_prerelease: bool,
    pub skipped_tag: Option<String>,
    pub preserve_patterns: Vec<String>,
    pub last_known_version: Option<String>,
    pub confidence: String,
    #[serde(default = "enabled")]
    pub verified: bool,
    #[serde(default, skip_serializing)]
    pub evidence: Vec<(String, String)>,
    #[serde(default)]
    pub source_kind: SourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub npm_package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_manager: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_command: Option<String>,
}
pub(crate) fn release_link(repo: &str, tag: &str) -> String {
    if tag.is_empty() {
        format!("https://github.com/{repo}/releases")
    } else {
        format!("https://github.com/{repo}/releases/tag/{tag}")
    }
}

impl ManagedApp {
    pub fn new(
        name: String,
        executable: PathBuf,
        mode: InstallMode,
        repository: String,
    ) -> Result<Self> {
        Self::create(name, executable, mode, repository, None)
    }
    pub fn subscription(repository: String, tag: String, notes: String) -> Result<Self> {
        let (owner, name) = repository.split_once('/').context("Invalid owner/repo")?;
        let watch = Watch {
            seen_version: tag.clone(),
            latest_version: tag.clone(),
            release_notes: notes,
            release_url: release_link(&repository, &tag),
            repo_icon: format!("https://github.com/{owner}.png"),
        };
        Self::create(
            name.into(),
            PathBuf::new(),
            InstallMode::Portable,
            repository,
            Some(watch),
        )
    }
    fn create(
        name: String,
        executable: PathBuf,
        mode: InstallMode,
        repository: String,
        watch: Option<Watch>,
    ) -> Result<Self> {
        let app = Self {
            watch,
            id: Uuid::new_v4().to_string(),
            name,
            install_path: executable.parent().unwrap_or(Path::new("")).into(),
            executable,
            mode,
            repository,
            asset_rule: None,
            asset_pattern: None,
            include_prerelease: false,
            skipped_tag: None,
            preserve_patterns: vec![],
            last_known_version: None,
            confidence: "High".into(),
            verified: true,
            evidence: vec![],
            source_kind: SourceKind::Github,
            npm_package: None,
            package_manager: None,
            cli_command: None,
        };
        app.validate()?;
        Ok(app)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn npm(
        name: String,
        npm_package: String,
        package_manager: String,
        executable: PathBuf,
        install_path: PathBuf,
        cli_command: Option<String>,
        github_repo: Option<String>,
        watch: Option<Watch>,
    ) -> Result<Self> {
        let repository = github_repo.filter(|r| valid_repo(r)).unwrap_or_else(|| {
            let slug = npm_package
                .replace('@', "")
                .replace('/', "-")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
                .collect::<String>();
            let slug = if slug.is_empty() { "pkg".into() } else { slug };
            format!("npm/{slug}")
        });
        let app = Self {
            watch,
            id: Uuid::new_v4().to_string(),
            name,
            executable,
            install_path,
            mode: InstallMode::SingleBinaryCli,
            repository,
            asset_pattern: None,
            asset_rule: None,
            include_prerelease: false,
            skipped_tag: None,
            preserve_patterns: vec![],
            last_known_version: None,
            confidence: "High".into(),
            verified: true,
            evidence: vec![("npm".into(), npm_package.clone())],
            source_kind: SourceKind::Npm,
            npm_package: Some(npm_package),
            package_manager: Some(package_manager),
            cli_command,
        };
        app.validate()?;
        Ok(app)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.is_empty() && !self.name.trim().is_empty(),
            "Missing identity"
        );
        if self.source_kind == SourceKind::Npm {
            let pkg = self
                .npm_package
                .as_deref()
                .context("Missing npm package name")?;
            crate::npm::validate_package_name(pkg)?;
            if let Some(pm) = &self.package_manager {
                ensure!(
                    matches!(pm.as_str(), "npm" | "pnpm" | "bun"),
                    "Unsupported package manager"
                );
            }
            if self.watch.is_some() {
                ensure!(
                    self.executable.as_os_str().is_empty()
                        && self.install_path.as_os_str().is_empty(),
                    "Invalid npm subscription"
                );
                return Ok(());
            }
            ensure!(
                self.install_path.is_absolute()
                    && !self
                        .install_path
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir)),
                "Invalid npm install_path"
            );
            if !self.executable.as_os_str().is_empty() {
                ensure!(
                    self.executable.is_absolute()
                        && !self
                            .executable
                            .components()
                            .any(|c| matches!(c, std::path::Component::ParentDir)),
                    "Invalid npm executable path"
                );
            }
            return Ok(());
        }
        ensure!(valid_repo(&self.repository), "Invalid owner/repo");
        if let Some(w) = &self.watch {
            ensure!(
                self.executable.as_os_str().is_empty()
                    && self.install_path.as_os_str().is_empty()
                    && w.release_url == release_link(&self.repository, &w.latest_version)
                    && (w.seen_version.is_empty() || !w.latest_version.is_empty()),
                "Invalid subscription"
            );
            return Ok(());
        }
        ensure!(
            self.executable.is_absolute()
                && self.executable.parent() == Some(&self.install_path)
                && self.install_path.parent().is_some()
                && !self
                    .install_path
                    .components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
                && self
                    .executable
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe")),
            "Expected absolute .exe directly under install_path"
        );
        for p in self.preserve_patterns.iter().chain(&self.asset_pattern) {
            glob::Pattern::new(p)?;
        }
        Ok(())
    }
    pub fn as_app(&self) -> App {
        App {
            name: self.name.clone(),
            executable: self.executable.clone(),
            mode: self.mode,
            links: vec![],
            display_version: None,
            updater_hints: vec![],
            trusted_cli: self.mode == InstallMode::SingleBinaryCli
                && crate::scanner::ScanOptions::default()
                    .trusted_cli
                    .contains(&self.executable)
                && !self.executable.is_symlink(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum ProxyMode {
    #[default]
    System,
    Direct,
    Custom(String),
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum InstallerExecutionMode {
    #[default]
    Silent,
    Interactive,
}

fn enabled() -> bool {
    true
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AuthKind {
    OAuth,
    Pat,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuthInfo {
    pub kind: AuthKind,
    pub login: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen_app_version: Option<String>,
    #[serde(default)]
    pub onboarding_seen: bool,
    pub scan_roots: Vec<PathBuf>,
    pub exclude_patterns: Vec<String>,
    pub proxy: ProxyMode,
    #[serde(default)]
    pub default_install_dir: Option<PathBuf>,
    pub download_cache_dir: Option<String>,
    pub installer_mode: InstallerExecutionMode,
    pub auto_clean_downloads: bool,
    #[serde(default)]
    pub skill_presets_disabled: Vec<String>,
    #[serde(default)]
    pub skill_custom_dirs: Vec<PathBuf>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            last_seen_app_version: None,
            onboarding_seen: false,
            scan_roots: vec![],
            exclude_patterns: vec![],
            proxy: ProxyMode::System,
            default_install_dir: None,
            download_cache_dir: None,
            installer_mode: InstallerExecutionMode::Silent,
            auto_clean_downloads: true,
            skill_presets_disabled: vec![],
            skill_custom_dirs: vec![],
        }
    }
}
impl Settings {
    fn validate(&self) -> Result<()> {
        if let Some(path) = &self.default_install_dir {
            crate::updater::cache::validate_path(path)?;
        }
        if let Some(path) = &self.download_cache_dir {
            crate::updater::cache::validate_path(Path::new(path))?;
        }
        for path in &self.skill_custom_dirs {
            crate::updater::cache::validate_path(path)?;
        }
        for p in &self.exclude_patterns {
            glob::Pattern::new(p)?;
        }
        if let ProxyMode::Custom(url) = &self.proxy {
            let u = reqwest::Url::parse(url)?;
            ensure!(
                matches!(u.scheme(), "http" | "https")
                    && u.has_host()
                    && u.username().is_empty()
                    && u.password().is_none()
                    && u.query().is_none()
                    && u.fragment().is_none()
                    && u.path() == "/"
                    && !url.contains(['@', '\\', '?', '#'])
                    && !url
                        .trim_end_matches('/')
                        .split_once("://")
                        .context("Invalid proxy")?
                        .1
                        .contains('/'),
                "Use a proxy origin without credentials or path"
            );
        }
        Ok(())
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppManifest {
    pub schema_version: u32,
    pub apps: Vec<ManagedApp>,
    pub ignored: Vec<String>,
    pub settings: Settings,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Outcome {
    Succeeded,
    PlanChanged,
    RolledBack,
    ManualRollback,
    Failed,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct History {
    pub app_id: String,
    pub from_version: Option<String>,
    pub to_version: String,
    pub asset_name: String,
    pub checksum_status: String,
    pub outcome: Outcome,
    pub message: String,
    pub started_at: i64,
    pub finished_at: i64,
}

#[derive(Clone)]
pub struct StateStore(
    Arc<Mutex<Connection>>,
    pub(crate) Arc<crate::source::Requests>,
);
fn json(value: impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(&value)?)
}
fn save(c: &Connection, a: &ManagedApp) -> Result<()> {
    a.validate()?;
    let (owner, repo) = a.repository.split_once('/').unwrap();
    let exec_key = if a.source_kind == SourceKind::Npm {
        let pkg = a.npm_package.as_deref().unwrap_or("").to_ascii_lowercase();
        if a.watch.is_some() {
            format!("npm-watch:{pkg}")
        } else if !a.executable.as_os_str().is_empty() {
            a.executable.to_str().context("Invalid path")?.to_owned()
        } else {
            format!(
                "npm:{pkg}:{}",
                a.install_path.to_string_lossy().to_ascii_lowercase()
            )
        }
    } else if a.watch.is_some() {
        format!("watch:{}", a.repository.to_ascii_lowercase())
    } else {
        a.executable.to_str().context("Invalid path")?.to_owned()
    };
    let source_kind_str = match a.source_kind {
        SourceKind::Github => "github",
        SourceKind::Npm => "npm",
    };
    c.execute(
        "INSERT INTO managed_apps(
            id,name,repo_owner,repo_name,install_mode,install_path,executable_path,
            asset_pattern,variant_rule,include_prerelease,skipped_version,
            preserve_patterns,last_known_version,confidence,evidence_json,verified,watch_json,
            source_kind,npm_package,package_manager,cli_command)
         VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
         ON CONFLICT(id) DO UPDATE SET
            name=excluded.name, repo_owner=excluded.repo_owner, repo_name=excluded.repo_name,
            install_mode=excluded.install_mode, install_path=excluded.install_path,
            executable_path=excluded.executable_path, asset_pattern=excluded.asset_pattern,
            variant_rule=excluded.variant_rule, include_prerelease=excluded.include_prerelease,
            skipped_version=excluded.skipped_version, preserve_patterns=excluded.preserve_patterns,
            last_known_version=excluded.last_known_version, confidence=excluded.confidence,
            evidence_json=excluded.evidence_json, verified=excluded.verified, watch_json=excluded.watch_json,
            source_kind=excluded.source_kind, npm_package=excluded.npm_package,
            package_manager=excluded.package_manager, cli_command=excluded.cli_command, updated_at=unixepoch()",
        params![
            a.id,
            a.name,
            owner,
            repo,
            format!("{:?}", a.mode),
            a.install_path.to_str(),
            // The legacy UNIQUE NOT NULL column doubles as a subscription key only in SQLite.
            exec_key,
            a.asset_pattern,
            json(&a.asset_rule)?,
            a.include_prerelease,
            a.skipped_tag,
            json(&a.preserve_patterns)?,
            a.last_known_version,
            a.confidence,
            json(&a.evidence)?,
            a.verified,
            a.watch.as_ref().map(json).transpose()?,
            source_kind_str,
            a.npm_package,
            a.package_manager,
            a.cli_command
        ],
    )?;
    Ok(())
}
impl StateStore {
    pub fn open(paths: &AppPaths) -> Result<Self> {
        for dir in [&paths.tmp, &paths.logs, paths.database.parent().unwrap()] {
            fs::create_dir_all(dir)?;
        }
        let mut c = Connection::open(&paths.database)?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(include_str!("storage/schema.sql"))?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('managed_apps') WHERE name='verified')",
            [],
            |r| r.get::<_, bool>(0),
        )? {
            tx.execute_batch(
                "ALTER TABLE managed_apps ADD COLUMN verified INTEGER NOT NULL DEFAULT 1",
            )?;
        }
        if !tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info('managed_apps') WHERE name='watch_json')",[],|r|r.get::<_,bool>(0))?{
            tx.execute_batch("ALTER TABLE managed_apps ADD COLUMN watch_json TEXT")?;
        }
        Self::migrate_v030(&tx)?;
        tx.commit()?;
        Ok(Self(Arc::new(Mutex::new(c)), Arc::default()))
    }
    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.0.lock().expect("state lock")
    }
    pub fn save(&self, a: &ManagedApp) -> Result<()> {
        save(&self.db(), a)
    }
    pub fn mark_watch_seen(&self, id: &str) -> Result<()> {
        let changed=self.db().execute(
            "UPDATE managed_apps SET watch_json=json_set(watch_json,'$.seen_version',json_extract(watch_json,'$.latest_version')),
                updated_at=unixepoch() WHERE id=? AND watch_json IS NOT NULL",
            [id])?;
        ensure!(changed == 1, "关注项不存在");
        Ok(())
    }
    pub(crate) fn refresh_watch(&self, id: &str, w: &Watch) -> Result<()> {
        self.db().execute(
            "UPDATE managed_apps SET watch_json=json_set(watch_json,'$.latest_version',?,'$.release_notes',?,'$.release_url',?),
                updated_at=unixepoch() WHERE id=? AND watch_json IS NOT NULL",
            params![w.latest_version,w.release_notes,w.release_url,id])?;
        Ok(())
    }
    pub(crate) fn register_install(&self, app: &mut ManagedApp) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let key = format!("watch:{}", app.repository.to_ascii_lowercase());
        if let Some(id) = tx
            .query_row(
                "SELECT id FROM managed_apps WHERE executable_path=? AND watch_json IS NOT NULL",
                [key],
                |r| r.get(0),
            )
            .optional()?
        {
            app.id = id;
        }
        save(&tx, app)?;
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn save_all(&self, apps: &[ManagedApp]) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        for app in apps {
            save(&tx, app)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_version(&self, id: &str, version: &str) -> Result<()> {
        self.db().execute(
            "UPDATE managed_apps SET last_known_version=?, updated_at=unixepoch() WHERE id=?",
            params![version, id],
        )?;
        Ok(())
    }
    pub fn remove(&self, id: &str) -> Result<bool> {
        Ok(self
            .db()
            .execute("DELETE FROM managed_apps WHERE id=?", [id])?
            > 0)
    }
    pub fn apps(&self) -> Result<Vec<ManagedApp>> {
        let c = self.db();
        let mut stmt = c.prepare(
            "SELECT id,name,repo_owner||'/'||repo_name,install_mode,install_path,executable_path,
                    asset_pattern,variant_rule,include_prerelease,skipped_version,
                    preserve_patterns,last_known_version,confidence,evidence_json,verified,watch_json,
                    source_kind,npm_package,package_manager,cli_command
             FROM managed_apps
             WHERE NOT EXISTS (SELECT 1 FROM ignored_apps WHERE identifier=executable_path)
             ORDER BY name,id",
        )?;
        let mut rows = stmt.query([])?;
        let mut apps = vec![];
        while let Some(r) = rows.next()? {
            let parse = |i| r.get::<_, String>(i);
            let watch = r
                .get::<_, Option<String>>(15)?
                .map(|v| serde_json::from_str(&v))
                .transpose()?;
            let source_kind = match r.get::<_, Option<String>>(16)?.as_deref() {
                Some("npm") => SourceKind::Npm,
                _ => SourceKind::Github,
            };
            let exec_raw = parse(5)?;
            apps.push(ManagedApp {
                id: r.get(0)?,
                name: r.get(1)?,
                repository: r.get(2)?,
                mode: serde_json::from_value(parse(3)?.into())?,
                install_path: parse(4)?.into(),
                executable: if watch.is_some()
                    || exec_raw.starts_with("npm:")
                    || exec_raw.starts_with("npm-watch:")
                {
                    PathBuf::new()
                } else {
                    exec_raw.into()
                },
                watch,
                asset_pattern: r.get(6)?,
                asset_rule: serde_json::from_str(&parse(7)?)?,
                include_prerelease: r.get(8)?,
                skipped_tag: r.get(9)?,
                preserve_patterns: serde_json::from_str(&parse(10)?)?,
                last_known_version: r.get(11)?,
                confidence: r.get(12)?,
                evidence: serde_json::from_str(&parse(13)?)?,
                verified: r.get(14)?,
                source_kind,
                npm_package: r.get(17)?,
                package_manager: r.get(18)?,
                cli_command: r.get(19)?,
            });
        }
        Ok(apps)
    }
    pub fn verify(&self, ids: &[String]) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        for id in ids {
            ensure!(
                tx.execute(
                    "UPDATE managed_apps SET verified=1, updated_at=unixepoch() WHERE id=?",
                    [id]
                )? == 1,
                "软件已移除，请刷新列表"
            );
        }
        tx.commit()?;
        Ok(())
    }
    pub fn ignore_app(&self, path: &str) -> Result<()> {
        // Keep the binding so unignoring restores the original review state.
        self.set_ignored(path, true)
    }
    pub fn set_ignored(&self, key: &str, ignored: bool) -> Result<()> {
        self.db().execute(
            if ignored {
                "INSERT OR IGNORE INTO ignored_apps VALUES(?)"
            } else {
                "DELETE FROM ignored_apps WHERE identifier=?"
            },
            [key],
        )?;
        Ok(())
    }
    pub fn ignored(&self) -> Result<Vec<String>> {
        Ok(self
            .db()
            .prepare("SELECT identifier FROM ignored_apps ORDER BY identifier")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn settings(&self) -> Result<Settings> {
        let raw: Option<String> = self
            .db()
            .query_row("SELECT value FROM app_settings WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?;
        let s: Settings = raw
            .map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_default();
        s.validate()?;
        Ok(s)
    }
    pub fn set_settings(&self, s: &Settings) -> Result<()> {
        s.validate()?;
        let mut c = self.db();
        let tx = c.transaction()?;
        let old_proxy = tx
            .query_row("SELECT value FROM app_settings WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .and_then(|raw| serde_json::from_str::<Settings>(&raw).ok())
            .map(|old| old.proxy)
            .unwrap_or_default();
        tx.execute("REPLACE INTO app_settings VALUES(1,?)", [json(s)?])?;
        if old_proxy != s.proxy {
            tx.execute(
                "INSERT OR IGNORE INTO github_stale(repo_key)
                 SELECT repo_key FROM github_checks UNION SELECT repo_key FROM etag_cache",
                [],
            )?;
            tx.execute("DELETE FROM npm_cache", [])?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn auth_info(&self) -> Result<Option<AuthInfo>> {
        Ok(self
            .db()
            .query_row("SELECT value FROM app_settings WHERE id=3", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .and_then(|raw| serde_json::from_str::<AuthInfo>(&raw).ok()))
    }
    pub fn set_auth_info(&self, info: Option<&AuthInfo>) -> Result<()> {
        match info {
            Some(info) => {
                self.db()
                    .execute("REPLACE INTO app_settings VALUES(3,?)", [json(info)?])?;
            }
            None => {
                self.db()
                    .execute("DELETE FROM app_settings WHERE id=3", [])?;
            }
        }
        Ok(())
    }
    pub fn invalidate_all_checks(&self) -> Result<()> {
        self.db().execute(
            "INSERT OR IGNORE INTO github_stale(repo_key)
             SELECT repo_key FROM github_checks UNION SELECT repo_key FROM etag_cache",
            [],
        )?;
        self.db().execute("DELETE FROM npm_cache", [])?;
        Ok(())
    }
    pub fn export(&self) -> Result<String> {
        let mut settings = self.settings()?;
        settings.last_seen_app_version = None;
        settings.onboarding_seen = false;
        Ok(serde_json::to_string_pretty(&AppManifest {
            schema_version: 1,
            apps: self.apps()?,
            ignored: self.ignored()?,
            settings,
        })?)
    }
    /// Merge bindings by ID atomically. Cache and history remain local.
    pub fn import(&self, text: &str) -> Result<()> {
        let mut m: AppManifest = serde_json::from_str(text)?;
        let current = self.settings()?;
        m.settings.last_seen_app_version = current.last_seen_app_version;
        m.settings.onboarding_seen = current.onboarding_seen;
        ensure!(m.schema_version == 1, "Unsupported manifest");
        m.settings.validate()?;
        let mut c = self.db();
        let tx = c.transaction()?;
        for a in m.apps {
            save(&tx, &a)?;
        }
        for key in m.ignored {
            tx.execute("INSERT OR IGNORE INTO ignored_apps VALUES(?)", [key])?;
        }
        tx.execute("REPLACE INTO app_settings VALUES(1,?)", [json(m.settings)?])?;
        tx.commit()?;
        Ok(())
    }

    fn insert_history(tx: &Connection, h: &History) -> Result<()> {
        tx.execute(
            "INSERT INTO update_history(app_id,from_version,to_version,asset_name,
                checksum_status,outcome,message,started_at,finished_at) VALUES(?,?,?,?,?,?,?,?,?)",
            params![
                h.app_id,
                h.from_version,
                h.to_version,
                h.asset_name,
                h.checksum_status,
                format!("{:?}", h.outcome),
                h.message,
                h.started_at,
                h.finished_at
            ],
        )?;
        Ok(())
    }

    pub fn record(&self, h: &History) -> Result<()> {
        let mut c = self.db();
        let tx = c.transaction()?;
        Self::insert_history(&tx, h)?;
        if h.outcome == Outcome::Succeeded {
            tx.execute(
                "UPDATE managed_apps SET last_known_version=?,updated_at=unixepoch() WHERE id=?",
                params![h.to_version, h.app_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub fn latest_failure(&self, id: &str) -> Result<Option<(String, String)>> {
        let last: Option<(String,String)> = self.db().query_row(
            "SELECT outcome,coalesce(message,'') FROM update_history WHERE app_id=? ORDER BY id DESC LIMIT 1",
            [id], |r| Ok((r.get(0)?,r.get(1)?))).optional()?;
        Ok(last.filter(|(stage, _)| matches!(stage.as_str(), "Failed" | "RolledBack")))
    }
    pub fn history(&self) -> Result<Vec<History>> {
        let c = self.db();
        let mut stmt = c.prepare(
            "SELECT app_id,from_version,to_version,asset_name,checksum_status,
                    outcome,message,started_at,finished_at FROM update_history ORDER BY id DESC",
        )?;
        let mut rows = stmt.query([])?;
        let mut entries = vec![];
        while let Some(r) = rows.next()? {
            entries.push(History {
                app_id: r.get(0)?,
                from_version: r.get(1)?,
                to_version: r.get(2)?,
                asset_name: r.get(3)?,
                checksum_status: r.get(4)?,
                outcome: serde_json::from_value(r.get::<_, String>(5)?.into())?,
                message: r.get(6)?,
                started_at: r.get(7)?,
                finished_at: r.get(8)?,
            });
        }
        Ok(entries)
    }
}
