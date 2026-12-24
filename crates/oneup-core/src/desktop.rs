//! Desktop operations shared by the command bridge and isolated fixtures.
use crate::{
    InstallMode,
    resolver::{self, Confidence, Report, Status},
    scanner::{self, ScanOptions},
    source::{GitHubReleaseSource, Quota, Release},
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
pub struct Row {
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
    pub apps: Vec<Row>,
    pub settings: Settings,
    pub ignored: Vec<String>,
    pub token_saved: bool,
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
fn cache_key(a: &ManagedApp) -> String {
    if a.include_prerelease {
        format!("repos/{}/releases", a.repository)
    } else {
        a.repository.clone()
    }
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
    fn cached(&self, a: &ManagedApp) -> Result<Option<serde_json::Value>> {
        let Some((_, body)) = self.store.cached(&cache_key(a))? else {
            return Ok(None);
        };
        let value: serde_json::Value = serde_json::from_slice(&body)?;
        if a.include_prerelease {
            return Ok(value
                .as_array()
                .and_then(|items| items.iter().find(|item| item["draft"] == false))
                .cloned());
        }
        Ok(Some(value))
    }
    async fn row(
        &self,
        mut binding: ManagedApp,
        client: Option<&GitHubReleaseSource>,
    ) -> Result<Row> {
        let mut app = binding.as_app();
        app.updater_hints = scanner::hints(&app, &Default::default());
        let mut report = if let Some(client) = client {
            resolver::inspect_managed(&binding, app, client).await
        } else {
            let local = version::detect(&app).await;
            Report {
                app,
                local,
                repository: Some(binding.repository.clone()),
                latest: None,
                status: Status::Scanned,
                confidence: Confidence::High,
                matched_asset: None,
                evidence: vec![],
                error: None,
            }
        };
        let cached = self.cached(&binding)?;
        if client.is_none()
            && let Some(value) = &cached
        {
            let release: Release = serde_json::from_value(value.clone())?;
            let asset = updater::matched_asset(&binding, &release);
            report.apply(binding.repository.clone(), release, asset);
            if report.latest == binding.skipped_tag {
                report.status = Status::Skipped;
            }
        }
        if !binding.executable.is_file() {
            report.status = Status::Error;
            report.error = Some("找不到本机程序，请检查安装路径".into());
        }
        if let Some(local) = &report.local {
            binding.last_known_version = Some(local.normalized.clone());
        }
        let notes = cached.and_then(|v| v["body"].as_str().map(String::from));
        Ok(Row {
            last_failure: self.store.latest_failure(&binding.id)?,
            sources: binding.evidence.iter().map(|(s, _)| s.clone()).collect(),
            binding,
            report,
            notes,
        })
    }
    pub async fn list(&self) -> Result<Vec<Row>> {
        let mut rows = vec![];
        for a in self.store.apps()? {
            rows.push(self.row(a, None).await?)
        }
        Ok(rows)
    }
    pub async fn bootstrap(&self) -> Result<Bootstrap> {
        Ok(Bootstrap {
            apps: self.list().await?,
            settings: self.store.settings()?,
            ignored: self.store.ignored()?,
            token_saved: self.secrets.github_token()?.is_some(),
        })
    }
    pub async fn detail(&self, id: &str) -> Result<Details> {
        let row = self.row(self.get(id)?, None).await?;
        let history = self
            .store
            .history()?
            .into_iter()
            .filter(|h| h.app_id == id)
            .take(8)
            .collect();
        let rollback = updater::rollback::available(&self.store, &row.binding)?;
        Ok(Details {
            row,
            history,
            rollback,
        })
    }
    pub async fn check(&self, id: Option<String>) -> Result<Response<Row>> {
        updater::rollback::cleanup(&self.paths, &self.store, false)?;
        let client = self.github()?;
        let mut items = vec![];
        let targets = match id {
            Some(id) => vec![self.get(&id)?],
            None => self.store.apps()?,
        };
        for app in targets {
            let row = self.row(app, Some(&client)).await?;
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
        Ok(Response {
            items: self.integrate(reports)?,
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
            ensure!(app.verified, "请先核对软件的 GitHub 仓库");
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
        let mut results = Vec::with_capacity(targets.len());
        for target in targets {
            let wrap = |event| Progress {
                id: target.id.clone(),
                event,
            };
            let result = match &setup {
                Ok((client, engine)) => {
                    self.update_one(
                        &target,
                        |repo, pre| async move { client.release(&repo, pre).await },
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
        d.store.cache("owner/repo","tag",br#"{"tag_name":"v2.0.0","body":"**Release**","assets":[{"name":"MockApp-Windows.zip"}]}"#)?;
        let boot = d.bootstrap().await?;
        assert!(boot.token_saved);
        assert!(!serde_json::to_string(&boot)?.contains("test-secret-placeholder"));
        let row = &boot.apps[0];
        assert_eq!(row.report.status, Status::UpdateAvailable);
        assert_eq!(row.notes.as_deref(), Some("**Release**"));
        let mut edited = binding(false);
        edited.skipped_tag = Some("v2.0.0".into());
        d.save(Some(id.clone()), edited).await?;
        assert_eq!(d.detail(&id).await?.row.report.status, Status::Skipped);
        d.save(Some(id.clone()), binding(true)).await?;
        d.store.cache("repos/owner/repo/releases","pre",br#"[{"draft":true},{"draft":false,"tag_name":"v2.1.0-rc.1","body":"Preview","assets":[]}]"#)?;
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
            let mut r = d.row(app, None).await?.report;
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
        let raw = br#"{"tag_name":"v0.9.2","assets":[{"name":"Argus_0.9.2_x64-setup.exe"}]}"#;
        let fetch = |_: String, _: bool| async {
            Ok(Some(serde_json::from_slice::<Release>(raw).unwrap()))
        };
        let mut t = Target {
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
        d.store.cache(&app.repository, "v2", raw)?;
        let row = d.list().await?.pop().unwrap();
        assert!(row.last_failure.is_none());
        t.tag = row.report.latest.unwrap();
        assert!(matches!(
            d.update_one(&t, fetch, &engine, &|_| panic!("different asset"))
                .await?,
            UpdateProgressEvent::PlanChanged { .. }
        ));
        t.asset = row.report.matched_asset.unwrap();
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
