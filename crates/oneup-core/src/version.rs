use crate::{InstallMode, read_small, scanner::App};
use semver::{BuildMetadata, Version};
use serde::Serialize;
use std::{path::Path, process::Stdio, time::Duration};

#[cfg(windows)]
mod pe;

#[derive(Debug, Clone, Serialize)]
pub struct LocalVersion {
    pub raw: String,
    pub normalized: String,
    pub source: String,
}

/// A nonzero fourth Windows component orders revisions within a SemVer release.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Comparable(Version, u64);
impl std::fmt::Display for Comparable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)?;
        if self.1 != 0 {
            write!(f, ".{}", self.1)?;
        }
        Ok(())
    }
}
pub fn normalize(input: &str) -> Option<Comparable> {
    let s = input.trim().trim_start_matches(['v', 'V']);
    let s = s.split('+').next()?;
    let (base, rev) = if s.split('.').count() == 4
        && s.split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
    {
        let (first, last) = s.rsplit_once('.')?;
        (first, last.parse().ok()?)
    } else {
        (s, 0)
    };
    let mut v = Version::parse(base)
        .or_else(|_| Version::parse(&format!("{base}.0")))
        .ok()?;
    v.build = BuildMetadata::EMPTY;
    Some(Comparable(v, rev))
}
fn local(raw: String, source: &str) -> Option<LocalVersion> {
    Some(LocalVersion {
        normalized: normalize(&raw)?.to_string(),
        raw,
        source: source.to_owned(),
    })
}
pub(crate) async fn cli_version(path: &Path) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let mut cmd = tokio::process::Command::new(path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    let mut child = cmd.spawn().ok()?;
    let result = tokio::time::timeout(Duration::from_secs(2), async {
        let mut output = String::new();
        child
            .stdout
            .take()?
            .take(4096)
            .read_to_string(&mut output)
            .await
            .ok()?;
        if !child.wait().await.ok()?.success() {
            return None;
        }
        output
            .split_whitespace()
            .find(|s| normalize(s).is_some())
            .map(str::to_owned)
    })
    .await;
    // A timed-out probe can still lock the candidate executable on Windows.
    // Reap only this child before the transaction attempts to rename its backup.
    if !matches!(result, Ok(Some(_))) && child.try_wait().ok()?.is_none() {
        child.kill().await.ok()?;
    }
    result.ok()?
}

pub(crate) fn metadata(path: &Path) -> Option<serde_json::Value> {
    let text = read_small(path)?;
    if path.extension()? == "yml" {
        serde_yaml_ng::from_str(&text).ok()
    } else {
        serde_json::from_str(&text).ok()
    }
}
pub(crate) const MANIFESTS: [&str; 4] = [
    "package.json",
    "latest.json",
    "app-update.yml",
    "resources/app-update.yml",
];

pub async fn detect(app: &App) -> Option<LocalVersion> {
    #[cfg(windows)]
    if let Some(value) = pe::read(&app.executable).and_then(|v| local(v, "PE")) {
        return Some(value);
    }
    if app.mode == InstallMode::SingleBinaryCli
        && app.trusted_cli
        && let Some(value) = cli_version(&app.executable)
            .await
            .and_then(|v| local(v, "--version"))
    {
        return Some(value);
    }
    if app.mode != InstallMode::SingleBinaryCli {
        for file in MANIFESTS {
            if let Some(data) = metadata(&app.directory().join(file))
                && let Some(v) = data.get("version").and_then(|x| x.as_str())
                && let Some(value) = local(v.to_owned(), file)
            {
                return Some(value);
            }
        }
    }
    local(app.display_version.clone()?, "DisplayVersion")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builds_and_windows() {
        assert_eq!(normalize(" v2.6.0+abc123 ").unwrap().to_string(), "2.6.0");
        assert_eq!(normalize("1.1.4.0"), normalize("v1.1.4"));
        assert!(normalize("1.1.4.12") > normalize("1.1.4.2"));
        assert!(normalize("1.1.4.1") < normalize("1.1.5"));
        assert_eq!(normalize("V1.2"), normalize("1.2.0"));
    }
    #[test]
    fn prereleases_and_invalid() {
        assert!(normalize("1.2.3-rc.2+abcdef").unwrap() < normalize("1.2.3").unwrap());
        for bad in ["", "version", "1.2.3.4.5", "1.2.3.invalid"] {
            assert!(normalize(bad).is_none());
        }
    }
}
