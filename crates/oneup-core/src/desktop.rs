//! Desktop operations shared by the command bridge and isolated fixtures.
use crate::{
    InstallMode, SourceKind,
    npm::{self, NpmClient, NpmInspectPreview, NpmUpgradeResult, PackageManager},
    resolver::{self, Confidence, Report, Status},
    scanner::{self, ScanOptions},
    source::{Check, GitHubReleaseSource, Quota, Release, WebAccess},
    storage::{AppPaths, History, ManagedApp, Outcome, SecretStore, Settings, StateStore},
    updater::{self, Engine, NativeLauncher, UpdateProgressEvent},
    version,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

#[derive(Clone)]
pub struct Desktop {
    pub paths: AppPaths,
    pub store: StateStore,
    pub secrets: Arc<dyn SecretStore>,
}

#[derive(Serialize)]
pub enum CheckState {
    Unchecked,
    Cached,
    Checked,
    Failed,
    Limited,
    Deferred,
}
#[derive(Serialize)]
pub struct Row {
    pub web_access: WebAccess,
    pub version_only: bool,
    pub reviewed_manifest: Option<(String, Option<String>)>,
    pub reviewed_digest: Option<String>,
    pub checked_at: Option<i64>,
    pub check_state: CheckState,
    pub binding: ManagedApp,
    pub report: Report,
    pub notes: Option<String>,
    pub last_failure: Option<(String, String)>,
    pub sources: Vec<String>,
}
#[derive(Serialize)]
pub struct Details {
    pub row: Row,
    pub history: Vec<History>,
    pub rollback: Option<updater::rollback::Info>,
}
#[derive(Serialize)]
pub struct Bootstrap {
    pub quota: Quota,
    pub apps: Vec<Row>,
    pub settings: Settings,
    pub ignored: Vec<String>,
    pub token_saved: bool,
    pub auth_kind: Option<crate::storage::AuthKind>,
    pub github_login: Option<String>,
    pub oauth_available: bool,
}
#[derive(Serialize)]
pub struct Response<T> {
    pub items: Vec<T>,
    pub quota: Quota,
}
#[derive(Deserialize)]
pub struct Binding {
    pub name: String,
    pub repository: String,
    pub path: PathBuf,
    pub mode: InstallMode,
    pub asset_pattern: Option<String>,
    pub include_prerelease: bool,
    pub skipped_tag: Option<String>,
}
#[derive(Serialize, Clone)]
pub struct Progress {
    pub id: String,
    #[serde(flatten)]
    pub event: UpdateProgressEvent,
}
#[derive(Deserialize)]
pub struct Target {
    pub reviewed_manifest: Option<(String, Option<String>)>,
    pub reviewed_digest: Option<String>,
    pub repository: String,
    pub id: String,
    pub tag: String,
    pub asset: String,
}

fn repository(value: &str) -> Result<String> {
    let value = value.trim().trim_end_matches('/');
    let repo = value.strip_prefix("https://github.com/").unwrap_or(value);
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    ensure!(
        crate::source::valid_repo(repo),
        "请输入 owner/repo 或 GitHub 仓库地址"
    );
    Ok(repo.to_owned())
}

fn high(r: &Report) -> bool {
    r.confidence == Confidence::High
        && r.repository.is_some()
        && r.matched_asset.is_some()
        && r.error.is_none()
}
fn apply_full(binding: &ManagedApp, report: &mut Report, release: Release) -> Option<String> {
    let asset = updater::matched_asset(binding, &release);
    let digest = release
        .assets
        .iter()
        .find(|a| Some(&a.name) == asset.as_ref())
        .and_then(|a| a.digest.clone());
    if report.version_status(&release.tag_name) == Status::UpdateAvailable
        && binding.skipped_tag.as_ref() != Some(&release.tag_name)
    {
        let mut current = binding.clone();
        current.last_known_version = report.local.as_ref().map(|v| v.normalized.clone());
        match updater::plan(&current, &release) {
            Ok(p) if p.digest.is_some() || !p.checksum_candidates.is_empty() => {}
            Ok(_) => {
                report.error = Some("作者未提供 SHA-256 校验信息，请前往发布页手动更新".into());
            }
            Err(e) => {
                report.error = Some(if asset.is_none() {
                    "没有唯一匹配的安装包，请查看发布页或调整匹配规则".into()
                } else {
                    format!("{e:#}")
                });
            }
        }
    }
    report.apply(binding.repository.clone(), release, asset);
    if report.error.is_some() {
        report.status = Status::UpdateAvailable;
    }
    if report.latest == binding.skipped_tag {
        report.status = Status::Skipped;
    }
    digest
}
impl Desktop {
    pub fn new(paths: AppPaths, secrets: Arc<dyn SecretStore>) -> Result<Self> {
        let store = StateStore::open(&paths)?;
        Ok(Self {
            store,
            paths,
            secrets,
        })
    }
    pub fn github(&self) -> Result<GitHubReleaseSource> {
        let token = self
            .secrets
            .github_token()?
            .or_else(|| std::env::var("GITHUB_TOKEN").ok());
        GitHubReleaseSource::configured(
            token,
            Some(self.store.clone()),
            &self.store.settings()?.proxy,
        )
        .map_err(anyhow::Error::msg)
    }
    pub fn get(&self, id: &str) -> Result<ManagedApp> {
        self.store
            .apps()?
            .into_iter()
            .find(|a| a.id == id)
            .context("软件已移除，请刷新")
    }
    pub fn set_public_web(&self, repositories: Vec<String>, enabled: bool) -> Result<()> {
        let client = self.github()?;
        let apps = self.store.apps()?;
        let mut keys = vec![];
        for repo in repositories {
            ensure!(
                crate::source::valid_repo(&repo)
                    && apps
                        .iter()
                        .any(|a| !a.include_prerelease && a.repository.eq_ignore_ascii_case(&repo)),
                "绑定已变化，请重新确认仓库"
            );
            let cached = client.cached(&repo, false).map_err(anyhow::Error::msg)?;
            ensure!(
                client.web_access(false, &cached) != WebAccess::ApiOnly,
                "当前授权方式不使用公开网页检查"
            );
            keys.push(client.key(&repo, false));
        }
        self.store.allow_public_web(&keys, enabled)
    }
    async fn row_npm(
        &self,
        mut binding: ManagedApp,
        result: Option<Result<(npm::NpmPackageInfo, bool), anyhow::Error>>,
    ) -> Result<Row> {
        let pkg = binding.npm_package.clone().unwrap_or_default();
        let local = if binding.watch.is_some() {
            None
        } else {
            npm::resolve_installed_dir(&binding)
                .and_then(|d| npm::read_package_json_version(&d))
                .map(|v| version::LocalVersion {
                    raw: v.clone(),
                    normalized: v,
                    source: "package.json".into(),
                })
        };
        let npm_client = NpmClient::configured(self.store.clone()).ok();
        let cached = npm_client
            .as_ref()
            .and_then(|c| c.cached(&pkg).ok().flatten());
        let (info, checked_at, check_state, problem) = match result {
            Some(Ok((info, reused))) => (
                Some(info),
                Some(updater::now()),
                if reused {
                    CheckState::Cached
                } else {
                    CheckState::Checked
                },
                None,
            ),
            Some(Err(e)) => (
                cached.as_ref().map(|(i, _, _)| i.clone()),
                cached.as_ref().map(|(_, t, _)| *t),
                CheckState::Failed,
                Some(format!("{e:#}")),
            ),
            None => match cached {
                Some((info, ts, _)) => (Some(info), Some(ts), CheckState::Cached, None),
                None => (None, None, CheckState::Unchecked, None),
            },
        };
        let mut app = binding.as_app();
        app.updater_hints = vec![];
        let mut report = Report {
            app,
            local: local.clone(),
            repository: Some(binding.repository.clone()),
            latest: None,
            status: Status::Scanned,
            confidence: Confidence::High,
            matched_asset: None,
            evidence: vec![],
            error: problem,
        };
        if let Some(w) = &mut binding.watch {
            if let Some(ref i) = info {
                let old = w.clone();
                w.latest_version = i.version.clone();
                w.release_url = format!("https://www.npmjs.com/package/{pkg}");
                if let Some(desc) = &i.description {
                    w.release_notes = desc.clone();
                }
                if *w != old {
                    let _ = self.store.refresh_watch(&binding.id, w);
                }
            }
            report.latest = (!w.latest_version.is_empty()).then(|| w.latest_version.clone());
            report.status = if report.error.is_some() {
                Status::Error
            } else if w.latest_version.is_empty() {
                Status::Scanned
            } else if w.latest_version != w.seen_version {
                Status::UpdateAvailable
            } else {
                Status::Current
            };
            return Ok(Row {
                web_access: WebAccess::ApiOnly,
                version_only: false,
                reviewed_manifest: None,
                reviewed_digest: None,
                checked_at,
                check_state,
                notes: info
                    .and_then(|i| i.description)
                    .or_else(|| Some(w.release_notes.clone())),
                last_failure: None,
                sources: vec!["npm".into()],
                binding,
                report,
            });
        }
        if let Some(ref i) = info {
            let latest_tag = format!("v{}", i.version);
            report.latest = Some(latest_tag.clone());
            report.status = report.version_status(&latest_tag);
            if binding.skipped_tag.as_ref() == Some(&latest_tag)
                || binding.skipped_tag.as_deref() == Some(i.version.as_str())
            {
                report.status = Status::Skipped;
            }
            if report.status == Status::UpdateAvailable {
                report.matched_asset = Some(format!("{pkg}@{}", i.version));
            }
        }
        if report.error.is_some() {
            report.status = Status::Error;
        }
        if let Some(l) = &local {
            binding.last_known_version = Some(l.normalized.clone());
        }
        let notes = info.map(|i| {
            let mut lines = Vec::new();
            if let Some(d) = i.description {
                lines.push(d);
            }
            if let Some(h) = i.homepage {
                lines.push(format!("\n主页：[{h}]({h})"));
            }
            lines.push(format!(
                "\n包来源：[npmjs.com/package/{pkg}](https://www.npmjs.com/package/{pkg})"
            ));
            if let Some(int) = i.integrity {
                lines.push(format!("\n完整性：`{int}`"));
            }
            lines.join("\n")
        });
        Ok(Row {
            web_access: WebAccess::ApiOnly,
            version_only: false,
            reviewed_manifest: None,
            reviewed_digest: None,
            checked_at,
            check_state,
            notes,
            last_failure: self.store.latest_failure(&binding.id)?,
            sources: vec!["npm".into()],
            binding,
            report,
        })
    }
    async fn row(
        &self,
        mut binding: ManagedApp,
        client: &GitHubReleaseSource,
        result: Option<Result<Check, String>>,
    ) -> Result<Row> {
        if binding.source_kind == SourceKind::Npm {
            return self.row_npm(binding, None).await;
        }
        let mut app = binding.as_app();
        let local = if binding.watch.is_some() {
            None
        } else {
            app.updater_hints = scanner::hints(&app, &Default::default());
            version::detect(&app).await
        };
        let mut report = Report {
            app,
            local,
            repository: Some(binding.repository.clone()),
            latest: None,
            status: Status::Scanned,
            confidence: Confidence::High,
            matched_asset: None,
            evidence: vec![],
            error: None,
        };
        let repo = &binding.repository;
        let pre = binding.include_prerelease;
        let checked = result.is_some();
        let cached = client.cached(repo, pre).map_err(anyhow::Error::msg)?;
        let web_access = client.web_access(pre, &cached);
        let mut candidate = match &result {
            Some(Ok(c)) => c.candidate.clone(),
            _ => cached.web_tag.clone(),
        };
        let page = if result.is_none() && web_access == WebAccess::Public {
            candidate
                .as_deref()
                .and_then(|tag| client.cached_page(repo, tag))
        } else {
            None
        };
        if page.is_some() {
            candidate = None;
        }
        let version_only = candidate.is_some();
        let value = if version_only || page.is_some() {
            None
        } else {
            cached.item(pre)
        };
        let previous = page.or_else(|| {
            value
                .clone()
                .and_then(|v| serde_json::from_value::<Release>(v).ok())
        });
        let (release, mut check_state, problem) = match result {
            Some(Ok(c)) => (
                c.release,
                if c.reused {
                    CheckState::Cached
                } else {
                    CheckState::Checked
                },
                None,
            ),
            Some(Err(e)) => (previous, CheckState::Failed, Some(e)),
            None => {
                let state = if previous.is_some() || version_only {
                    CheckState::Cached
                } else {
                    CheckState::Unchecked
                };
                (previous, state, cached.problem)
            }
        };
        if let Some(w) = &mut binding.watch {
            if checked && problem.is_none() {
                if let Some(tag) = candidate.or_else(|| release.map(|r| r.tag_name)) {
                    let old = w.clone();
                    if tag != w.latest_version {
                        w.release_notes.clear();
                    }
                    w.latest_version = tag;
                    w.release_url = crate::storage::release_link(repo, &w.latest_version);
                    if let Some(body) = value
                        .filter(|v| v["tag_name"] == w.latest_version)
                        .and_then(|v| v["body"].as_str().map(String::from))
                    {
                        w.release_notes = body;
                    }
                    if *w != old {
                        self.store.refresh_watch(&binding.id, w)?;
                    }
                } else if !w.latest_version.is_empty() {
                    report.error = Some("暂未找到正式发布版".into());
                }
            }
            if !checked {
                check_state = CheckState::Cached;
            }
            report.latest = (!w.latest_version.is_empty()).then(|| w.latest_version.clone());
            report.status = if let Some(e) = problem.filter(|_| checked) {
                report.error = Some(e);
                Status::Error
            } else if w.latest_version.is_empty() {
                Status::Scanned
            } else if w.latest_version != w.seen_version {
                Status::UpdateAvailable
            } else {
                Status::Current
            };
            return Ok(Row {
                web_access,
                version_only: false,
                reviewed_manifest: None,
                reviewed_digest: None,
                checked_at: cached.checked_at,
                check_state,
                notes: Some(w.release_notes.clone()),
                last_failure: None,
                sources: vec![],
                binding,
                report,
            });
        }
        let mut reviewed_digest = None;
        let mut reviewed_manifest = None;
        if let Some(tag) = candidate {
            report.status = report.version_status(&tag);
            report.latest = Some(tag);
            if report.latest == binding.skipped_tag {
                report.status = Status::Skipped;
            }
        } else if let Some(release) = release {
            reviewed_manifest = updater::manifest(&binding, &release);
            reviewed_digest = apply_full(&binding, &mut report, release);
        } else if checked {
            report.status = Status::NoRelease;
        }
        if let Some(error) = problem {
            check_state = match error.as_str() {
                crate::source::DEFERRED => CheckState::Deferred,
                crate::source::PAUSED => CheckState::Limited,
                _ => CheckState::Failed,
            };
            if matches!(check_state, CheckState::Failed) {
                report.status = Status::Error;
                report.error = Some(error);
            } else {
                report.status = Status::Scanned;
                report.matched_asset = None;
                reviewed_digest = None;
            }
        }
        if !binding.executable.is_file() {
            check_state = CheckState::Failed;
            report.status = Status::Error;
            report.error = Some("找不到本机程序，请检查安装路径".into());
        }
        if let Some(local) = &report.local {
            binding.last_known_version = Some(local.normalized.clone());
        }
        let notes = value.and_then(|v| v["body"].as_str().map(String::from));
        Ok(Row {
            web_access,
            version_only,
            reviewed_manifest,
            reviewed_digest,
            checked_at: cached.checked_at,
            check_state,
            last_failure: self.store.latest_failure(&binding.id)?,
            sources: binding.evidence.iter().map(|(s, _)| s.clone()).collect(),
            binding,
            report,
            notes,
        })
    }
    pub async fn list(&self) -> Result<Vec<Row>> {
        let client = self.github()?;
        let mut rows = vec![];
        for a in self.store.apps()? {
            rows.push(self.row(a, &client, None).await?)
        }
        Ok(rows)
    }
    pub async fn bootstrap(&self) -> Result<Bootstrap> {
        let token_saved = self.secrets.github_token()?.is_some();
        let auth = if token_saved {
            self.store.auth_info()?
        } else {
            None
        };
        let auth_kind = if token_saved {
            Some(
                auth.as_ref()
                    .map(|a| a.kind)
                    .unwrap_or(crate::storage::AuthKind::Pat),
            )
        } else {
            None
        };
        let github_login = auth.and_then(|a| a.login);
        Ok(Bootstrap {
            quota: self.github()?.quota(),
            apps: self.list().await?,
            settings: self.store.settings()?,
            ignored: self.store.ignored()?,
            token_saved,
            auth_kind,
            github_login,
            oauth_available: crate::oauth::client_id().is_some(),
        })
    }
    pub async fn detail(&self, id: &str) -> Result<Details> {
        let row = self.row(self.get(id)?, &self.github()?, None).await?;
        let history = self
            .store
            .history()?
            .into_iter()
            .filter(|h| h.app_id == id)
            .take(8)
            .collect();
        let rollback = if row.binding.watch.is_some() {
            None
        } else if row.binding.source_kind == SourceKind::Npm {
            npm::available_rollback(&self.store, &row.binding)?
        } else {
            updater::rollback::available(&self.store, &row.binding)?
        };
        Ok(Details {
            row,
            history,
            rollback,
        })
    }
    pub async fn check(&self, id: Option<String>, force: bool) -> Result<Response<Row>> {
        updater::rollback::cleanup(&self.paths, &self.store, false)?;
        let client = self.github()?;
        self.check_with(id, force, &client).await
    }
    pub(crate) async fn check_with(
        &self,
        id: Option<String>,
        force: bool,
        client: &GitHubReleaseSource,
    ) -> Result<Response<Row>> {
        self.check_targets(id, force, client, None).await
    }

    pub async fn review_packages(&self, ids: Vec<String>) -> Result<Response<Row>> {
        self.check_targets(None, false, &self.github()?, Some(&ids))
            .await
    }

    pub(crate) async fn check_targets(
        &self,
        id: Option<String>,
        force: bool,
        client: &GitHubReleaseSource,
        review: Option<&[String]>,
    ) -> Result<Response<Row>> {
        let mut items = vec![];
        let targets = match id {
            Some(id) => vec![self.get(&id)?],
            None => self.store.apps()?,
        };
        // Different installations can share one repository and channel. Reuse
        // errors as well as successes for this batch, including a forced check.
        let mut checks = std::collections::HashMap::new();
        let mut confirmations = std::collections::HashMap::new();
        for app in targets {
            if app.source_kind == SourceKind::Npm {
                if review.is_some() {
                    continue;
                }
                let pkg = app.npm_package.clone().unwrap_or_default();
                let npm_res = match NpmClient::configured(self.store.clone()) {
                    Ok(c) => c.fetch_latest(&pkg, force).await,
                    Err(e) => Err(e),
                };
                let row = self.row_npm(app, Some(npm_res)).await?;
                if let Some(local) = &row.report.local {
                    self.store.set_version(&row.binding.id, &local.normalized)?;
                }
                items.push(row);
                continue;
            }
            if app.watch.is_some() {
                if review.is_none() {
                    let result = client.watch_version(&app.repository, force).await;
                    items.push(self.row(app, client, Some(result)).await?);
                }
                continue;
            }
            let mut row = if let Some(ids) = review {
                if !ids.contains(&app.id) {
                    continue;
                }
                // Resolve the candidate from our own scoped storage. No web refresh,
                // installation or user-supplied asset names on this path.
                self.row(app, client, None).await?
            } else {
                let key = client.key(&app.repository, app.include_prerelease);
                let result = match checks.entry(key) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let cached = client.cached(&app.repository, app.include_prerelease).ok();
                        let incomplete = cached.as_ref().is_some_and(|c| {
                            c.stale
                                || c.problem.is_some()
                                || c.checked_at.is_none()
                                || c.item(app.include_prerelease)
                                    .and_then(|v| serde_json::from_value::<Release>(v).ok())
                                    .is_some_and(|release| {
                                        let is_newer = app
                                            .last_known_version
                                            .as_deref()
                                            .and_then(version::normalize)
                                            .zip(version::normalize(&release.tag_name))
                                            .is_some_and(|(old, new)| new > old);
                                        updater::matched_asset(&app, &release).is_none()
                                            || (is_newer
                                                && app.skipped_tag.as_ref()
                                                    != Some(&release.tag_name)
                                                && !updater::plan(&app, &release).is_ok_and(|p| {
                                                    p.digest.is_some()
                                                        || !p.checksum_candidates.is_empty()
                                                }))
                                    })
                        });
                        entry.insert(
                            client
                                .bound_version(
                                    &app.repository,
                                    app.include_prerelease,
                                    force || incomplete,
                                )
                                .await,
                        )
                    }
                };
                self.row(app, client, Some(result.clone())).await?
            };
            if row.version_only
                && row.report.status == Status::UpdateAvailable
                && matches!(row.check_state, CheckState::Checked | CheckState::Cached)
                && let Some(tag) = row.report.latest.clone()
                && (client.quota().retry_at.is_none()
                    || (client.primary_only() && row.web_access == WebAccess::Public))
            {
                let repo = &row.binding.repository;
                let confirmation = match confirmations.entry(client.key(repo, false)) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => entry.insert(
                        client
                            .confirm_candidate(repo, &tag, force || review.is_some())
                            .await,
                    ),
                };
                match confirmation {
                    Ok(check) => {
                        if let Some(release) = check.release.clone() {
                            row.reviewed_manifest = updater::manifest(&row.binding, &release);
                            row.reviewed_digest =
                                apply_full(&row.binding, &mut row.report, release);
                            row.version_only = false;
                            row.check_state = CheckState::Checked;
                            let cached = client.cached(repo, false).map_err(anyhow::Error::msg)?;
                            row.checked_at = cached.checked_at;
                            row.notes = if cached.web_tag.is_some() {
                                None
                            } else {
                                cached
                                    .item(false)
                                    .and_then(|v| v["body"].as_str().map(String::from))
                            };
                        }
                    }
                    Err(error)
                        if !matches!(
                            error.as_str(),
                            crate::source::DEFERRED | crate::source::PAUSED
                        ) =>
                    {
                        row.report.error = Some(format!("核对安装包失败。{error}"));
                    }
                    _ => {}
                }
            }
            if let Some(local) = &row.report.local {
                self.store.set_version(&row.binding.id, &local.normalized)?;
            }
            items.push(row);
        }
        Ok(Response {
            items,
            quota: client.quota(),
        })
    }
    pub async fn scan(&self) -> Result<Response<Candidate>> {
        let client = self.github()?;
        let mut opts = ScanOptions::default();
        let settings = self.store.settings()?;
        opts.directories.extend(settings.scan_roots);
        let ignored = self.store.ignored()?;
        let managed = self.store.apps()?;
        let mut apps = scanner::discover(&opts);
        apps.retain(|a| {
            let path = a.executable.to_string_lossy().to_lowercase();
            !managed.iter().any(|m| {
                m.executable
                    .as_os_str()
                    .eq_ignore_ascii_case(a.executable.as_os_str())
            }) && !ignored.iter().any(|s| {
                s.eq_ignore_ascii_case(&path)
                    || s.eq_ignore_ascii_case(&a.name)
                    || s.eq_ignore_ascii_case(&a.directory().to_string_lossy())
            }) && !settings.exclude_patterns.iter().any(|p| {
                glob::Pattern::new(&p.to_lowercase())
                    .is_ok_and(|p| p.matches(&path) || p.matches(&a.name.to_lowercase()))
            })
        });
        let reports = resolver::inspect_all(apps, &opts.rules, Some(&client)).await;
        let mut unmatched = self.integrate(reports)?;
        // Discover globally installed Agent CLIs via npm/pnpm/bun package.json (zero GitHub API quota).
        let extra_pkgs: Vec<String> = managed
            .iter()
            .filter_map(|m| m.npm_package.clone())
            .collect();
        let npm_clis = npm::discover_global_clis(&extra_pkgs);
        let current_managed = self.store.apps()?;
        let mut new_npm = Vec::new();
        for cli in npm_clis {
            let pkg_key = cli.package.to_ascii_lowercase();
            let already = current_managed.iter().any(|m| {
                m.source_kind == SourceKind::Npm
                    && m.npm_package
                        .as_deref()
                        .is_some_and(|p| p.eq_ignore_ascii_case(&pkg_key))
                    && m.package_manager
                        .as_deref()
                        .is_none_or(|pm| pm.eq_ignore_ascii_case(cli.manager.as_str()))
            });
            let is_ignored = ignored.iter().any(|s| {
                s.eq_ignore_ascii_case(&cli.executable.to_string_lossy())
                    || s.eq_ignore_ascii_case(&cli.package)
            });
            if already || is_ignored {
                continue;
            }
            if let Ok(mut app) = ManagedApp::npm(
                cli.display_name,
                cli.package,
                cli.manager.as_str().into(),
                cli.executable,
                cli.package_dir,
                Some(cli.command),
                cli.github_repo,
                None,
            ) {
                app.verified = false;
                app.last_known_version = Some(cli.version);
                new_npm.push(app);
            }
        }
        if !new_npm.is_empty() {
            self.store.save_all(&new_npm)?;
        }
        unmatched.retain(|c| !c.report.app.name.is_empty());
        Ok(Response {
            items: unmatched,
            quota: client.quota(),
        })
    }
    fn integrate(&self, reports: Vec<Report>) -> Result<Vec<Candidate>> {
        let mut added = Vec::new();
        let mut unmatched = Vec::new();
        for r in reports {
            if r.repository
                .as_deref()
                .is_some_and(|r| r.eq_ignore_ascii_case("york1228/OneUp"))
                || !r.app.executable.is_file()
            {
                continue;
            }
            if !high(&r) {
                unmatched.push(Candidate { report: r });
                continue;
            }
            let mut a = ManagedApp::new(
                r.app.name.clone(),
                r.app.executable.clone(),
                r.app.mode,
                r.repository.clone().unwrap(),
            )?;
            a.verified = false;
            a.last_known_version = r.local.as_ref().map(|v| v.normalized.clone());
            a.evidence = r
                .evidence
                .iter()
                .map(|e| (e.source.clone(), e.detail.clone()))
                .collect();
            if a.mode == InstallMode::SingleBinaryCli {
                a.asset_pattern = r.matched_asset.as_ref().map(|s| glob::Pattern::escape(s));
            }
            added.push(a);
        }
        self.store.save_all(&added)?;
        Ok(unmatched)
    }
    pub fn ignore(&self, path: String) -> Result<()> {
        self.store.ignore_app(&path)
    }
    pub async fn inspect_npm(&self, input: &str) -> Result<NpmInspectPreview> {
        let pkg = npm::parse_npm_input(input)?;
        let client = NpmClient::configured(self.store.clone())?;
        let (info, _) = client.fetch_latest(&pkg, false).await?;
        let env = npm::env_status().await;
        let available_managers = env
            .into_iter()
            .filter(|i| i.available && matches!(i.name.as_str(), "npm" | "pnpm" | "bun"))
            .map(|i| i.name)
            .collect();
        let display_name = npm::known_cli_by_package(&pkg)
            .map(|k| k.display_name.to_owned())
            .unwrap_or_else(|| pkg.rsplit('/').next().unwrap_or(&pkg).to_owned());
        let already_tracked_id = self
            .store
            .apps()?
            .into_iter()
            .find(|a| {
                a.source_kind == SourceKind::Npm
                    && a.npm_package
                        .as_deref()
                        .is_some_and(|p| p.eq_ignore_ascii_case(&pkg))
            })
            .map(|a| a.id);
        Ok(NpmInspectPreview {
            package: pkg,
            display_name,
            version: info.version,
            integrity: info.integrity,
            description: info.description,
            homepage: info.homepage,
            repository_github: info.repository_github,
            available_managers,
            already_tracked_id,
        })
    }
    pub async fn add_npm_package(
        &self,
        input: &str,
        manager: Option<String>,
        watch_only: bool,
        emit_log: &(dyn Fn(String) + Send + Sync),
    ) -> Result<String> {
        let pkg = npm::parse_npm_input(input)?;
        let client = NpmClient::configured(self.store.clone())?;
        let (info, _) = client.fetch_latest(&pkg, false).await?;
        let known = npm::known_cli_by_package(&pkg);
        let display_name = known
            .map(|k| k.display_name.to_owned())
            .unwrap_or_else(|| pkg.rsplit('/').next().unwrap_or(&pkg).to_owned());
        let cmd_name = known.map(|k| k.command.to_owned());
        let pm = PackageManager::parse(manager.as_deref().unwrap_or("npm"))?;
        if watch_only {
            let watch = crate::storage::Watch {
                seen_version: info.version.clone(),
                latest_version: info.version.clone(),
                release_notes: info.description.unwrap_or_default(),
                release_url: format!("https://www.npmjs.com/package/{pkg}"),
                repo_icon: String::new(),
            };
            let app = ManagedApp::npm(
                display_name,
                pkg,
                pm.as_str().into(),
                PathBuf::new(),
                PathBuf::new(),
                cmd_name,
                info.repository_github,
                Some(watch),
            )?;
            self.store.save(&app)?;
            return Ok(app.id);
        }
        npm::run_manager_command(pm, &pkg, &info.version, emit_log).await?;
        let discovered = npm::discover_global_clis(std::slice::from_ref(&pkg))
            .into_iter()
            .find(|c| c.package.eq_ignore_ascii_case(&pkg) && c.manager == pm);
        let (exe, install_dir, actual_ver) = match discovered {
            Some(c) => (c.executable, c.package_dir, c.version),
            None => (
                PathBuf::new(),
                std::env::var_os("APPDATA")
                    .map(|p| PathBuf::from(p).join("npm/node_modules").join(&pkg))
                    .unwrap_or_else(|| self.paths.tmp.clone()),
                info.version.clone(),
            ),
        };
        let mut app = ManagedApp::npm(
            display_name,
            pkg,
            pm.as_str().into(),
            exe,
            install_dir,
            cmd_name,
            info.repository_github,
            None,
        )?;
        app.last_known_version = Some(actual_ver);
        self.store.save(&app)?;
        Ok(app.id)
    }
    pub async fn upgrade_npm(
        &self,
        id: &str,
        target_version: &str,
        emit_log: &(dyn Fn(String) + Send + Sync),
    ) -> Result<NpmUpgradeResult> {
        let app = self.get(id)?;
        ensure!(
            app.source_kind == SourceKind::Npm,
            "该软件不是 npm Agent CLI"
        );
        npm::upgrade_npm_app(&self.store, &app, target_version, emit_log).await
    }
    pub async fn rollback_npm(
        &self,
        id: &str,
        generation: &str,
        emit_log: &(dyn Fn(String) + Send + Sync),
    ) -> Result<String> {
        let app = self.get(id)?;
        ensure!(
            app.source_kind == SourceKind::Npm,
            "该软件不是 npm Agent CLI"
        );
        npm::rollback_npm_app(&self.store, &app, generation, emit_log).await
    }
    pub async fn save(&self, id: Option<String>, b: Binding) -> Result<String> {
        let (exe, mode) = scanner::selected(&b.path, Some(b.mode))?;
        let mut a = ManagedApp::new(
            b.name.trim().to_owned(),
            exe,
            mode,
            repository(&b.repository)?,
        )?;
        if let Some(id) = id {
            let old = self.get(&id)?;
            a.id = id;
            a.verified = old.verified || a.repository != old.repository;
            a.preserve_patterns = old.preserve_patterns;
            if a.repository == old.repository
                && a.executable == old.executable
                && a.mode == old.mode
            {
                a.evidence = old.evidence;
                if old.asset_pattern == b.asset_pattern {
                    a.asset_rule = old.asset_rule;
                }
            }
        }
        a.asset_pattern = b.asset_pattern.filter(|p| !p.trim().is_empty());
        a.include_prerelease = b.include_prerelease;
        a.skipped_tag = b.skipped_tag;
        a.last_known_version = version::detect(&a.as_app()).await.map(|v| v.normalized);
        self.store.save(&a)?;
        Ok(a.id)
    }
    fn record_preflight(
        &self,
        target: &Target,
        from: Option<String>,
        event: &UpdateProgressEvent,
        started_at: i64,
    ) -> Result<()> {
        let (outcome, message) = match event {
            UpdateProgressEvent::PlanChanged {
                old_tag,
                old_asset,
                new_tag,
                new_asset,
                reason,
            } => (
                Outcome::PlanChanged,
                format!(
                    "{reason}（{old_tag} / {old_asset} → {new_tag} / {}）",
                    new_asset.as_deref().unwrap_or("无对应安装包")
                ),
            ),
            UpdateProgressEvent::Failed { reason } => (Outcome::Failed, reason.clone()),
            _ => anyhow::bail!("无效的更新结果"),
        };
        self.store.record(&History {
            app_id: target.id.clone(),
            from_version: from,
            to_version: target.tag.clone(),
            asset_name: target.asset.clone(),
            checksum_status: "NotStarted".into(),
            outcome,
            message,
            started_at,
            finished_at: updater::now(),
        })
    }

    async fn run_target(
        &self,
        target: &Target,
        release: &Release,
        app: &ManagedApp,
        engine: &Engine<'_>,
        emit: &updater::Progress<'_>,
    ) -> Result<UpdateProgressEvent> {
        let asset = updater::matched_asset(app, release);
        if release.tag_name != target.tag || asset.as_ref() != Some(&target.asset) {
            let reason = if asset.is_none() {
                format!("{} 暂无对应的安装包，请核对软件来源", release.tag_name)
            } else if release.tag_name != target.tag {
                format!(
                    "发布版本已变化（{} → {}），已刷新目标，请再次点击「更新」确认",
                    target.tag, release.tag_name
                )
            } else {
                format!(
                    "安装包已变化（{} → {}），请再次点击「更新」确认",
                    target.asset,
                    asset.as_deref().unwrap_or_default()
                )
            };
            return Ok(UpdateProgressEvent::PlanChanged {
                old_tag: target.tag.clone(),
                old_asset: target.asset.clone(),
                new_tag: release.tag_name.clone(),
                new_asset: asset,
                reason,
            });
        }
        ensure!(
            target.reviewed_manifest == updater::manifest(app, release),
            "作者的校验文件发生变化，请重新检查更新"
        );
        ensure!(
            target.reviewed_digest.is_some() || target.reviewed_manifest.is_some(),
            "尚未核对安装包，请重新检查更新"
        );
        if let Some(previous) = &target.reviewed_digest {
            let current = release
                .assets
                .iter()
                .find(|a| a.name == target.asset)
                .and_then(|a| a.digest.as_deref());
            ensure!(
                current.is_some_and(|s| s.eq_ignore_ascii_case(previous)),
                "同一版本的安装包摘要发生变化，已停止安装，请手动核对发布页"
            );
        }
        // Engine owns the history row once a job starts. Hold its terminal event
        // for the common per-item return path, even if delivery via IPC fails.
        let terminal = Mutex::new(None);
        let result = engine
            .update(app, release, &|event| {
                if matches!(
                    event,
                    UpdateProgressEvent::Failed { .. }
                        | UpdateProgressEvent::RolledBack { .. }
                        | UpdateProgressEvent::Completed { .. }
                ) {
                    *terminal.lock().unwrap() = Some(event);
                } else {
                    emit(event);
                }
            })
            .await;
        if let Some(event) = terminal.into_inner().unwrap() {
            return Ok(event);
        }
        result?;
        anyhow::bail!("未收到更新结果，请检查软件版本")
    }
    async fn update_one<F: Future<Output = std::result::Result<Option<Release>, String>>>(
        &self,
        target: &Target,
        fetch: impl FnOnce(String, bool) -> F,
        engine: &Engine<'_>,
        emit: &updater::Progress<'_>,
    ) -> Result<UpdateProgressEvent> {
        let started = updater::now();
        let mut from = None;
        let result = async {
            let mut app = self.get(&target.id)?;
            ensure!(app.watch.is_none(), "仅关注项目不能执行更新");
            ensure!(app.verified, "请先核对软件的 GitHub 仓库");
            ensure!(
                app.repository.eq_ignore_ascii_case(&target.repository),
                "仓库已变更，请重新检查并确认来源"
            );
            let local = version::detect(&app.as_app())
                .await
                .context("无法确认本地版本")?;
            from = Some(local.normalized);
            app.last_known_version = from.clone();
            let release = fetch(app.repository.clone(), app.include_prerelease)
                .await
                .map_err(anyhow::Error::msg)?
                .context("找不到发行版")?;
            self.run_target(target, &release, &app, engine, emit).await
        }
        .await;
        let event = match result {
            Ok(event @ UpdateProgressEvent::PlanChanged { .. }) => event,
            Ok(event) => return Ok(event),
            Err(e) => UpdateProgressEvent::Failed {
                reason: format!("{e:#}"),
            },
        };
        self.record_preflight(target, from, &event, started)?;
        Ok(event)
    }
    pub async fn update(
        &self,
        targets: Vec<Target>,
        emit: impl Fn(Progress) + Send + Sync,
    ) -> Result<Vec<Progress>> {
        updater::rollback::cleanup(&self.paths, &self.store, false)?;
        let setup = self.github().and_then(|client| {
            Engine::new(&self.paths, &self.store, &NativeLauncher).map(|engine| (client, engine))
        });
        self.update_targets(targets, setup, emit).await
    }
    pub(crate) async fn update_targets(
        &self,
        targets: Vec<Target>,
        setup: Result<(GitHubReleaseSource, Engine<'_>)>,
        emit: impl Fn(Progress) + Send + Sync,
    ) -> Result<Vec<Progress>> {
        let mut results = Vec::with_capacity(targets.len());
        for target in targets {
            let wrap = |event| Progress {
                id: target.id.clone(),
                event,
            };
            if let Ok(app) = self.get(&target.id)
                && app.source_kind == SourceKind::Npm
            {
                emit(wrap(UpdateProgressEvent::Queued));
                emit(wrap(UpdateProgressEvent::Installing));
                let target_ver = target.tag.trim_start_matches(['v', 'V']);
                let event = match npm::upgrade_npm_app(&self.store, &app, target_ver, &|_| {}).await
                {
                    Ok(res) => UpdateProgressEvent::Completed {
                        new_version: res.to_version,
                        cleaned_bytes: 0,
                        auto_clean: true,
                        warning: None,
                    },
                    Err(e) => UpdateProgressEvent::Failed {
                        reason: format!("{e:#}"),
                    },
                };
                let item = wrap(event);
                emit(item.clone());
                results.push(item);
                continue;
            }
            let result = match &setup {
                Ok((client, engine)) => {
                    let plan = &target;
                    self.update_one(
                        &target,
                        |repo, pre| async move {
                            client
                                .install_release(
                                    &repo,
                                    pre,
                                    &plan.tag,
                                    plan.reviewed_digest.as_deref(),
                                )
                                .await
                        },
                        engine,
                        &|e| emit(wrap(e)),
                    )
                    .await
                }
                Err(e) => {
                    let event = UpdateProgressEvent::Failed {
                        reason: format!("无法准备更新：{e:#}"),
                    };
                    self.record_preflight(&target, None, &event, updater::now())
                        .map(|()| event)
                }
            };
            let event = result.unwrap_or_else(|e| UpdateProgressEvent::Failed {
                reason: format!("无法保存更新记录：{e:#}"),
            });
            let item = wrap(event);
            emit(item.clone());
            results.push(item);
        }
        Ok(results)
    }
}
#[derive(Serialize)]
pub struct Candidate {
    pub report: Report,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::MemorySecrets;
    use std::fs;

    #[tokio::test]
    async fn cached_detail_settings_and_bootstrap_do_not_leak_secrets() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let secrets = Arc::new(MemorySecrets::default());
        secrets.set_github_token("test-secret-placeholder")?;
        let d = Desktop::new(AppPaths::new(dir.path()), secrets)?;
        let path = dir.path().join("MockApp.exe");
        fs::write(&path, b"synthetic")?;
        fs::write(dir.path().join("package.json"), br#"{"version":"1.5.0"}"#)?;
        let binding = |prerelease| Binding {
            name: "MockApp".into(),
            repository: "https://github.com/owner/repo.git/".into(),
            mode: InstallMode::Portable,
            path: path.clone(),
            asset_pattern: Some("MockApp-*.zip".into()),
            skipped_tag: None,
            include_prerelease: prerelease,
        };
        let id = d.save(None, binding(false)).await?;
        d.store.record_check(&d.github()?.key("owner/repo",false),updater::now(),Some(("tag",br#"{"tag_name":"v2.0.0","body":"**Release**","assets":[{"name":"MockApp-Windows.zip"}]}"#)),None)?;
        let boot = d.bootstrap().await?;
        assert!(boot.token_saved);
        assert!(!serde_json::to_string(&boot)?.contains("test-secret-placeholder"));
        let row = &boot.apps[0];
        assert_eq!(row.report.status, Status::UpdateAvailable);
        assert_eq!(row.notes.as_deref(), Some("**Release**"));
        assert!(row.report.error.as_deref().unwrap().contains("SHA-256"));
        let mut edited = binding(false);
        edited.skipped_tag = Some("v2.0.0".into());
        d.save(Some(id.clone()), edited).await?;
        assert_eq!(d.detail(&id).await?.row.report.status, Status::Skipped);
        d.save(Some(id.clone()), binding(true)).await?;
        d.store.record_check(&d.github()?.key("owner/repo",true),updater::now(),Some(("pre",br#"[{"draft":true},{"draft":false,"tag_name":"v2.1.0-rc.1","body":"Preview","assets":[]}]"#)),None)?;
        assert_eq!(d.detail(&id).await?.row.notes.as_deref(), Some("Preview"));
        assert!(d.store.remove(&id)?);
        assert!(path.is_file());
        Ok(())
    }

    #[tokio::test]
    async fn scan_adds_matches_for_review_and_ignore_removes_them() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let d = Desktop::new(
            AppPaths::new(dir.path()),
            Arc::new(MemorySecrets::default()),
        )?;
        let mut reports = vec![];
        for name in ["High", "Low", "Renamed"] {
            let path = dir.path().join(format!("{name}.exe"));
            fs::write(&path, b"stub")?;
            let app = ManagedApp::new(
                name.into(),
                path,
                InstallMode::SingleBinaryCli,
                "org/test".into(),
            )?;
            let mut r = d.row(app, &d.github()?, None).await?.report;
            if name == "Renamed" {
                r.repository = Some("YORK1228/oneup".into());
            }
            if name == "High" {
                r.matched_asset = Some("test-windows.zip".into());
            }
            reports.push(r);
        }
        let unmatched = d.integrate(reports)?;
        assert_eq!(unmatched.len(), 1);
        assert_eq!(unmatched[0].report.app.name, "Low");
        let apps = d.store.apps()?;
        assert_eq!(apps.len(), 1);
        let app = &apps[0];
        assert!(!app.verified);
        d.store.verify(std::slice::from_ref(&app.id))?;
        assert!(d.get(&app.id)?.verified);
        assert_eq!(
            d.store.apps()?[0].asset_pattern.as_deref(),
            Some("test-windows.zip")
        );
        d.ignore(app.executable.to_string_lossy().into_owned())?;
        assert_eq!(d.store.ignored()?.len(), 1);
        assert!(d.store.apps()?.is_empty());
        assert!(app.executable.exists());
        Ok(())
    }

    #[tokio::test]
    async fn stale_target_is_recorded_then_only_the_confirmed_plan_runs() -> Result<()> {
        use crate::updater::{InstallerLauncher, InstallerPlan};
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let dir = tempfile::tempdir()?;
        let d = Desktop::new(
            AppPaths::new(dir.path().join("home")),
            Arc::new(MemorySecrets::default()),
        )?;
        let exe = dir.path().join("Argus.exe");
        fs::write(&exe, b"synthetic")?;
        let metadata = dir.path().join("package.json");
        fs::write(&metadata, br#"{"version":"0.8.0"}"#)?;
        let app = ManagedApp::new(
            "Argus".into(),
            exe,
            InstallMode::SystemInstaller,
            "test/Argus".into(),
        )?;
        d.store.save(&app)?;
        let raw = br#"{"tag_name":"v0.9.2","assets":[{"name":"Argus_0.9.2_x64-setup.exe","digest":"sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"}]}"#;
        let fetch = |_: String, _: bool| async {
            Ok(Some(serde_json::from_slice::<Release>(raw).unwrap()))
        };
        let mut t = Target {
            reviewed_manifest: None,
            reviewed_digest: None,
            repository: app.repository.clone(),
            id: app.id.clone(),
            tag: "v0.9.1".into(),
            asset: "Argus_0.9.1_x64-setup.exe".into(),
        };
        struct Mock(PathBuf);
        impl InstallerLauncher for Mock {
            fn launch(&self, p: &InstallerPlan) -> Result<u32> {
                assert_eq!(fs::read(&p.path)?, b"test");
                fs::write(&self.0, br#"{"version":"0.9.2"}"#)?;
                Ok(0)
            }
        }
        let mock = Mock(metadata);
        let server = TcpListener::bind("127.0.0.1:0")?;
        let engine = Engine::new(&d.paths, &d.store, &mock)?.loopback(server.local_addr()?)?;
        let stale = d
            .update_one(&t, fetch, &engine, &|_| panic!("unexpected job"))
            .await?;
        let json = serde_json::to_value(stale)?;
        assert_eq!(json["stage"], "PlanChanged");
        assert_eq!(json["old_tag"], "v0.9.1");
        assert_eq!(json["new_tag"], "v0.9.2");
        assert_eq!(json["old_asset"], t.asset);
        assert_eq!(json["new_asset"], "Argus_0.9.2_x64-setup.exe");
        let history = d.store.history()?;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].outcome, Outcome::PlanChanged);
        assert_eq!(history[0].checksum_status, "NotStarted");
        assert!(history[0].message.contains(&t.asset) && history[0].message.contains("0.9.2_x64"));
        assert_eq!(fs::read_dir(&d.paths.tmp)?.count(), 0);
        d.store.record_check(
            &d.github()?.key(&app.repository, false),
            updater::now(),
            Some(("v2", raw)),
            None,
        )?;
        let row = d.list().await?.pop().unwrap();
        assert!(row.last_failure.is_none());
        t.tag = row.report.latest.unwrap();
        assert!(matches!(
            d.update_one(&t, fetch, &engine, &|_| panic!("different asset"))
                .await?,
            UpdateProgressEvent::PlanChanged { .. }
        ));
        t.asset = row.report.matched_asset.unwrap();
        t.reviewed_digest = Some(format!("sha256:{}", "0".repeat(64)));
        let changed = d
            .run_target(&t, &serde_json::from_slice(raw)?, &app, &engine, &|_| {
                panic!("digest changed")
            })
            .await
            .unwrap_err();
        assert!(changed.to_string().contains("摘要发生变化"));
        t.reviewed_digest = row.reviewed_digest;
        let worker = std::thread::spawn(move || {
            let (mut socket, _) = server.accept().unwrap();
            let mut request = [0; 1024];
            let len = socket.read(&mut request).unwrap();
            assert!(request[..len].starts_with(
                b"GET /test/Argus/releases/download/v0.9.2/Argus_0.9.2_x64-setup.exe "
            ));
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ntest")
                .unwrap();
        });
        let success = d.update_one(&t, fetch, &engine, &|_| {}).await?;
        worker.join().unwrap();
        assert!(matches!(
            success,
            UpdateProgressEvent::Completed {
                cleaned_bytes: 4,
                ..
            }
        ));
        let history = d.store.history()?;
        assert_eq!(history.len(), 3);
        assert_eq!(history[0].outcome, Outcome::Succeeded);
        assert_eq!(d.list().await?[0].report.status, Status::Current);
        Ok(())
    }

    #[tokio::test]
    async fn unconfirmed_updates_are_blocked_and_failures_survive_refresh() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let d = Desktop::new(
            AppPaths::new(dir.path()),
            Arc::new(MemorySecrets::default()),
        )?;
        let mut app = ManagedApp::new(
            "Sample".into(),
            dir.path().join("Sample.exe"),
            InstallMode::Portable,
            "org/sample".into(),
        )?;
        app.verified = false;
        d.store.save(&app)?;
        let targets = vec![Target {
            reviewed_manifest: None,
            reviewed_digest: None,
            repository: app.repository.clone(),
            id: app.id.clone(),
            tag: "v2.0.0".into(),
            asset: "sample.zip".into(),
        }];
        let events = Mutex::new(Vec::new());
        let results = d
            .update(targets, |e| events.lock().unwrap().push(e))
            .await?;
        assert_eq!(
            serde_json::to_value(&results)?,
            serde_json::to_value(events.into_inner().unwrap())?
        );
        assert!(
            matches!(&results[0].event,UpdateProgressEvent::Failed{reason} if reason.contains("核对"))
        );
        let mut history = d.store.history()?;
        assert_eq!(history.len(), 1);
        assert_eq!(
            d.list().await?[0].last_failure.as_ref().unwrap().0,
            "Failed"
        );
        history[0].outcome = Outcome::RolledBack;
        d.store.record(&history[0])?;
        assert_eq!(
            d.list().await?[0].last_failure.as_ref().unwrap().0,
            "RolledBack"
        );
        history[0].outcome = Outcome::Succeeded;
        d.store.record(&history[0])?;
        assert!(d.list().await?[0].last_failure.is_none());
        Ok(())
    }

    #[test]
    fn validates_repositories_and_flattens_tauri_events() -> Result<()> {
        assert!(repository("https://other.invalid/owner/tool").is_err());
        assert!(repository("https://github.com/owner/tool/releases").is_err());
        let event = Progress {
            id: "app".into(),
            event: UpdateProgressEvent::Downloading {
                downloaded_bytes: 3,
                total_bytes: Some(7),
            },
        };
        assert_eq!(
            serde_json::to_value(&event)?,
            serde_json::json!({"id":"app","stage":"Downloading","downloaded_bytes":3,"total_bytes":7})
        );
        Ok(())
    }
}
