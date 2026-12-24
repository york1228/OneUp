use oneup_core::{
    InstallMode,
    resolver::{Confidence, Status, inspect},
    rules::Rules,
    scanner::{App, ScanOptions, discover},
    source::{Asset, Release, ReleaseSource},
};
use std::{fs, path::Path};
use tempfile::TempDir;

fn fixture() -> TempDir {
    tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap()
}
fn options(root: &Path) -> ScanOptions {
    ScanOptions {
        directories: vec![root.to_owned()],
        cli_dirs: vec![],
        trusted_cli: vec![],
        only: vec![],
        registry: false,
        rules: Rules::default(),
    }
}

#[tokio::test]
async fn user_cli_directory_exclusions_and_untrusted_version_probe() {
    let tmp = fixture();
    let bin = tmp
        .path()
        .join("Users")
        .join("tester")
        .join(".local")
        .join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("rtk.exe"), "github.com/rtk-ai/rtk").unwrap();
    fs::write(bin.join("other.exe"), "").unwrap();
    let mut opts = options(&bin);
    opts.only = vec!["RTK".into()];
    let mut apps = discover(&opts);
    assert_eq!(apps.len(), 1);
    let app = apps.pop().unwrap();
    assert_eq!(app.mode, InstallMode::SingleBinaryCli);
    let report = inspect(app, &opts.rules, None).await;
    assert!(report.local.is_none());
    assert_eq!(report.repository.as_deref(), Some("rtk-ai/rtk"));
    opts.rules.exclude.push("bin".into());
    assert!(discover(&opts).is_empty());
}

#[tokio::test]
async fn metadata_precedence_and_privacy() {
    let tmp = fixture();
    let root = tmp.path();
    fs::write(root.join("widget.exe"), "github.com/unrelated/widget").unwrap();
    fs::write(root.join("unins000.exe"), "").unwrap();
    fs::write(root.join("package.json"),r#"{"version":"v1.2.3+build","repository":{"url":"git+https://github.com/right/widget.git"},"dependencies":{"test":"https://github.com/other/other"}}"#).unwrap();
    fs::write(
        root.join("settings.json"),
        r#"{"autoUpdate":false,"secret":"sensitive"}"#,
    )
    .unwrap();
    let opts = options(root);
    let app = discover(&opts).pop().unwrap();
    assert_eq!(app.mode, InstallMode::Portable);
    let r = inspect(app, &opts.rules, None).await;
    assert_eq!(r.confidence, Confidence::High);
    assert_eq!(r.repository.as_deref(), Some("right/widget"));
    assert_eq!(r.local.as_ref().unwrap().normalized, "1.2.3");
    assert_eq!(r.app.updater_hints, ["settings.json autoUpdate=false"]);
    assert!(!serde_json::to_string(&r).unwrap().contains("sensitive"));
}
#[tokio::test]
async fn yaml_git_and_latest_manifest() {
    for (file, text) in [
        (
            "app-update.yml",
            "provider: github\nowner: Example\nrepo: Widget\nversion: 1.0.0",
        ),
        (
            ".git/config",
            "[remote \"origin\"]\n url = git@github.com:Example/Widget.git",
        ),
        (
            "latest.json",
            r#"{"version":"1.0.0","platforms":{"windows-x86_64":{"url":"https://github.com/Example/Widget/releases/download/v1.0.0/Widget.exe"}}}"#,
        ),
    ] {
        let tmp = fixture();
        let root = tmp.path();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(root.join("widget.exe"), "").unwrap();
        fs::write(root.join(file), text).unwrap();
        let opts = options(root);
        let r = inspect(discover(&opts).pop().unwrap(), &opts.rules, None).await;
        assert_eq!(r.repository.as_deref(), Some("Example/Widget"), "{file}");
        if file != ".git/config" {
            assert_eq!(r.local.unwrap().source, file);
        }
    }
}

const RIGHT: &str = "krisgfx9/Wireless-Device-Battery-Monitor";
const WRONG: &str = "DORON177/battery-hub";
struct Mock {
    projects: Vec<&'static str>,
    matches: Vec<&'static str>,
    limited: bool,
}
#[async_trait::async_trait]
impl ReleaseSource for Mock {
    async fn repositories(&self, _: &str) -> Result<Vec<String>, String> {
        Ok(self.projects.iter().map(|s| s.to_string()).collect())
    }
    async fn latest(&self, repo: &str) -> Result<Option<Release>, String> {
        if self.limited {
            return Err("GitHub rate limit reached".into());
        }
        assert_ne!(
            repo, WRONG,
            "an unrelated sponsor owner must not be queried"
        );
        let file = if self.matches.contains(&repo) {
            "BatteryHub-Setup-1.1.4.exe"
        } else {
            "Other-Setup.exe"
        };
        Ok(Some(Release {
            tag_name: "v1.1.4".into(),
            assets: vec![Asset {
                name: file.into(),
                digest: None,
            }],
        }))
    }
}
fn battery(root: &Path, text: &str) -> App {
    fs::write(
        root.join("BatteryHub.exe"),
        text.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    fs::write(root.join("package.json"), r#"{"version":"1.1.4.0"}"#).unwrap();
    let mut app = discover(&options(root)).pop().unwrap();
    app.mode = InstallMode::SystemInstaller;
    app
}
#[tokio::test]
async fn sponsor_only_and_same_name_conflict_require_owner_and_asset() {
    let mock = Mock {
        projects: vec![WRONG, "krisgfx9/Another", RIGHT],
        matches: vec![RIGHT, WRONG],
        limited: false,
    };
    let rules = Rules::default();
    for text in [
        "github.com/sponsors/krisgfx9",
        "github.com/sponsors/krisgfx9\0github.com/DORON177/battery-hub",
    ] {
        let tmp = fixture();
        let app = battery(tmp.path(), text);
        assert!(
            inspect(app.clone(), &rules, None)
                .await
                .repository
                .is_none()
        );
        let r = inspect(app, &rules, Some(&mock)).await;
        assert_eq!(r.repository.as_deref(), Some(RIGHT));
        assert_eq!(r.status, Status::Current);
        assert_eq!(r.local.as_ref().unwrap().normalized, "1.1.4");
        assert_eq!(r.latest.as_deref(), Some("v1.1.4"));
        assert_eq!(r.confidence, Confidence::High);
        assert_eq!(
            r.matched_asset.as_deref(),
            Some("BatteryHub-Setup-1.1.4.exe")
        );
    }
}
#[tokio::test]
async fn missing_or_ambiguous_assets_and_rate_limits_never_bind() {
    let tmp = fixture();
    let app = battery(tmp.path(), "github.com/sponsors/krisgfx9");
    for (matches, limited) in [
        (vec![], false),
        (vec![RIGHT, "krisgfx9/Another"], false),
        (vec![RIGHT], true),
    ] {
        let mock = Mock {
            projects: vec![RIGHT, "krisgfx9/Another"],
            matches,
            limited,
        };
        let r = inspect(app.clone(), &Rules::default(), Some(&mock)).await;
        assert!(r.repository.is_none());
        assert_eq!(r.confidence, Confidence::Low);
        assert_eq!(
            r.status,
            if limited {
                Status::Error
            } else {
                Status::NeedsConfirmation
            }
        );
    }
}
#[tokio::test]
async fn ambiguous_fingerprint_requires_unique_asset() {
    let tmp = fixture();
    let app = battery(
        tmp.path(),
        "github.com/a/BatteryHub\0github.com/b/BatteryHub",
    );
    let mock = Mock {
        projects: vec!["a/BatteryHub", "b/BatteryHub"],
        matches: vec!["b/BatteryHub"],
        limited: false,
    };
    let r = inspect(app, &Rules::default(), Some(&mock)).await;
    assert_eq!(r.repository.as_deref(), Some("b/BatteryHub"));
    assert_eq!(r.confidence, Confidence::High);
}

#[test]
fn discover_excludes_oneup() -> anyhow::Result<()> {
    let dir = fixture();
    for file in ["ONEUP-desktop.exe", "other.exe"] {
        fs::write(dir.path().join(file), [])?;
    }
    let apps = discover(&ScanOptions {
        cli_dirs: vec![dir.path().into()],
        directories: vec![],
        registry: false,
        ..Default::default()
    });
    assert_eq!(apps.len(), 1);
    assert!(apps[0].executable.ends_with("other.exe"));
    Ok(())
}
