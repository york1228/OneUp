use super::*;
use crate::storage::InstallerExecutionMode;
use serde_json::Value;

fn same_version(item: &Value, version: &str) -> bool {
    let Some(tag) = item["tag_name"].as_str() else {
        return false;
    };
    let tag = tag.strip_prefix("release-").unwrap_or(tag);
    item["draft"] != true && normalize(version).is_some_and(|v| normalize(tag) == Some(v))
}

fn old_plan(a: &ManagedApp, r: &RollbackRecord, raw: Value) -> Result<UpdatePlan> {
    let missing = || format!("未在 GitHub 找到 v{} 的对应安装包", r.from_version);
    ensure!(same_version(&raw, &r.from_version), missing());
    let release: Release = serde_json::from_value(raw).with_context(missing)?;
    // A resolver preference is not a lock. Keep every variant token, even when
    // the only remaining installer on the old release is for another platform.
    let from = &r.from_version;
    let to = r.to_version.trim_start_matches(['v', 'V']);
    let expected = r.asset.replace(to, from);
    let mut locked = a.clone();
    locked.asset_rule = r.asset_rule.clone();
    locked.asset_pattern = Some(
        r.asset_pattern
            .as_ref()
            .map(|pattern| pattern.replace(to, from))
            .unwrap_or_else(|| glob::Pattern::escape(&expected)),
    );
    let mut candidates = release.clone();
    candidates
        .assets
        .retain(|asset| asset.name.eq_ignore_ascii_case(&expected));
    let asset = matched_asset(&locked, &candidates).with_context(missing)?;
    ensure!(
        [".exe", ".msi"]
            .iter()
            .any(|ext| asset.to_lowercase().ends_with(ext)),
        missing()
    );
    let digest = download::digest(&release, &asset)?;
    let checksum_candidates = download::candidates(&release, &asset)?;
    let checksum_asset = (checksum_candidates.len() == 1).then(|| checksum_candidates[0].0.clone());
    Ok(UpdatePlan {
        app_id: a.id.clone(),
        mode: a.mode,
        target: a.executable.clone(),
        from_version: Some(r.to_version.clone()),
        to_version: release.tag_name,
        elevated: a.mode == InstallMode::SystemInstaller,
        asset,
        checksum_digest: None,
        checksum_asset,
        checksum_candidates,
        digest,
    })
}

fn uninstall_plan(a: &ManagedApp, command: &str) -> Result<InstallerPlan> {
    let invalid = "无法安全识别卸载程序，请在 Windows 设置中手动卸载";
    // Never pass a registry command to a shell or replay arbitrary switches.
    let command = command.trim();
    let (exe, tail) = if let Some(quoted) = command.strip_prefix('"') {
        quoted.split_once('"').context(invalid)?
    } else {
        let end = command.to_ascii_lowercase().find(".exe").context(invalid)? + 4;
        command.split_at(end)
    };
    let path = PathBuf::from(exe);
    let name = path
        .file_name()
        .and_then(|p| p.to_str())
        .context(invalid)?
        .to_ascii_lowercase();
    let elevated = a.mode == InstallMode::SystemInstaller;
    if name == "msiexec.exe" {
        let args = tail.trim().to_ascii_lowercase();
        let guid = args
            .strip_prefix("/i")
            .or_else(|| args.strip_prefix("/x"))
            .context(invalid)?
            .trim()
            .trim_matches('"');
        let id = Uuid::parse_str(guid).context(invalid)?;
        return Ok(InstallerPlan {
            path: installer::msiexec()?,
            flavor: InstallerFlavor::Msi,
            args: vec!["/x".into(), format!("{{{id}}}"), "/norestart".into()],
            elevated,
        });
    }
    ensure!(
        name.starts_with("unins")
            && name.ends_with(".exe")
            && path.parent().is_some_and(|p| p
                .as_os_str()
                .eq_ignore_ascii_case(a.install_path.as_os_str()))
            && cache::directory(&a.install_path, false)?
            && files::regular(&path)?
            && path.is_file(),
        invalid
    );
    files::safe_name(Path::new(&name))?;
    let scope = if elevated {
        "/ALLUSERS"
    } else {
        "/CURRENTUSER"
    };
    let args = tail
        .split_whitespace()
        .filter(|s| s.eq_ignore_ascii_case(scope))
        .map(str::to_owned)
        .collect();
    Ok(InstallerPlan {
        path,
        flavor: InstallerFlavor::Standard,
        args,
        elevated,
    })
}

impl Engine<'_> {
    async fn release_query(
        &self,
        github: Option<&GitHubReleaseSource>,
        path: String,
    ) -> Result<Option<Value>> {
        if let Some(client) = github {
            return client
                .get(path)
                .await
                .map_err(anyhow::Error::msg)
                .context("暂时无法连接 GitHub，请检查网络后重试");
        }
        // Only Engine::loopback can set this origin. No token or cookies.
        ensure!(self.base.scheme() == "http", "无法连接 GitHub");
        let response = self.client.get(self.base.join(&path)?).send().await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        Ok(Some(response.error_for_status()?.json().await?))
    }

    async fn old_release(
        &self,
        r: &RollbackRecord,
        github: Option<&GitHubReleaseSource>,
    ) -> Result<Value> {
        let base = format!("repos/{}/releases", r.repository);
        for tag in [&r.tag_hint, &r.from_version] {
            if let Some(item) = self
                .release_query(github, format!("{base}/tags/{tag}"))
                .await?
                && same_version(&item, &r.from_version)
            {
                return Ok(item);
            }
        }
        for page in 1_u32.. {
            let items = self
                .release_query(github, format!("{base}?per_page=100&page={page}"))
                .await?;
            let Some(items) = items.as_ref().and_then(Value::as_array) else {
                break;
            };
            if let Some(item) = items.iter().find(|i| same_version(i, &r.from_version)) {
                return Ok(item.clone());
            }
            if items.len() < 100 {
                break;
            }
        }
        bail!("未在 GitHub 找到 v{} 的对应安装包", r.from_version)
    }

    async fn prepare(
        &self,
        a: &ManagedApp,
        r: &RollbackRecord,
        github: Option<&GitHubReleaseSource>,
        emit: &Progress<'_>,
    ) -> Result<Prepared> {
        let raw = self.old_release(r, github).await?;
        let plan = old_plan(a, r, raw)?;
        let downloads = cache::root(self.paths, &self.store.settings()?)?.join("downloads");
        cache::directory(&downloads, true)?;
        let dir = tempfile::Builder::new()
            .prefix("rollback-")
            .tempdir_in(&downloads)?;
        let (path, status) = self
            .download(a, &plan, dir.path(), emit)
            .await
            .map_err(|e| {
                if e.downcast_ref::<reqwest::Error>()
                    .and_then(reqwest::Error::status)
                    == Some(reqwest::StatusCode::NOT_FOUND)
                {
                    anyhow::anyhow!("未在 GitHub 找到 v{} 的对应安装包", r.from_version)
                } else {
                    e.context("旧版安装包下载或校验失败，未更改程序")
                }
            })?;
        let hash = sha256(&path)?;
        ensure!(
            matches!(status,ChecksumStatus::Verified(expected) if expected == hash),
            "旧版安装包校验失败，未更改程序"
        );
        let prepared = Prepared {
            path,
            sha256: hash,
            asset: plan.asset,
            confirmation: Uuid::new_v4().to_string(),
        };
        self.store.save_prepared(&a.id, &prepared)?;
        let _ = dir.keep();
        Ok(prepared)
    }

    async fn uninstall(
        &self,
        a: &ManagedApp,
        r: &RollbackRecord,
        emit: &Progress<'_>,
    ) -> Result<()> {
        let hint = r
            .uninstall
            .as_ref()
            .context("没有找到卸载程序，请在 Windows 设置中手动卸载")?;
        ensure!(
            self.launcher.uninstall_command(a).as_ref() == Some(hint),
            "卸载信息已改变，未继续卸载"
        );
        let plan = uninstall_plan(a, hint)?;
        emit(Event::StoppingProcess { pids: vec![] });
        let code = self.launcher.launch(&plan).context("未能启动卸载程序")?;
        ensure!(code == 0, "卸载已取消或未完成");
        // NSIS may detach its temporary uninstaller before the UI has closed.
        let start = tokio::time::Instant::now();
        loop {
            if !a.executable.try_exists()? && self.launcher.uninstall_command(a).is_none() {
                return Ok(());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(120),
                "尚未完成卸载，请检查软件是否仍在运行"
            );
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    pub(super) async fn rollback_installer(
        &self,
        a: &ManagedApp,
        r: &RollbackRecord,
        confirmation: Option<&str>,
        github: Option<&GitHubReleaseSource>,
        emit: &Progress<'_>,
    ) -> Result<RollbackResult> {
        let started_at = now();
        let prepared = match self.store.prepared(&a.id)? {
            Some(p) if confirmation.is_some() || p.path.is_file() => p,
            _ => {
                ensure!(confirmation.is_none(), "确认已失效，请重新回退");
                self.prepare(a, r, github, emit).await?
            }
        };
        let installer = prepared.path.clone();
        let attempt = async {
            if let Some(token) = confirmation {
                ensure!(token == prepared.confirmation, "确认已失效，请重新回退");
            }
            let folder = installer.parent().context("安装包目录无效")?;
            ensure!(
                folder
                    .parent()
                    .is_some_and(|p| p.ends_with(".oneup-cache/downloads"))
                    && cache::directory(folder, false)?
                    && files::regular(&installer)?,
                "找不到之前下载的旧版安装包"
            );
            // Hold a read-only Windows handle across both launches. Recheck the
            // persisted hash even if this request immediately follows download.
            let mut options = File::options();
            options.read(true);
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.share_mode(1);
            }
            let _guard = options.open(&installer).context("无法打开旧版安装包")?;
            ensure!(
                sha256(&installer)? == prepared.sha256,
                "旧版安装包已改变，请勿运行"
            );
            let execution = self.store.settings()?.installer_mode;
            let mut plan = InstallerPlan::detect(&installer, &prepared.asset, r.mode, execution)?;
            let scope = if plan.elevated {
                "/ALLUSERS"
            } else {
                "/CURRENTUSER"
            };
            if plan.flavor == InstallerFlavor::Nsis
                || (plan.flavor == InstallerFlavor::Inno
                    && execution == InstallerExecutionMode::Interactive)
            {
                plan.args.push(scope.into());
            }
            verify_version(a, &r.to_version)
                .await
                .context("当前版本已改变或无法确认，请重新检查更新")?;
            if confirmation.is_some() {
                self.uninstall(a, r, emit).await?;
                ensure!(
                    sha256(&installer)? == prepared.sha256,
                    "旧版安装包已改变，请勿运行"
                );
            }
            emit(Event::Installing);
            let code = self
                .launcher
                .launch(&plan)
                .context("旧版安装已取消或无法启动")?;
            emit(Event::VerifyingInstall);
            let success = code == 0 || (plan.flavor == InstallerFlavor::Msi && code == 3010);
            ensure!(!matches!(code, 1602 | 1223), "已取消安装");
            if confirmation.is_none()
                && (!success || verify_version(a, &r.to_version).await.is_ok())
            {
                return Ok(RollbackResult::ConfirmUninstall {
                    installer: installer.clone(),
                    confirmation: prepared.confirmation.clone(),
                });
            }
            ensure!(success, "旧版安装未完成，请手动运行已保存的安装包");
            let actual = verify_version(a, &r.from_version)
                .await
                .context("未能确认已装回旧版，请检查安装结果")?;
            emit(Event::CleaningUp);
            r.complete(self.store, &actual, started_at, Some(&prepared.asset))?;
            drop(_guard);
            let _ = fs::remove_file(&installer);
            let _ = fs::remove_dir(folder);
            Ok::<_, anyhow::Error>(RollbackResult::Completed { version: actual })
        }
        .await;
        Ok(attempt.unwrap_or_else(|e| RollbackResult::Interrupted {
            installer,
            reason: e.to_string(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn accepts_only_the_registered_product_or_local_interactive_uninstaller() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let app = ManagedApp::new(
            "Example".into(),
            tmp.path().join("Example.exe"),
            InstallMode::UserInstaller,
            "org/example".into(),
        )?;
        let uninstaller = tmp.path().join("uninstall.exe");
        fs::write(&uninstaller, b"test")?;
        let plan = uninstall_plan(
            &app,
            &format!(
                "\"{}\" /CURRENTUSER /S /DELETEUSERDATA",
                uninstaller.display()
            ),
        )?;
        assert_eq!(plan.args, ["/CURRENTUSER"]);
        assert_eq!(plan.path, uninstaller);
        assert!(!plan.elevated);
        let id = Uuid::new_v4();
        let msi = uninstall_plan(&app, &format!("MsiExec.exe /I{{{id}}}"))?;
        assert_eq!(msi.flavor, InstallerFlavor::Msi);
        assert_eq!(
            msi.args,
            ["/x".to_owned(), format!("{{{id}}}"), "/norestart".into()]
        );
        assert!(uninstall_plan(&app, "cmd.exe /c something").is_err());
        assert!(uninstall_plan(&app, "msiexec.exe /x missing").is_err());
        assert!(uninstall_plan(&app, "uninstall.exe /S").is_err());
        assert!(uninstall_plan(&app, &format!("msiexec.exe /x{{{id}}} /qn")).is_err());
        Ok(())
    }

    #[test]
    fn completed_rollback_records_the_restored_package_only_once() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = StateStore::open(&AppPaths::new(tmp.path()))?;
        let mut app = ManagedApp::new(
            "Demo".into(),
            tmp.path().join("Demo.exe"),
            InstallMode::SystemInstaller,
            "org/demo".into(),
        )?;
        app.last_known_version = Some("1.0.0".into());
        let update = serde_json::from_value(json!({
            "tag_name":"v2.0.0","assets":[{"name":"demo-2.0.0-x64-setup.msi"}]
        }))?;
        let record = RollbackRecord::pending(
            &app,
            &plan(&app, &update)?,
            &tmp.path().join("job/package.msi"),
        )?;
        app.last_known_version = Some("2.0.0".into());
        store.save(&app)?;
        store.publish_rollback(&record)?;
        let complete = || record.complete(&store, "1.0.0", now(), Some("demo-1.0.0-x64-setup.msi"));
        complete()?;
        assert!(complete().is_err());
        let history = store.history()?;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].outcome, Outcome::ManualRollback);
        assert_eq!(history[0].from_version.as_deref(), Some("v2.0.0"));
        assert_eq!(history[0].to_version, "1.0.0");
        assert_eq!(history[0].asset_name, "demo-1.0.0-x64-setup.msi");
        assert!(store.latest_failure(&app.id)?.is_none());
        Ok(())
    }

    #[test]
    fn list_tag_must_match_and_original_variant_survives_binding_edits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let mut app = ManagedApp::new(
            "Demo".into(),
            tmp.path().join("Demo.exe"),
            InstallMode::SystemInstaller,
            "org/demo".into(),
        )?;
        app.last_known_version = Some("1.0.0".into());
        app.asset_pattern = Some("demo-*-setup.msi".into());
        let update = serde_json::from_value(json!({
            "tag_name":"v2.0.0","assets":[{"name":"demo-2.0.0-x64-setup.msi"}]
        }))?;
        let record = RollbackRecord::pending(
            &app,
            &plan(&app, &update)?,
            &tmp.path().join("job/package.msi"),
        )?;
        app.asset_pattern = Some("*arm64-setup.msi".into());
        let mut old = json!({"tag_name":"release-1.0.0","assets":[
            {"name":"demo-1.0.0-arm64-setup.msi"},{"name":"demo-1.0.0-x64-setup.msi"},
            {"name":"demo-1.0.0-x64-setup.msi.sha256"}
        ]});
        let selected = old_plan(&app, &record, old.clone())?;
        assert_eq!(selected.asset, "demo-1.0.0-x64-setup.msi");
        assert_eq!(
            selected.checksum_asset.as_deref(),
            Some("demo-1.0.0-x64-setup.msi.sha256")
        );
        old["draft"] = json!(true);
        assert!(old_plan(&app, &record, old.clone()).is_err());
        old["draft"] = json!(false);
        old["tag_name"] = json!("v1.0.1");
        assert!(old_plan(&app, &record, old).is_err());
        Ok(())
    }
}
