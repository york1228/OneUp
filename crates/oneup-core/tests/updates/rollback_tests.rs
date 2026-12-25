use super::*;
use rollback::{RollbackResult, available, cleanup, usage};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Setup<'a> {
    app: &'a ManagedApp,
    calls: AtomicUsize,
    blocked: Option<u32>,
    reinstall_exit: u32,
}

impl InstallerLauncher for Setup<'_> {
    fn uninstall_command(&self, a: &ManagedApp) -> Option<String> {
        let file = a.install_path.join("unins000.exe");
        file.is_file().then(|| format!("\"{}\"", file.display()))
    }
    fn launch(&self, p: &InstallerPlan) -> Result<u32> {
        let root = &self.app.install_path;
        let uninstaller = root.join("unins000.exe");
        assert!(p.elevated);
        let count = self.calls.fetch_add(1, Ordering::SeqCst);
        if count == 0 {
            // Initial OneUp update. Only now is the new uninstall hint available.
            fs::write(root.join("package.json"), br#"{"version":"2.0.0"}"#)?;
            fs::write(uninstaller, b"new uninstaller")?;
            return Ok(0);
        }
        if count == 2 {
            assert_eq!(p.path, uninstaller);
            fs::remove_file(&self.app.executable)?;
            fs::remove_file(uninstaller)?;
            return Ok(0);
        }
        assert_eq!(fs::read(&p.path)?, b"Inno Setup");
        assert_eq!(p.args, ["/ALLUSERS"]);
        if count == 1
            && let Some(code) = self.blocked
        {
            return Ok(code);
        }
        if self.reinstall_exit == 0 {
            fs::write(&self.app.executable, b"old install")?;
            fs::write(root.join("package.json"), br#"{"version":"1.0.0"}"#)?;
        }
        Ok(self.reinstall_exit)
    }
}

fn old_server(
    items: Vec<(&'static str, Option<String>)>,
) -> Result<(std::net::SocketAddr, std::thread::JoinHandle<()>)> {
    let server = TcpListener::bind("127.0.0.1:0")?;
    server.set_nonblocking(true)?;
    let addr = server.local_addr()?;
    let worker = std::thread::spawn(move || {
        for (path, body) in items {
            let start = std::time::Instant::now();
            let mut stream = loop {
                if let Ok((s, _)) = server.accept() {
                    break s;
                }
                assert!(start.elapsed().as_secs() < 10, "missing request: {path}");
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            stream.set_nonblocking(false).unwrap();
            let request = BufReader::new(&stream)
                .lines()
                .map_while(Result::ok)
                .take_while(|s| !s.is_empty())
                .collect::<Vec<_>>();
            assert_eq!(request[0], format!("GET {path} HTTP/1.1"));
            assert!(
                !request
                    .iter()
                    .any(|s| s.to_lowercase().contains("authorization:"))
            );
            let code = if body.is_some() {
                "200 OK"
            } else {
                "404 Not Found"
            };
            let body = body.unwrap_or_default();
            write!(
                stream,
                "HTTP/1.1 {code}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    Ok((addr, worker))
}

const TAG: &str = "/repos/org/demo/releases/tags/v1.0.0";
const OLD: &str = "/org/demo/releases/download/v1.0.0/demo-1.0.0-x64-setup.exe";
const ASSET: &str = "demo-2.0.0-x64-setup.exe";

fn old_metadata(asset: &str, hash: &str) -> String {
    serde_json::json!({"tag_name":"v1.0.0","assets":[{"name":asset,"digest":format!("sha256:{hash}")}]}).to_string()
}

#[tokio::test]
async fn installer_missing_variant_or_bad_digest_never_launches() -> Result<()> {
    let f = Fixture::new(SystemInstaller)?;
    let setup = Setup {
        app: &f.a,
        calls: AtomicUsize::new(0),
        blocked: None,
        reinstall_exit: 0,
    };
    f.run(vec![(ASSET, b"Inno Setup".to_vec())], &setup).await?;
    assert!(!f.directory().join("payload").exists());
    let generation = f.record()?.generation;
    for (responses, message) in [
        (
            vec![
                (TAG, None),
                ("/repos/org/demo/releases/tags/1.0.0", None),
                (
                    "/repos/org/demo/releases?per_page=100&page=1",
                    Some("[]".into()),
                ),
            ],
            "未在 GitHub 找到 v1.0.0 的对应安装包",
        ),
        (
            vec![(TAG, Some(old_metadata("demo-1.0.0-arm64-setup.exe", "bad")))],
            "未在 GitHub 找到",
        ),
        (
            vec![(TAG, Some(old_metadata("demo-1.0.0-x64-setup.exe", "bad")))],
            "摘要格式异常",
        ),
        (
            vec![
                (
                    TAG,
                    Some(old_metadata("demo-1.0.0-x64-setup.exe", &"0".repeat(64))),
                ),
                (OLD, Some("Inno Setup".into())),
            ],
            "校验失败",
        ),
    ] {
        let (addr, worker) = old_server(responses)?;
        let engine = Engine::new(&f.paths, &f.store, &setup)?.loopback(addr)?;
        let err = engine
            .rollback(&f.a, &generation, None, None, &|_| {})
            .await
            .unwrap_err();
        worker.join().unwrap();
        assert!(err.to_string().contains(message), "{err:#}");
        assert_eq!(setup.calls.load(Ordering::SeqCst), 1);
        assert!(f.a.executable.exists());
    }
    Ok(())
}

#[tokio::test]
async fn installer_direct_and_confirmed_fallback_keep_verified_package_on_cancel() -> Result<()> {
    for (blocked, exit) in [(None, 0), (Some(0), 0), (Some(1638), 1602), (Some(7), 42)] {
        let f = Fixture::new(SystemInstaller)?;
        let setup = Setup {
            app: &f.a,
            calls: AtomicUsize::new(0),
            blocked,
            reinstall_exit: exit,
        };
        f.run(vec![(ASSET, b"Inno Setup".to_vec())], &setup).await?;
        f.store.set_settings(&Settings {
            installer_mode: InstallerExecutionMode::Interactive,
            ..Default::default()
        })?;
        let generation = f.record()?.generation;
        let hash = format!("{:x}", Sha256::digest(b"Inno Setup"));
        let metadata = old_metadata("demo-1.0.0-x64-setup.exe", &hash);
        let (addr, worker) = old_server(if blocked.is_none() {
            vec![
                (TAG, None),
                ("/repos/org/demo/releases/tags/1.0.0", None),
                (
                    "/repos/org/demo/releases?per_page=100&page=1",
                    Some(format!("[{}]", metadata.replace("v1.0.0", "release-1.0.0"))),
                ),
                (
                    "/org/demo/releases/download/release-1.0.0/demo-1.0.0-x64-setup.exe",
                    Some("Inno Setup".into()),
                ),
            ]
        } else {
            vec![(TAG, Some(metadata)), (OLD, Some("Inno Setup".into()))]
        })?;
        let engine = Engine::new(&f.paths, &f.store, &setup)?.loopback(addr)?;
        f.events.lock().unwrap().clear();
        let result = engine
            .rollback(&f.a, &generation, None, None, &|e| {
                f.events.lock().unwrap().push(e)
            })
            .await?;
        worker.join().unwrap();
        assert!(f.events.lock().unwrap().iter().any(|e| matches!(
            e,
            UpdateProgressEvent::Downloading {
                downloaded_bytes: 10,
                ..
            }
        )));
        assert_eq!(setup.calls.load(Ordering::SeqCst), 2);
        if blocked.is_none() {
            let history = f.store.history()?;
            assert_eq!(history[0].outcome, Outcome::ManualRollback);
            assert_eq!(history[0].asset_name, "demo-1.0.0-x64-setup.exe");
            assert!(matches!(result, RollbackResult::Completed { .. }));
            assert_eq!(usage(&f.store)?.app_count, 0);
            continue;
        }
        let RollbackResult::ConfirmUninstall {
            installer,
            confirmation,
        } = result
        else {
            panic!("{result:?}")
        };
        assert_eq!(f.store.history()?[0].outcome, Outcome::Succeeded);
        assert!(installer.starts_with(f.paths.tmp.join(".oneup-cache/downloads")));
        assert_eq!(fs::read(&installer)?, b"Inno Setup");
        assert!(f.a.executable.exists());
        cache::clean(&f.paths, &f.store)?;
        fs::write(&installer, b"tampered")?;
        assert!(matches!(
            engine
                .rollback(&f.a, &generation, Some(&confirmation), None, &|_| {})
                .await?,
            RollbackResult::Interrupted { .. }
        ));
        assert_eq!(setup.calls.load(Ordering::SeqCst), 2);
        fs::write(&installer, b"Inno Setup")?;
        let result = engine
            .rollback(&f.a, &generation, Some(&confirmation), None, &|_| {})
            .await?;
        assert_eq!(setup.calls.load(Ordering::SeqCst), 4);
        if exit == 0 {
            assert!(matches!(result, RollbackResult::Completed { .. }));
            assert_eq!(f.store.history()?[0].outcome, Outcome::ManualRollback);
            assert!(!installer.exists());
            assert_eq!(usage(&f.store)?.app_count, 0);
        } else {
            let RollbackResult::Interrupted {
                installer: path, ..
            } = result
            else {
                panic!("expected interruption")
            };
            assert_eq!(path, installer);
            assert_eq!(
                rollback::installer_dir(&f.store, &f.a.id)?,
                installer.parent().unwrap()
            );
            assert_eq!(fs::read(&installer)?, b"Inno Setup");
            assert!(!f.a.executable.exists());
        }
    }
    Ok(())
}

impl Fixture {
    fn record(&self) -> Result<rollback::Info> {
        Ok(available(&self.store, &self.store.apps()?[0])?.expect("expected a ready backup"))
    }
    fn directory(&self) -> PathBuf {
        self.paths
            .tmp
            .join(".oneup-cache/rollback")
            .join(&self.a.id)
    }
    fn payload(&self) -> Result<PathBuf> {
        Ok(self
            .directory()
            .join("payload")
            .join(self.record()?.generation))
    }
    async fn undo(&self) -> Result<RollbackResult> {
        Engine::new(&self.paths, &self.store, &Never)?
            .rollback(&self.a, &self.record()?.generation, None, None, &|_| {})
            .await
    }
}

fn portable_zip(version: &str) -> Vec<u8> {
    zip(&[
        ("demo.exe", version.as_bytes()),
        (
            "package.json",
            format!(r#"{{"version":"{version}"}}"#).as_bytes(),
        ),
        ("lib/main.dll", b"new lib"),
        ("added.dll", b"added"),
        ("portable.ini", b"ignore"),
        ("Config/state", b"ignore"),
        ("data/db", b"ignore"),
        ("logs/out", b"ignore"),
        ("custom/user.db", b"ignore"),
    ])
}

#[tokio::test]
async fn rollback_is_the_latest_activity_after_reopening_store() -> Result<()> {
    let f = Fixture::new(Portable)?;
    f.run(vec![(PORTABLE, portable_zip("2.0.0"))], &Never)
        .await?;
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs() as i64;
    f.undo().await?;
    let history = StateStore::open(&f.paths)?.history()?;
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].outcome, Outcome::ManualRollback);
    assert_eq!(history[0].app_id, f.a.id);
    assert!(history[0].finished_at >= before);
    assert_eq!(history[1].outcome, Outcome::Succeeded);
    Ok(())
}

#[tokio::test]
async fn cli_undo_hash_real_version_and_one_use() -> Result<()> {
    let f = Fixture::new(SingleBinaryCli)?;
    let old = compile_binary("1.0.0");
    fs::write(&f.a.executable, &old)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&f.a.executable, fs::Permissions::from_mode(0o755))?;
    }
    f.run(vec![("demo.exe", binary().to_vec())], &Never).await?;
    let id = f.record()?.generation;
    let payload = f.payload()?.join("demo.exe");
    assert_eq!(fs::read(&payload)?, old);
    fs::write(&payload, b"changed")?;
    assert!(f.undo().await.unwrap_err().to_string().contains("校验失败"));
    assert_eq!(fs::read(&f.a.executable)?, binary());
    fs::write(&payload, old)?;
    #[cfg(windows)]
    {
        let mut busy = Command::new(&f.a.executable).arg("--hold").spawn()?;
        let blocked = f.undo().await;
        busy.kill()?;
        busy.wait()?;
        assert!(blocked.unwrap_err().to_string().contains("关闭"));
    }
    assert!(matches!(f.undo().await?, RollbackResult::Completed { .. }));
    assert_eq!(f.store.history()?[0].outcome, Outcome::ManualRollback);
    let result = Command::new(&f.a.executable).arg("--version").output()?;
    assert_eq!(String::from_utf8(result.stdout)?.trim(), "demo 1.0.0");
    assert!(!f.directory().exists());
    assert_eq!(usage(&f.store)?.app_count, 0);
    assert!(
        Engine::new(&f.paths, &f.store, &Never)?
            .rollback(&f.a, &id, None, None, &|_| {})
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
async fn cli_failed_verification_restores_guard_and_keeps_record() -> Result<()> {
    let f = Fixture::new(SingleBinaryCli)?;
    // The original fixture bytes cannot satisfy --version.
    f.run(vec![("demo.exe", binary().to_vec())], &Never).await?;
    let id = f.record()?.generation;
    assert!(f.undo().await.unwrap_err().to_string().contains("已恢复"));
    assert_eq!(fs::read(&f.a.executable)?, binary());
    assert_eq!(f.record()?.generation, id);
    fs::remove_file(f.payload()?.join("demo.exe"))?;
    assert!(available(&f.store, &f.store.apps()?[0])?.is_none());
    Ok(())
}

#[tokio::test]
async fn portable_undo_protects_data_guard_and_newer_release() -> Result<()> {
    let f = Fixture::new(Portable)?;
    let root = &f.a.install_path;
    let protected = [
        "portable.ini",
        "Config/state",
        "data/db",
        "logs/out",
        "custom/user.db",
    ];
    for path in protected.into_iter().chain(["lib/main.dll"]) {
        fs::create_dir_all(root.join(path).parent().unwrap())?;
        fs::write(root.join(path), b"before")?;
    }
    f.run(vec![(PORTABLE, portable_zip("2.0.0"))], &Never)
        .await?;
    let payload = f.payload()?;
    for path in protected {
        assert!(!payload.join(path).exists());
        assert_eq!(fs::read(root.join(path))?, b"before");
        fs::write(root.join(path), b"edited after update")?;
    }
    fs::write(root.join("new document.txt"), b"mine")?;
    let id = f.record()?.generation;
    let result = Engine::new(&f.paths, &f.store, &Never)?
        .rollback(&f.a, &id, None, None, &|e| {
            if matches!(e, UpdateProgressEvent::VerifyingInstall) {
                fs::write(root.join("package.json"), b"invalid").unwrap();
            }
        })
        .await;
    assert!(result.unwrap_err().to_string().contains("已恢复"));
    assert_eq!(fs::read(&f.a.executable)?, b"2.0.0");
    assert_eq!(fs::read(root.join("lib/main.dll"))?, b"new lib");
    assert_eq!(fs::read(root.join("added.dll"))?, b"added");
    let cache = rusqlite::Connection::open(&f.paths.database)?;
    cache.execute(
        "INSERT INTO etag_cache VALUES('public:repos/org/demo/releases/latest','tag',?,unixepoch())",
        [br#"{"tag_name":"v2.0.0","assets":[{"name":"demo-windows-portable.zip"}]}"#.as_slice()],
    )?;
    assert!(matches!(f.undo().await?, RollbackResult::Completed { .. }));
    assert_eq!(fs::read(&f.a.executable)?, b"original");
    assert_eq!(fs::read(root.join("lib/main.dll"))?, b"before");
    assert!(!root.join("added.dll").exists());
    assert_eq!(fs::read(root.join("new document.txt"))?, b"mine");
    for path in protected {
        assert_eq!(fs::read(root.join(path))?, b"edited after update");
    }
    let desktop = oneup_core::desktop::Desktop::new(
        f.paths.clone(),
        std::sync::Arc::new(MemorySecrets::default()),
    )?;
    let detail = desktop.detail(&f.a.id).await?;
    assert!(detail.rollback.is_none());
    assert_eq!(detail.history[0].outcome, Outcome::ManualRollback);
    assert_eq!(detail.history[0].from_version.as_deref(), Some("v2.0.0"));
    assert_eq!(detail.history[0].to_version, "1.0.0");
    assert_eq!(detail.history[1].outcome, Outcome::Succeeded);
    assert!(detail.row.last_failure.is_none());
    assert_eq!(
        detail.row.report.status,
        oneup_core::resolver::Status::UpdateAvailable
    );
    assert_eq!(detail.row.report.local.unwrap().normalized, "1.0.0");
    assert_eq!(detail.row.binding.skipped_tag, None);
    Ok(())
}

#[tokio::test]
async fn migration_rolling_replacement_and_failed_update_preserve_previous() -> Result<()> {
    let f = Fixture::new(Portable)?;
    let db = rusqlite::Connection::open(&f.paths.database)?;
    db.execute_batch("DROP TABLE rollback_records")?;
    let reopened = StateStore::open(&f.paths)?;
    assert_eq!(usage(&reopened)?.app_count, 0);
    f.run(vec![(PORTABLE, portable_zip("2.0.0"))], &Never)
        .await?;
    let old = f.payload()?;
    assert!(
        f.run_version("v3.0.0", vec![(PORTABLE, portable_zip("2.5.0"))], &Never)
            .await
            .is_err()
    );
    assert_eq!(f.payload()?, old);
    assert_eq!(fs::read(old.join("demo.exe"))?, b"original");
    f.run_version("v3.0.0", vec![(PORTABLE, portable_zip("3.0.0"))], &Never)
        .await?;
    assert!(!old.exists());
    assert_eq!(f.record()?.from_version, "2.0.0");
    assert_eq!(usage(&reopened)?.app_count, 1);
    assert_eq!(fs::read_dir(f.directory().join("payload"))?.count(), 1);
    assert!(f.directory().join("manifest.json").is_file());
    let stats = usage(&f.store)?;
    assert!(stats.size_bytes > fs::metadata(f.directory().join("manifest.json"))?.len());
    db.execute(
        "UPDATE rollback_records SET created_at=unixepoch()-13*86400",
        [],
    )?;
    sweep(&f.paths, &f.store)?;
    assert!(f.directory().is_dir());
    db.execute(
        "UPDATE rollback_records SET created_at=unixepoch()-14*86400",
        [],
    )?;
    sweep(&f.paths, &f.store)?;
    assert_eq!(usage(&f.store)?.app_count, 0);
    assert!(!f.directory().exists());
    Ok(())
}

#[tokio::test]
async fn custom_root_survives_cache_change_and_clears_independently() -> Result<()> {
    let f = Fixture::new(Portable)?;
    let path = f._dir.path().join("downloads");
    cache::save(
        &f.paths,
        &f.store,
        Some(path.to_string_lossy().into_owned()),
        true,
    )?;
    f.run(vec![(PORTABLE, portable_zip("2.0.0"))], &Never)
        .await?;
    let rollback = path.join(".oneup-cache/rollback").join(&f.a.id);
    assert!(rollback.is_dir());
    fs::write(path.join("notes.txt"), b"mine")?;
    cache::clean(&f.paths, &f.store)?;
    cache::save(&f.paths, &f.store, None, true)?;
    assert_eq!(f.record()?.from_version, "1.0.0");
    cleanup(&f.paths, &f.store, true)?;
    assert_eq!(usage(&f.store)?.size_bytes, 0);
    assert_eq!(usage(&f.store)?.app_count, 0);
    assert!(!rollback.exists());
    assert_eq!(fs::read(path.join("notes.txt"))?, b"mine");
    assert!(f.a.executable.exists());
    Ok(())
}
