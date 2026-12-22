use oneup_core::{InstallMode, storage::*, updater::sweep};
use std::fs;

#[test]
fn state_crud_roundtrip_and_secret_isolation() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = AppPaths::new(dir.path());
    let store = StateStore::open(&paths)?;
    assert!(paths.logs.is_dir() && paths.tmp.is_dir() && paths.database.is_file());
    let secrets = MemorySecrets::default();
    secrets.set_github_token("fixture-value")?;
    assert_eq!(secrets.github_token()?.as_deref(), Some("fixture-value"));
    let mut app = ManagedApp::new(
        "Demo".into(),
        dir.path().join("demo.exe"),
        InstallMode::SingleBinaryCli,
        "owner/demo".into(),
    )?;
    app.asset_rule = Some(AssetRule {
        architecture: "x64".into(),
        required: vec!["win".into()],
        excluded: vec!["oss".into()],
        extension: "zip".into(),
    });
    app.evidence
        .push(("private".into(), "fixture-value".into()));
    store.save(&app)?;
    app.skipped_tag = Some("v2.0.0".into());
    store.save(&app)?;
    let path = app.executable.to_str().unwrap();
    store.ignore_app(path)?;
    assert!(store.apps()?.is_empty());
    store.set_ignored(path, false)?;
    assert_eq!(store.apps()?[0].id, app.id);
    store.set_ignored("Unknown", true)?;
    let mut settings = Settings {
        scan_roots: vec![dir.path().into()],
        exclude_patterns: vec!["*.old".into()],
        proxy: ProxyMode::Direct,
        installer_mode: InstallerExecutionMode::Interactive,
        ..Default::default()
    };
    store.set_settings(&settings)?;
    settings.proxy = ProxyMode::Custom("http://user:fixture-value@localhost".into());
    assert!(store.set_settings(&settings).is_err());
    drop(store);
    let store = StateStore::open(&paths)?;
    assert_eq!(store.apps()?[0].evidence, app.evidence);
    let exported = store.export()?;
    assert!(!exported.contains("fixture-value") && !exported.contains("github_token"));
    let other = StateStore::open(&AppPaths::new(dir.path().join("other")))?;
    other.import(&exported)?;
    assert_eq!(exported, other.export()?);
    assert_eq!(
        other.apps()?[0].asset_rule.as_ref().unwrap().excluded,
        ["oss"]
    );
    assert_eq!(
        other.settings()?.installer_mode,
        InstallerExecutionMode::Interactive
    );
    assert_eq!(other.ignored()?, ["Unknown"]);
    assert!(
        other
            .import(&exported.replace("\"settings\":", "\"token\":\"secret\",\"settings\":"))
            .is_err()
    );
    other.set_ignored("Unknown", false)?;
    assert!(other.ignored()?.is_empty());
    assert!(other.remove(&app.id)?);
    assert!(other.apps()?.is_empty());
    secrets.delete_github_token()?;
    assert!(secrets.github_token()?.is_none());
    Ok(())
}

#[test]
fn sweep_only_generated_jobs() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = AppPaths::new(dir.path());
    let store = StateStore::open(&paths)?;
    let root = paths.tmp.join(".oneup-cache");
    fs::create_dir(&root)?;
    let orphan = root.join(format!("job-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&orphan)?;
    fs::write(orphan.join("package"), b"partial")?;
    fs::create_dir(paths.tmp.join("job-not-ours"))?;
    assert_eq!(sweep(&paths, &store)?, 1);
    assert!(!orphan.exists() && paths.tmp.join("job-not-ours").exists());
    Ok(())
}

#[test]
fn v010_database_and_exports_keep_existing_confirmations() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = AppPaths::new(dir.path());
    fs::create_dir_all(paths.database.parent().unwrap())?;
    let db = rusqlite::Connection::open(&paths.database)?;
    db.execute_batch("CREATE TABLE managed_apps (
        id TEXT PRIMARY KEY, name TEXT NOT NULL, repo_owner TEXT NOT NULL, repo_name TEXT NOT NULL,
        install_mode TEXT NOT NULL, install_path TEXT NOT NULL, executable_path TEXT NOT NULL COLLATE NOCASE UNIQUE,
        asset_pattern TEXT, variant_rule TEXT, include_prerelease INTEGER NOT NULL,
        skipped_version TEXT, preserve_patterns TEXT NOT NULL, last_known_version TEXT,
        confidence TEXT, evidence_json TEXT, created_at INTEGER DEFAULT (unixepoch()), updated_at INTEGER DEFAULT (unixepoch()));
        CREATE TABLE app_settings(id INTEGER PRIMARY KEY,value TEXT NOT NULL);")?;
    db.execute("INSERT INTO managed_apps VALUES('legacy','Demo','org','demo','Portable',?,?,NULL,'null',0,NULL,'[]','1.0.0','High','[]',1,1)",rusqlite::params![dir.path().to_str(),dir.path().join("Demo.exe").to_str()])?;
    db.execute(
        "INSERT INTO app_settings VALUES(1,?)",
        [r#"{"proxy":"Direct","scan_roots":[],"exclude_patterns":["old"]}"#],
    )?;
    drop(db);
    for _ in 0..2 {
        let store = StateStore::open(&paths)?;
        let app = &store.apps()?[0];
        assert!(app.verified);
        assert_eq!(app.id, "legacy");
        assert_eq!(app.last_known_version.as_deref(), Some("1.0.0"));
        let settings = store.settings()?;
        assert!(settings.auto_clean_downloads && settings.download_cache_dir.is_none());
        assert_eq!(settings.installer_mode, InstallerExecutionMode::Silent);
        assert_eq!(settings.exclude_patterns, ["old"]);
        let mut old: serde_json::Value = serde_json::from_str(&store.export()?)?;
        old["apps"][0].as_object_mut().unwrap().remove("verified");
        let settings = old["settings"].as_object_mut().unwrap();
        settings.remove("installer_mode");
        settings.remove("download_cache_dir");
        settings.remove("auto_clean_downloads");
        store.import(&old.to_string())?;
        assert_eq!(
            store.settings()?.installer_mode,
            InstallerExecutionMode::Silent
        );
        assert!(store.apps()?[0].verified && store.settings()?.auto_clean_downloads);
    }
    Ok(())
}

#[test]
fn cache_uses_owned_folders_and_skips_directory_links() -> anyhow::Result<()> {
    use oneup_core::updater::cache;
    let dir = tempfile::tempdir()?;
    let paths = AppPaths::new(dir.path().join("home"));
    let store = StateStore::open(&paths)?;
    let downloads = dir.path().join("downloads");
    assert!(cache::save(&paths, &store, Some("relative".into()), true).is_err());
    let initial = cache::save(
        &paths,
        &store,
        Some(downloads.to_string_lossy().into_owned()),
        false,
    )?;
    assert_eq!(initial.path, downloads);
    assert!(initial.is_custom && !initial.auto_clean);
    let root = downloads.join(".oneup-cache");
    let other = downloads.join("personal");
    let saved = root.join("saved/app-v1");
    fs::create_dir(&other)?;
    fs::write(other.join("note"), b"do not delete")?;
    fs::write(root.join("unrelated"), b"keep")?;
    fs::create_dir_all(&saved)?;
    fs::write(saved.join("test.exe"), b"fake")?;
    let link = saved.join("link");
    #[cfg(windows)]
    {
        let result=std::process::Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command","$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:ONEUP_LINK -Target $env:ONEUP_OTHER | Out-Null"]).env("ONEUP_LINK",&link).env("ONEUP_OTHER",&other).output()?;
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&other, &link)?;
    assert!(
        cache::save(
            &paths,
            &store,
            Some(link.join("unsafe").to_string_lossy().into_owned()),
            true
        )
        .is_err()
    );
    assert!(!other.join("unsafe").exists());
    assert!(
        cache::save(
            &paths,
            &store,
            Some(other.join("note").to_string_lossy().into_owned()),
            true
        )
        .is_err()
    );
    assert_eq!(sweep(&paths, &store)?, 0);
    let current = cache::status(&paths, &store)?;
    assert_eq!((current.size_bytes, current.file_count), (4, 1));
    let cleaned = cache::clean(&paths, &store)?;
    assert_eq!(cleaned.cleaned_bytes, 4);
    assert_eq!(cleaned.status.size_bytes, 0);
    assert!(link.exists() && other.join("note").exists() && root.join("unrelated").exists());
    assert_eq!(cache::save(&paths, &store, None, true)?.path, paths.tmp);
    assert_eq!(paths.webview, dir.path().join("home/webview"));
    Ok(())
}

#[test]
fn legacy_settings_keep_preferences_and_remember_version() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = AppPaths::new(dir.path());
    let store = StateStore::open(&paths)?;
    rusqlite::Connection::open(&paths.database)?.execute(
        "REPLACE INTO app_settings VALUES(1,?)",
        [r#"{"auto_clean_downloads":false}"#],
    )?;
    let mut s = store.settings()?;
    assert!(!s.auto_clean_downloads);
    assert_eq!(s.last_seen_app_version, None);
    s.last_seen_app_version = Some("0.1.3".into());
    store.set_settings(&s)?;
    assert_eq!(
        StateStore::open(&paths)?
            .settings()?
            .last_seen_app_version
            .as_deref(),
        Some("0.1.3")
    );
    Ok(())
}
