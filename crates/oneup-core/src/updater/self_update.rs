use super::*;
use crate::desktop::Desktop;
use semver::Version;

const REPO: &str = "york1228/OneUp";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const SUMS: &str = "SHA256SUMS.txt";

#[derive(Serialize)]
pub struct SelfUpdate {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_notes: String,
    pub release_url: String,
    pub asset_name: Option<String>,
    pub download_url: Option<String>,
    pub checksum_url: Option<String>,
    #[serde(skip)]
    digest: Option<String>,
}

fn describe_release(release: Release, notes: String) -> Result<SelfUpdate> {
    let tag = release.tag_name.clone();
    let latest = Version::parse(tag.strip_prefix('v').unwrap_or(&tag))?;
    let name = format!("OneUp_{latest}_x64-setup.exe");
    let has = |name: &str| release.assets.iter().filter(|a| a.name == name).count() == 1;
    let base = format!("https://github.com/{REPO}/releases");
    let url = |name: &str| has(name).then(|| format!("{base}/download/{tag}/{name}"));
    Ok(SelfUpdate {
        digest: if has(&name) {
            download::digest(&release, &name)?
        } else {
            None
        },
        current_version: CURRENT.into(),
        latest_version: latest.to_string(),
        update_available: latest.cmp_precedence(&Version::parse(CURRENT)?).is_gt(),
        release_notes: notes,
        release_url: format!("{base}/tag/{tag}"),
        download_url: url(&name),
        checksum_url: url(SUMS),
        asset_name: has(&name).then_some(name),
    })
}

#[cfg(test)]
fn describe(raw: serde_json::Value) -> Result<SelfUpdate> {
    let notes = raw["body"].as_str().unwrap_or_default().to_owned();
    let release: Release = serde_json::from_value(raw)?;
    describe_release(release, notes)
}

impl Desktop {
    pub async fn check_self_update(&self) -> Result<SelfUpdate> {
        let client = self.github()?;
        self.check_self_update_with(&client).await
    }

    pub(crate) async fn check_self_update_with(
        &self,
        client: &crate::source::GitHubReleaseSource,
    ) -> Result<SelfUpdate> {
        let (release, notes) = client
            .latest_self_release(REPO)
            .await
            .map_err(anyhow::Error::msg)?
            .context("暂时没有可用的正式版")?;
        describe_release(release, notes)
    }

    // Re-read the trusted release. The WebView can only identify the version it showed.
    pub async fn self_installer(&self, version: &str) -> Result<PathBuf> {
        let info = self.check_self_update().await?;
        ensure!(
            info.update_available && info.latest_version == version,
            "版本已变化，请重新检查"
        );
        ensure!(
            info.checksum_url.is_some(),
            "缺少 SHA256SUMS.txt，已取消升级"
        );
        let name = info.asset_name.context("未找到 Windows 安装包")?;
        let exe = std::env::current_exe()?;
        let app = ManagedApp::new(
            "OneUp".into(),
            exe.clone(),
            InstallMode::UserInstaller,
            REPO.into(),
        )?;
        let plan = UpdatePlan {
            app_id: app.id.clone(),
            mode: app.mode,
            target: exe,
            asset: name.clone(),
            from_version: Some(CURRENT.into()),
            to_version: info.release_url.rsplit('/').next().unwrap().into(),
            elevated: false,
            checksum_digest: None,
            checksum_asset: Some(SUMS.into()),
            checksum_candidates: vec![(SUMS.into(), None)],
            digest: info.digest,
        };
        let engine = Engine::new(&self.paths, &self.store, &NativeLauncher)?;
        let _guard = lock(&self.paths)?;
        let root = cache::open_dir(&self.paths, &self.store)?;
        let job = tempfile::Builder::new()
            .prefix(&format!("job-{}", Uuid::new_v4()))
            .rand_bytes(0)
            .tempdir_in(root)?;
        let (path, status) = engine.download(&app, &plan, job.path(), &|_| {}).await?;
        ensure!(
            matches!(status, ChecksumStatus::Verified(_)),
            "安装包未通过校验"
        );
        let target = job.path().join(name);
        fs::rename(path, &target)?;
        let _ = job.keep();
        Ok(target)
    }
}
#[test]
fn self_release_versions_and_assets() {
    for (v, newer) in [("0.1.2", false), (CURRENT, false), ("1.10.0", true)] {
        let name = format!("OneUp_{v}_x64-setup.exe");
        let info=describe(serde_json::json!({"tag_name":format!("v{v}"),"assets":[{"name":name},{"name":SUMS}],"body":"notes"})).unwrap();
        assert_eq!(info.update_available, newer);
        assert_eq!(info.asset_name.unwrap(), name);
        assert!(info.checksum_url.unwrap().ends_with(SUMS));
    }
}
