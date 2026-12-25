pub mod cache;
pub use cache::sweep;
pub(crate) mod download;
pub(crate) mod files;
mod installer;
pub mod rollback;
pub mod self_update;
#[cfg(windows)]
mod windows;
pub use installer::{InstallerFlavor, InstallerLauncher, InstallerPlan, NativeLauncher};

use crate::{
    InstallMode,
    resolver::select_asset,
    source::{Release, with_proxy},
    storage::{AppPaths, History, ManagedApp, Outcome, StateStore},
    version::{self, normalize},
};
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Debug, Serialize, Clone, PartialEq)]
#[serde(tag = "stage")]
pub enum UpdateProgressEvent {
    Queued,
    Downloading {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    VerifyingChecksum,
    StoppingProcess {
        pids: Vec<u32>,
    },
    BackingUp,
    Installing,
    VerifyingInstall,
    CleaningUp,
    PlanChanged {
        old_tag: String,
        old_asset: String,
        new_tag: String,
        new_asset: Option<String>,
        reason: String,
    },
    Completed {
        new_version: String,
        cleaned_bytes: u64,
        auto_clean: bool,
        warning: Option<String>,
    },
    RolledBack {
        reason: String,
    },
    Failed {
        reason: String,
    },
}
use UpdateProgressEvent as Event;
pub type Progress<'a> = dyn Fn(Event) + Send + Sync + 'a;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub enum ChecksumStatus {
    Verified(String),
    NotProvided,
}
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("ChecksumMismatch: expected {expected}, actual {actual}，请手动核对发布页")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("ProcessInUse: close {app} (PIDs {pids:?}) and retry")]
    ProcessInUse { app: String, pids: Vec<u32> },
    #[error("Rolled back: {0}")]
    RolledBack(String),
}

#[derive(Debug, Serialize)]
pub struct UpdatePlan {
    pub app_id: String,
    pub mode: InstallMode,
    pub target: PathBuf,
    pub asset: String,
    pub from_version: Option<String>,
    pub to_version: String,
    pub elevated: bool,
    pub checksum_digest: Option<String>,
    pub checksum_asset: Option<String>,
    pub checksum_candidates: Vec<(String, Option<String>)>,
    pub digest: Option<String>,
}
pub fn matched_asset(a: &ManagedApp, r: &Release) -> Option<String> {
    if a.asset_pattern.is_none() && a.asset_rule.is_none() {
        return select_asset(&a.name, a.mode, r)
            .or_else(|| select_asset(a.executable.file_stem()?.to_str()?, a.mode, r));
    }
    let pattern =
        glob::Pattern::new(&a.asset_pattern.as_deref().unwrap_or("*").to_lowercase()).ok()?;
    let mut hits = r.assets.iter().filter(|asset| {
        let name = asset.name.to_lowercase();
        pattern.matches(&name)
            && a.asset_rule.as_ref().is_none_or(|rule| {
                let has = |s: &String| name.contains(&s.to_lowercase());
                has(&rule.architecture)
                    && name.ends_with(&rule.extension.to_lowercase())
                    && rule.required.iter().all(has)
                    && !rule.excluded.iter().any(has)
            })
    });
    let first = hits.next()?;
    hits.next().is_none().then(|| first.name.clone())
}
pub(crate) fn manifest(a: &ManagedApp, r: &Release) -> Option<(String, Option<String>)> {
    use sha2::{Digest, Sha256};
    let list = download::candidates(r, &matched_asset(a, r)?).ok()?;
    match list.as_slice() {
        [] => None,
        [(name, _)] => {
            let asset = r.assets.iter().find(|item| item.name == *name)?;
            Some((name.clone(), asset.digest.clone()))
        }
        many => {
            let mut hasher = Sha256::new();
            for (name, _) in many {
                let raw = r
                    .assets
                    .iter()
                    .find(|item| item.name == *name)
                    .and_then(|item| item.digest.as_deref())
                    .unwrap_or("");
                hasher.update(name.as_bytes());
                hasher.update(b"\0");
                hasher.update(raw.as_bytes());
                hasher.update(b"\n");
            }
            Some((format!("multi:{:x}", hasher.finalize()), None))
        }
    }
}
pub fn plan(a: &ManagedApp, r: &Release) -> Result<UpdatePlan> {
    ensure!(a.watch.is_none(), "仅关注项目不能执行更新");
    a.validate()?;
    let desired = normalize(&r.tag_name).context("Invalid release version")?;
    ensure!(
        a.skipped_tag.as_ref() != Some(&r.tag_name),
        "Skipped version"
    );
    if let Some(old) = a.last_known_version.as_deref().and_then(normalize) {
        ensure!(desired > old, "Already current or ahead");
    }
    let asset = matched_asset(a, r).context("No unique matching variant")?;
    let lower = asset.to_lowercase();
    ensure!(
        match a.mode {
            InstallMode::Portable => lower.ends_with(".zip"),
            InstallMode::SingleBinaryCli => [".zip", ".tar.gz", ".exe"]
                .iter()
                .any(|s| lower.ends_with(s)),
            _ => lower.ends_with(".exe") || lower.ends_with(".msi"),
        },
        "Unsupported package type"
    );
    let checksum_candidates = download::candidates(r, &asset)?;
    let (checksum_asset, checksum_digest) = if checksum_candidates.len() == 1 {
        let (name, hash) = &checksum_candidates[0];
        (Some(name.clone()), hash.clone())
    } else {
        (None, None)
    };
    let digest = download::digest(r, &asset)?;
    Ok(UpdatePlan {
        app_id: a.id.clone(),
        mode: a.mode,
        target: a.executable.clone(),
        asset,
        from_version: a.last_known_version.clone(),
        to_version: r.tag_name.clone(),
        elevated: a.mode == InstallMode::SystemInstaller,
        checksum_digest,
        checksum_asset,
        checksum_candidates,
        digest,
    })
}

pub(crate) fn lock(paths: &AppPaths) -> Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(paths.database.with_file_name("update.lock"))?;
    file.try_lock().context("Another OneUp update is active")?;
    Ok(file)
}
pub struct Engine<'a> {
    paths: &'a AppPaths,
    store: &'a StateStore,
    launcher: &'a dyn InstallerLauncher,
    client: reqwest::Client,
    base: reqwest::Url,
    pub close_timeout: Duration,
    pub relaunch: bool,
}
impl<'a> Engine<'a> {
    pub fn new(
        paths: &'a AppPaths,
        store: &'a StateStore,
        launcher: &'a dyn InstallerLauncher,
    ) -> Result<Self> {
        let client = with_proxy(reqwest::Client::builder(), &store.settings()?.proxy)
            .map_err(anyhow::Error::msg)?
            .https_only(true)
            .referer(false)
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let url = attempt.url();
                if attempt.previous().len() <= 3
                    && url.scheme() == "https"
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.port().is_none()
                    && matches!(
                        url.host_str(),
                        Some(
                            "release-assets.githubusercontent.com"
                                | "objects.githubusercontent.com"
                                | "github-releases.githubusercontent.com"
                        )
                    )
                {
                    attempt.follow()
                } else {
                    attempt.error("安装包跳转来源异常，请手动核对发布页")
                }
            }))
            .timeout(Duration::from_secs(600))
            .user_agent("OneUp")
            .build()?;
        Ok(Self {
            paths,
            store,
            launcher,
            client,
            base: reqwest::Url::parse("https://github.com")?,
            close_timeout: Duration::from_secs(10),
            relaunch: true,
        })
    }
    /// Isolated local HTTP fixture, never receives GitHub credentials.
    pub fn loopback(mut self, addr: std::net::SocketAddr) -> Result<Self> {
        ensure!(addr.ip().is_loopback(), "Expected loopback address");
        self.base = reqwest::Url::parse(&format!("http://{addr}"))?;
        self.client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()?;
        Ok(self)
    }
    pub async fn update(
        &self,
        a: &ManagedApp,
        r: &Release,
        emit: &Progress<'_>,
    ) -> Result<ChecksumStatus> {
        ensure!(a.verified, "请先核对并确认软件的 GitHub 仓库");
        let _guard = lock(self.paths)?;
        rollback::expire(self.store)?;
        let mut current = a.clone();
        if let Some(v) = version::detect(&a.as_app()).await {
            current.last_known_version = Some(v.normalized);
        }
        let p = plan(&current, r)?;
        let mut h = History {
            app_id: a.id.clone(),
            from_version: p.from_version.clone(),
            to_version: p.to_version.clone(),
            asset_name: p.asset.clone(),
            checksum_status: "Pending".into(),
            outcome: Outcome::Failed,
            message: String::new(),
            started_at: now(),
            finished_at: 0,
        };
        emit(Event::Queued);
        let settings = self.store.settings()?;
        let root = cache::root(self.paths, &settings)?;
        let job = tempfile::Builder::new()
            .prefix(&format!("job-{}", Uuid::new_v4()))
            .rand_bytes(0)
            .tempdir_in(&root)?
            .keep();
        let result = async {
            let (package, status) = self.download(a, &p, &job, emit).await?;
            h.checksum_status = match &status {
                ChecksumStatus::Verified(hash) => format!("Verified({hash})"),
                ChecksumStatus::NotProvided => anyhow::bail!("无法验证安装包，请手动核对发布页"),
            };
            if !settings.auto_clean_downloads {
                cache::retain(&root, &package, &a.name, &p.to_version, &p.asset)
                    .context("无法保留下载的安装包")?;
            }
            let strategy: &dyn UpdaterStrategy = match a.mode {
                InstallMode::Portable | InstallMode::SingleBinaryCli => &files::FileStrategy,
                _ => &installer::InstallerStrategy,
            };
            h.message = strategy.apply(self, a, &p, &package, emit).await?;
            Ok::<_, anyhow::Error>(status)
        }
        .await;
        emit(Event::CleaningUp);
        let cleanup = cache::finish(&job);
        h.finished_at = now();
        let event = match &result {
            Ok(_) => {
                h.outcome = Outcome::Succeeded;
                Event::Completed {
                    new_version: p.to_version,
                    cleaned_bytes: if settings.auto_clean_downloads {
                        cleanup.as_ref().copied().unwrap_or(0)
                    } else {
                        0
                    },
                    auto_clean: settings.auto_clean_downloads,
                    warning: cleanup
                        .as_ref()
                        .err()
                        .map(|e| format!("临时文件未能完全清理：{e}")),
                }
            }
            Err(e) => {
                h.message = format!("{e:#}");
                if matches!(
                    e.downcast_ref::<UpdateError>(),
                    Some(UpdateError::RolledBack(_))
                ) {
                    h.outcome = Outcome::RolledBack;
                    Event::RolledBack {
                        reason: h.message.clone(),
                    }
                } else {
                    if matches!(
                        e.downcast_ref::<UpdateError>(),
                        Some(UpdateError::ChecksumMismatch { .. })
                    ) {
                        h.checksum_status = "Mismatch".into();
                    }
                    Event::Failed {
                        reason: h.message.clone(),
                    }
                }
            }
        };
        if let Err(e) = &cleanup {
            h.message.push_str(&format!(" Cleanup failed: {e}"));
        }
        self.store.record(&h)?;
        emit(event);
        cleanup.context("Job cleanup failed")?;
        result
    }
}
pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[async_trait::async_trait]
pub trait UpdaterStrategy: Send + Sync {
    async fn apply(
        &self,
        engine: &Engine<'_>,
        app: &ManagedApp,
        plan: &UpdatePlan,
        package: &Path,
        emit: &Progress<'_>,
    ) -> Result<String>;
}

async fn verify(a: &ManagedApp, p: &UpdatePlan) -> Result<()> {
    verify_version(a, &p.to_version).await.map(|_| ())
}

async fn verify_version(a: &ManagedApp, expected: &str) -> Result<String> {
    ensure!(a.executable.is_file(), "Missing executable");
    let actual = if a.mode == InstallMode::SingleBinaryCli {
        version::cli_version(&a.executable).await
    } else {
        version::detect(&a.as_app()).await.map(|v| v.normalized)
    }
    .context("Unable to verify installed version")?;
    if normalize(&actual) != normalize(expected) {
        bail!("Expected {expected}, found {actual}")
    }
    Ok(actual)
}
