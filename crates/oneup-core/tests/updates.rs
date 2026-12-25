use anyhow::Result;
use oneup_core::{
    InstallMode,
    InstallMode::*,
    source::{Asset, Release},
    storage::*,
    updater::*,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Cursor, Write},
    net::TcpListener,
    path::PathBuf,
    process::Command,
    sync::{Mutex, OnceLock},
};
use tempfile::TempDir;

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (path, data) in files {
        z.start_file(*path, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap().into_inner()
}
fn release(names: &[&str]) -> Release {
    Release {
        tag_name: "v2.0.0".into(),
        assets: names
            .iter()
            .map(|n| Asset {
                digest: None,
                name: n.to_string(),
            })
            .collect(),
    }
}

struct Fixture {
    _dir: TempDir,
    paths: AppPaths,
    store: StateStore,
    a: ManagedApp,
    events: Mutex<Vec<UpdateProgressEvent>>,
}
struct Never;
impl InstallerLauncher for Never {
    fn launch(&self, _: &InstallerPlan) -> Result<u32> {
        panic!("unexpected installer")
    }
}
impl Fixture {
    fn new(mode: InstallMode) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let paths = AppPaths::new(dir.path().join("home"));
        let store = StateStore::open(&paths)?;
        let root = dir.path().join("target");
        fs::create_dir(&root)?;
        let mut a = ManagedApp::new(
            "demo".into(),
            root.join("demo.exe"),
            mode,
            "org/demo".into(),
        )?;
        a.last_known_version = Some("1.0.0".into());
        a.preserve_patterns = vec!["custom/*.db".into()];
        fs::write(&a.executable, b"original")?;
        fs::write(root.join("package.json"), br#"{"version":"1.0.0"}"#)?;
        store.save(&a)?;
        Ok(Self {
            _dir: dir,
            paths,
            store,
            a,
            events: Mutex::default(),
        })
    }
    async fn run(
        &self,
        packages: Vec<(&str, Vec<u8>)>,
        launcher: &dyn InstallerLauncher,
    ) -> Result<ChecksumStatus> {
        self.run_version("v2.0.0", packages, launcher).await
    }
    async fn run_version(
        &self,
        tag: &str,
        packages: Vec<(&str, Vec<u8>)>,
        launcher: &dyn InstallerLauncher,
    ) -> Result<ChecksumStatus> {
        let prior = self.store.history()?.len();
        self.events.lock().unwrap().clear();
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let mut engine =
            Engine::new(&self.paths, &self.store, launcher)?.loopback(listener.local_addr()?)?;
        engine.relaunch = false;
        engine.close_timeout = std::time::Duration::ZERO;
        let mut release = release(&packages.iter().map(|(n, _)| *n).collect::<Vec<_>>());
        release.tag_name = tag.to_owned();
        for (asset, (_, body)) in release.assets.iter_mut().zip(&packages) {
            asset.digest = Some(format!("sha256:{:x}", Sha256::digest(body)));
        }
        let tag = tag.to_owned();
        let responses: Vec<_> = packages
            .into_iter()
            .map(|(n, b)| (n.to_owned(), b))
            .collect();
        let server = std::thread::spawn(move || {
            for (name, bytes) in responses {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && std::time::Instant::now() < deadline =>
                        {
                            std::thread::sleep(std::time::Duration::from_millis(5))
                        }
                        Err(e) => panic!("waiting for {name}: {e}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .unwrap();
                let lines = BufReader::new(&socket)
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|s| !s.is_empty())
                    .collect::<Vec<_>>();
                assert_eq!(
                    lines[0],
                    format!("GET /org/demo/releases/download/{tag}/{name} HTTP/1.1")
                );
                assert!(
                    !lines
                        .iter()
                        .any(|s| s.to_lowercase().contains("authorization:"))
                );
                write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    bytes.len()
                )
                .unwrap();
                socket.write_all(&bytes).unwrap();
            }
        });
        let result = engine
            .update(&self.a, &release, &|e| {
                if matches!(e, UpdateProgressEvent::Downloading { .. }) {
                    assert!(sweep(&self.paths, &self.store).is_err());
                }
                self.events.lock().unwrap().push(e);
            })
            .await;
        server.join().unwrap();
        if self.paths.tmp.join(".oneup-cache").exists() {
            assert!(
                fs::read_dir(self.paths.tmp.join(".oneup-cache"))?
                    .flatten()
                    .all(|entry| entry.file_name() == "rollback")
            );
        }
        assert!(
            !fs::read_dir(&self.a.install_path)?
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(".oneup"))
        );
        let events = self.events.lock().unwrap();
        assert_eq!(events.first(), Some(&UpdateProgressEvent::Queued));
        assert_eq!(events[events.len() - 2], UpdateProgressEvent::CleaningUp);
        assert_eq!(self.store.history()?.len(), prior + 1);
        result
    }
}

const PORTABLE: &str = "demo-windows-portable.zip";
async fn portable(success: bool) -> Result<()> {
    let f = Fixture::new(Portable)?;
    let root = &f.a.install_path;
    let preserved = [
        "portable.ini",
        "extra.ini",
        "config/state",
        "data/user",
        "userdata/key",
        "settings.json",
        "custom/local.db",
    ];
    let mut files: Vec<(&str, &[u8])> = vec![
        ("demo/demo.exe", b"replaced"),
        (
            "demo/package.json",
            if success {
                br#"{"version":"2.0.0"}"#
            } else {
                br#"{"version":"1.9.0"}"#
            },
        ),
        ("demo/new/sub/file", b"new"),
    ];
    let wrappers = preserved.map(|s| format!("demo/{s}"));
    for (rel, wrapper) in preserved.iter().zip(&wrappers) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, b"user data")?;
        files.push((wrapper, b"clobber"));
    }
    let archive = zip(&files);
    let hash = format!("{:x}", Sha256::digest(&archive));
    let manifest = format!("{}  other.zip\n{hash} *{PORTABLE}\r\n", "0".repeat(64));
    let result = f
        .run(
            vec![
                (PORTABLE, archive),
                ("SHA256SUMS.txt", manifest.into_bytes()),
            ],
            &Never,
        )
        .await;
    let h = f.store.history()?.remove(0);
    assert!(h.checksum_status.contains(&hash));
    if success {
        assert_eq!(result?, ChecksumStatus::Verified(hash));
        assert_eq!(fs::read(&f.a.executable)?, b"replaced");
        assert_eq!(fs::read(root.join("new/sub/file"))?, b"new");
        assert_eq!(
            f.store.apps()?[0].last_known_version.as_deref(),
            Some("v2.0.0")
        );
        assert_eq!(h.outcome, Outcome::Succeeded);
    } else {
        assert!(matches!(
            result.unwrap_err().downcast_ref(),
            Some(UpdateError::RolledBack(_))
        ));
        assert_eq!(h.outcome, Outcome::RolledBack);
        assert_eq!(fs::read(&f.a.executable)?, b"original");
        assert_eq!(
            fs::read(root.join("package.json"))?,
            br#"{"version":"1.0.0"}"#
        );
        assert!(!root.join("new").exists());
    }
    for p in preserved {
        assert_eq!(fs::read(root.join(p))?, b"user data");
    }
    Ok(())
}
#[tokio::test]
async fn portable_flatten_preserve_verify() -> Result<()> {
    portable(true).await
}
#[tokio::test]
async fn portable_wrong_version_restores_everything() -> Result<()> {
    portable(false).await
}

#[tokio::test]
async fn missing_digest_stops_before_downloading_or_launching() -> Result<()> {
    let f = Fixture::new(SystemInstaller)?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let engine = Engine::new(&f.paths, &f.store, &Never)?.loopback(listener.local_addr()?)?;
    drop(listener);
    let mut r = release(&["demo-setup.exe"]);
    let err = engine.update(&f.a, &r, &|_| {}).await.unwrap_err();
    assert!(err.to_string().contains("缺少 SHA-256"), "{err:#}");
    r.assets[0].digest = Some("sha256:invalid".to_string());
    assert!(
        plan(&f.a, &r)
            .unwrap_err()
            .to_string()
            .contains("摘要格式异常")
    );
    assert_eq!(fs::read(&f.a.executable)?, b"original");
    Ok(())
}

#[tokio::test]
async fn mismatch_before_install() -> Result<()> {
    let f = Fixture::new(Portable)?;
    let result = f
        .run(
            vec![
                (PORTABLE, b"broken".to_vec()),
                (
                    "checksums.txt",
                    format!("{}  {PORTABLE}", "0".repeat(64)).into_bytes(),
                ),
            ],
            &Never,
        )
        .await;
    assert!(matches!(
        result.unwrap_err().downcast_ref(),
        Some(UpdateError::ChecksumMismatch { .. })
    ));
    assert_eq!(fs::read(&f.a.executable)?, b"original");
    assert!(
        !f.events
            .lock()
            .unwrap()
            .contains(&UpdateProgressEvent::BackingUp)
    );
    assert_eq!(f.store.history()?[0].outcome, Outcome::Failed);
    Ok(())
}
#[tokio::test]
async fn traversal_aborts_before_backup() -> Result<()> {
    let f = Fixture::new(Portable)?;
    let archive = zip(&[("demo.exe", b"replacement"), ("../evil", b"bad")]);
    assert!(f.run(vec![(PORTABLE, archive)], &Never).await.is_err());
    assert!(!f._dir.path().join("evil").exists());
    assert_eq!(fs::read(&f.a.executable)?, b"original");
    Ok(())
}

// Compile a tiny, independent fixture. Never copy an installed application.
fn binary() -> &'static [u8] {
    static BINARY: OnceLock<Vec<u8>> = OnceLock::new();
    BINARY.get_or_init(|| compile_binary("2.0.0"))
}
fn compile_binary(version: &str) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("demo.rs");
    let exe = dir.path().join("demo.exe");
    fs::write(
        &src,
        r#"fn main(){
            if std::env::args().nth(1).as_deref()==Some("--hold") {
                std::thread::sleep(std::time::Duration::from_secs(20));
                return;
            }
            assert_eq!(std::env::args().nth(1).as_deref(),Some("--version"));
            println!("demo 2.0.0");
        }"#
        .replace("2.0.0", version),
    )
    .unwrap();
    assert!(
        Command::new("rustc")
            .arg(&src)
            .arg("-o")
            .arg(&exe)
            .status()
            .unwrap()
            .success()
    );
    fs::read(exe).unwrap()
}
const CLI: &str = "demo-x86_64-pc-windows-msvc.zip";
#[tokio::test]
async fn cli_zip_version_and_bare_checksum() -> Result<()> {
    let f = Fixture::new(SingleBinaryCli)?;
    let archive = zip(&[("bin/demo.exe", binary()), ("bin/helper.exe", b"unused")]);
    let hash = format!("{:x}", Sha256::digest(&archive));
    let result = f
        .run(
            vec![
                (CLI, archive),
                (&format!("{CLI}.sha256"), hash.as_bytes().to_vec()),
            ],
            &Never,
        )
        .await?;
    assert_eq!(result, ChecksumStatus::Verified(hash));
    assert_eq!(fs::read(&f.a.executable)?, binary());
    assert!(!f.a.install_path.join("helper.exe").exists());
    Ok(())
}
#[tokio::test]
async fn cli_bad_binary_rolls_back() -> Result<()> {
    let f = Fixture::new(SingleBinaryCli)?;
    let err = f
        .run(vec![(CLI, zip(&[("demo.exe", b"not executable")]))], &Never)
        .await
        .unwrap_err();
    assert!(matches!(
        err.downcast_ref(),
        Some(UpdateError::RolledBack(_))
    ));
    assert_eq!(fs::read(&f.a.executable)?, b"original");
    assert_eq!(f.store.history()?[0].outcome, Outcome::RolledBack);
    Ok(())
}
#[tokio::test]
async fn cli_raw_and_tar_gz() -> Result<()> {
    let mut archive = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    let mut header = tar::Header::new_gnu();
    header.set_size(binary().len() as u64);
    header.set_cksum();
    archive.append_data(&mut header, "demo/demo.exe", binary())?;
    let tgz = archive.into_inner()?.finish()?;
    for (asset, data) in [
        ("demo-windows.tar.gz", tgz),
        ("demo.exe", binary().to_vec()),
    ] {
        let f = Fixture::new(SingleBinaryCli)?;
        let hash = format!("{:x}", Sha256::digest(&data));
        assert_eq!(
            f.run(vec![(asset, data)], &Never).await?,
            ChecksumStatus::Verified(hash)
        );
        assert_eq!(fs::read(&f.a.executable)?, binary());
    }
    Ok(())
}
#[test]
fn variant_lock_is_mandatory_even_when_only_other_asset_remains() -> Result<()> {
    let mut f = Fixture::new(SingleBinaryCli)?;
    f.a.asset_pattern = Some(CLI.into());
    let other = "demo-oss-x86_64-pc-windows-msvc.zip";
    assert_eq!(plan(&f.a, &release(&[CLI, other]))?.asset, CLI);
    assert!(plan(&f.a, &release(&[other])).is_err());
    assert!(f.store.history()?.is_empty());
    Ok(())
}

#[cfg(windows)]
#[tokio::test]
async fn portable_busy_process_aborts_without_replacement() -> Result<()> {
    use std::os::windows::process::CommandExt;
    struct ChildGuard(std::process::Child);
    impl ChildGuard {
        fn stop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            self.stop();
        }
    }
    let f = Fixture::new(Portable)?;
    let helper = f.a.install_path.join("helper.exe");
    fs::write(&helper, binary())?;
    let mut child = ChildGuard(
        Command::new(helper)
            .arg("--hold")
            .creation_flags(0x08000000)
            .spawn()?,
    );
    let id = child.0.id();
    let result = f
        .run(vec![(PORTABLE, zip(&[("demo.exe", b"new")]))], &Never)
        .await;
    child.stop();
    assert!(
        matches!(result.unwrap_err().downcast_ref(),Some(UpdateError::ProcessInUse{pids,..}) if pids.contains(&id))
    );
    assert_eq!(fs::read(&f.a.executable)?, b"original");
    assert!(
        !f.events
            .lock()
            .unwrap()
            .contains(&UpdateProgressEvent::BackingUp)
    );
    Ok(())
}

#[tokio::test]
async fn portable_copy_conflict_restores_previous_files() -> Result<()> {
    let f = Fixture::new(Portable)?;
    fs::create_dir(f.a.install_path.join("existing"))?;
    let archive = zip(&[
        ("demo.exe", b"replaced"),
        ("new/sub/file", b"added"),
        ("existing", b"conflict"),
    ]);
    let error = f.run(vec![(PORTABLE, archive)], &Never).await.unwrap_err();
    assert!(matches!(
        error.downcast_ref(),
        Some(UpdateError::RolledBack(_))
    ));
    assert_eq!(fs::read(&f.a.executable)?, b"original");
    assert!(!f.a.install_path.join("new").exists());
    assert!(f.a.install_path.join("existing").is_dir());
    Ok(())
}

struct MockInstaller {
    flavor: InstallerFlavor,
    mode: InstallMode,
    code: u32,
    metadata: PathBuf,
}
impl InstallerLauncher for MockInstaller {
    fn launch(&self, p: &InstallerPlan) -> Result<u32> {
        assert!(p.path.is_file());
        assert_eq!(self.flavor, p.flavor);
        assert_eq!(p.elevated, self.mode == SystemInstaller);
        match p.flavor {
            InstallerFlavor::Inno => assert_eq!(
                p.args,
                [
                    "/VERYSILENT",
                    "/SUPPRESSMSGBOXES",
                    "/NORESTART",
                    "/CLOSEAPPLICATIONS",
                    if p.elevated {
                        "/ALLUSERS"
                    } else {
                        "/CURRENTUSER"
                    }
                ]
            ),
            InstallerFlavor::Nsis => assert_eq!(p.args, ["/S"]),
            InstallerFlavor::Msi => panic!("unexpected MSI"),
            InstallerFlavor::Standard => assert!(p.args.is_empty()),
        }
        if self.code == 0 {
            fs::write(&self.metadata, br#"{"version":"2.0.0"}"#)?;
        }
        Ok(self.code)
    }
}
#[tokio::test]
async fn installer_scope_exit_and_cleanup() -> Result<()> {
    for mode in [UserInstaller, SystemInstaller] {
        for (code, marker, flavor) in [
            (0, "Inno Setup", InstallerFlavor::Inno),
            (7, "Nullsoft", InstallerFlavor::Nsis),
            (0, "vendor", InstallerFlavor::Standard),
        ] {
            let f = Fixture::new(mode)?;
            let launcher = MockInstaller {
                flavor,
                mode,
                code,
                metadata: f.a.install_path.join("package.json"),
            };
            let result = f
                .run(
                    vec![("demo-setup.exe", marker.as_bytes().to_vec())],
                    &launcher,
                )
                .await;
            let h = f.store.history()?.remove(0);
            if code == 0 {
                assert_eq!(
                    result?,
                    ChecksumStatus::Verified(format!("{:x}", Sha256::digest(marker.as_bytes())))
                );
                assert_eq!(h.outcome, Outcome::Succeeded);
                assert!(h.message.contains(&format!("{flavor:?}")));
            } else {
                assert!(result.unwrap_err().to_string().contains("code 7"));
                assert_eq!(h.outcome, Outcome::Failed);
            }
        }
    }
    Ok(())
}

#[tokio::test]
async fn custom_cache_retention_and_job_isolation() -> Result<()> {
    for auto in [true, false] {
        let f = Fixture::new(Portable)?;
        let cache_path = f._dir.path().join("Downloads");
        cache::save(
            &f.paths,
            &f.store,
            Some(cache_path.to_string_lossy().into_owned()),
            auto,
        )?;
        fs::write(cache_path.join("unrelated.txt"), b"private")?;
        let archive = zip(&[
            ("demo.exe", b"stub"),
            ("package.json", br#"{"version":"2.0.0"}"#),
        ]);
        f.run(vec![(PORTABLE, archive.clone())], &Never).await?;
        let event = f.events.lock().unwrap().last().unwrap().clone();
        let UpdateProgressEvent::Completed {
            cleaned_bytes,
            auto_clean,
            warning,
            ..
        } = event
        else {
            panic!("expected success")
        };
        assert_eq!(auto_clean, auto);
        assert!(warning.is_none());
        let live = cache::status(&f.paths, &f.store)?;
        let root = cache_path.join(".oneup-cache");
        if auto {
            assert!(cleaned_bytes >= archive.len() as u64);
            assert_eq!(live.file_count, 0);
        } else {
            assert_eq!(cleaned_bytes, 0);
            assert_eq!(live.size_bytes, archive.len() as u64);
            assert_eq!(live.file_count, 1);
            assert_eq!(fs::read_dir(&root)?.count(), 2);
            let file = fs::read_dir(root.join("saved/demo-v2.0.0"))?
                .next()
                .unwrap()?
                .path();
            assert_eq!(fs::read(file)?, archive);
            assert_eq!(sweep(&f.paths, &f.store)?, 0);
        }
        let result = cache::clean(&f.paths, &f.store)?;
        assert_eq!(result.cleaned_bytes, live.size_bytes);
        assert_eq!(result.status.file_count, 0);
        assert_eq!(fs::read(cache_path.join("unrelated.txt"))?, b"private");
    }
    Ok(())
}

#[path = "updates/rollback_tests.rs"]
mod rollback_tests;
#[test]
fn contradictory_manifest_candidates_require_manual_review() -> Result<()> {
    let f = Fixture::new(SystemInstaller)?;
    let r = release(&["demo-setup.exe", "demo-setup.exe.sha256", "SHA256SUMS.txt"]);
    assert!(plan(&f.a, &r).unwrap_err().to_string().contains("多份"));
    Ok(())
}

async fn run_named_assets(
    f: &Fixture,
    tag: &str,
    asset_files: Vec<(&str, Vec<u8>)>,
    manifest_files: Vec<(&str, Vec<u8>)>,
    override_asset_digest: Option<(&str, String)>,
    launcher: &dyn InstallerLauncher,
) -> Result<ChecksumStatus> {
    use std::collections::HashMap;
    f.events.lock().unwrap().clear();
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let mut engine = Engine::new(&f.paths, &f.store, launcher)?.loopback(listener.local_addr()?)?;
    engine.relaunch = false;
    engine.close_timeout = std::time::Duration::ZERO;

    let mut assets = Vec::new();
    let mut served: HashMap<String, Vec<u8>> = HashMap::new();
    for (name, bytes) in asset_files.into_iter().chain(manifest_files) {
        let digest = match &override_asset_digest {
            Some((target, d)) if *target == name => Some(d.clone()),
            _ => Some(format!("sha256:{:x}", Sha256::digest(&bytes))),
        };
        assets.push(Asset {
            name: name.to_owned(),
            digest,
        });
        served.insert(name.to_owned(), bytes);
    }
    let release = Release {
        tag_name: tag.to_owned(),
        assets,
    };
    let expected_requests = served.len();
    let tag_owned = tag.to_owned();
    let server = std::thread::spawn(move || {
        for _ in 0..expected_requests {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(5))
                    }
                    Err(e) => panic!("accept timed out: {e}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let lines = BufReader::new(&socket)
                .lines()
                .map_while(Result::ok)
                .take_while(|s| !s.is_empty())
                .collect::<Vec<_>>();
            let prefix = format!("GET /org/demo/releases/download/{tag_owned}/");
            let name = lines[0]
                .strip_prefix(&prefix)
                .and_then(|s| s.strip_suffix(" HTTP/1.1"))
                .unwrap_or_else(|| panic!("unexpected request: {}", lines[0]));
            let bytes = served
                .get(name)
                .unwrap_or_else(|| panic!("unexpected asset request: {name}"));
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            socket.write_all(bytes).unwrap();
        }
    });
    let result = engine.update(&f.a, &release, &|_| {}).await;
    let _ = server.join();
    result
}

#[tokio::test]
async fn filee_style_multi_platform_manifests_match_target_and_ignore_others() -> Result<()> {
    let mut f = Fixture::new(UserInstaller)?;
    f.a.name = "Filee".into();
    f.a.asset_pattern = Some("Filee-2.8.0-win-Setup.exe".into());
    f.store.save(&f.a)?;
    let setup = b"filee-installer".to_vec();
    let hash = format!("{:x}", Sha256::digest(&setup));
    let other_hash = "0".repeat(64);
    let release = Release {
        tag_name: "v2.8.0".into(),
        assets: vec![
            Asset {
                name: "Filee-2.8.0-win-Setup.exe".into(),
                digest: Some(format!("sha256:{hash}")),
            },
            Asset {
                name: "Filee-2.8.0-SHA256SUMS.txt".into(),
                digest: None,
            },
            Asset {
                name: "Filee-2.8.0-linux-x64-SHA256SUMS.txt".into(),
                digest: None,
            },
            Asset {
                name: "Filee-2.8.0-osx-arm64-SHA256SUMS.txt".into(),
                digest: None,
            },
        ],
    };
    let p = plan(&f.a, &release)?;
    assert_eq!(p.digest.as_deref(), Some(hash.as_str()));
    assert_eq!(p.checksum_candidates.len(), 3);
    let launcher = MockInstaller {
        flavor: InstallerFlavor::Standard,
        mode: UserInstaller,
        code: 0,
        metadata: f.a.install_path.join("package.json"),
    };
    let status = run_named_assets(
        &f,
        "v2.0.0",
        vec![("Filee-2.8.0-win-Setup.exe", setup)],
        vec![
            (
                "Filee-2.8.0-SHA256SUMS.txt",
                format!("{hash}  Filee-2.8.0-win-Setup.exe\n").into_bytes(),
            ),
            (
                "Filee-2.8.0-linux-x64-SHA256SUMS.txt",
                format!("{other_hash}  Filee-2.8.0-linux-x64.tar.gz\n").into_bytes(),
            ),
            (
                "Filee-2.8.0-osx-arm64-SHA256SUMS.txt",
                format!("{other_hash}  Filee-2.8.0-osx-arm64.dmg\n").into_bytes(),
            ),
        ],
        None,
        &launcher,
    )
    .await?;
    assert_eq!(status, ChecksumStatus::Verified(hash));
    assert_eq!(f.store.history()?[0].outcome, Outcome::Succeeded);
    Ok(())
}

#[tokio::test]
async fn filee_style_manifest_disagreeing_with_github_digest_stops_install() -> Result<()> {
    let mut f = Fixture::new(Portable)?;
    f.a.name = "Filee".into();
    f.a.asset_pattern = Some("Filee-2.8.0-win.zip".into());
    f.store.save(&f.a)?;
    let archive = zip(&[
        ("demo.exe", b"replaced"),
        ("package.json", br#"{"version":"2.8.0"}"#),
    ]);
    let bad_hash = "f".repeat(64);
    let other_hash = "0".repeat(64);
    let err = run_named_assets(
        &f,
        "v2.8.0",
        vec![("Filee-2.8.0-win.zip", archive)],
        vec![
            (
                "Filee-2.8.0-linux-x64-SHA256SUMS.txt",
                format!("{other_hash}  Filee-2.8.0-linux-x64.tar.gz\n").into_bytes(),
            ),
            (
                "Filee-2.8.0-SHA256SUMS.txt",
                format!("{bad_hash}  Filee-2.8.0-win.zip\n").into_bytes(),
            ),
        ],
        None,
        &Never,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            err.downcast_ref(),
            Some(UpdateError::ChecksumMismatch { .. })
        ),
        "{err:#}"
    );
    assert_eq!(fs::read(&f.a.executable)?, b"original");
    Ok(())
}

#[tokio::test]
async fn orca_style_unrelated_manifests_fall_back_to_github_digest() -> Result<()> {
    let mut f = Fixture::new(Portable)?;
    f.a.name = "Orca".into();
    f.a.asset_pattern = Some("orca-windows-portable.zip".into());
    f.store.save(&f.a)?;
    let archive = zip(&[
        ("demo.exe", b"orca-new"),
        ("package.json", br#"{"version":"1.4.322"}"#),
    ]);
    let hash = format!("{:x}", Sha256::digest(&archive));
    let other_hash = "1".repeat(64);
    let release = Release {
        tag_name: "v1.4.322".into(),
        assets: vec![
            Asset {
                name: "orca-windows-portable.zip".into(),
                digest: Some(format!("sha256:{hash}")),
            },
            Asset {
                name: "orca-server-sha256sums.txt".into(),
                digest: None,
            },
            Asset {
                name: "orca-runtime-1.4.322.tar.gz".into(),
                digest: None,
            },
            Asset {
                name: "orca-runtime-1.4.322.sha256".into(),
                digest: None,
            },
        ],
    };
    let p = plan(&f.a, &release)?;
    assert_eq!(p.digest.as_deref(), Some(hash.as_str()));
    assert_eq!(
        p.checksum_candidates.len(),
        2,
        "unrelated server sums and runtime sidecar stay safe without blocking plan"
    );
    let status = run_named_assets(
        &f,
        "v1.4.322",
        vec![("orca-windows-portable.zip", archive)],
        vec![
            (
                "orca-server-sha256sums.txt",
                format!("{other_hash}  orca-server-linux-x64.tar.gz\n").into_bytes(),
            ),
            (
                "orca-runtime-1.4.322.sha256",
                format!("{other_hash}\n").into_bytes(),
            ),
        ],
        None,
        &Never,
    )
    .await?;
    assert_eq!(status, ChecksumStatus::Verified(hash));
    assert_eq!(fs::read(&f.a.executable)?, b"orca-new");
    Ok(())
}

#[tokio::test]
async fn orca_style_single_unrelated_manifest_falls_back_to_github_digest() -> Result<()> {
    let mut f = Fixture::new(Portable)?;
    f.a.name = "Orca".into();
    f.a.asset_pattern = Some("orca-windows-portable.zip".into());
    f.store.save(&f.a)?;
    let archive = zip(&[
        ("demo.exe", b"orca-single"),
        ("package.json", br#"{"version":"1.4.322"}"#),
    ]);
    let hash = format!("{:x}", Sha256::digest(&archive));
    let other_hash = "2".repeat(64);
    let status = run_named_assets(
        &f,
        "v1.4.322",
        vec![("orca-windows-portable.zip", archive)],
        vec![(
            "orca-server-sha256sums.txt",
            format!("{other_hash}  orca-server-linux-x64.tar.gz\n").into_bytes(),
        )],
        None,
        &Never,
    )
    .await?;
    assert_eq!(status, ChecksumStatus::Verified(hash));
    assert_eq!(fs::read(&f.a.executable)?, b"orca-single");
    Ok(())
}
