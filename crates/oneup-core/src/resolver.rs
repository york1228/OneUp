mod assets;
mod fingerprint;
use crate::{
    InstallMode, key, read_small,
    rules::Rules,
    scanner::App,
    source::{Release, ReleaseSource},
    version::{self, LocalVersion, normalize},
};
pub use assets::select_asset;
use fingerprint::Links;
use futures::{StreamExt, stream};
use serde::Serialize;
use std::{collections::BTreeSet, fs};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum Confidence {
    High,
    Medium,
    Low,
}
#[derive(Debug, Serialize, Clone)]
pub struct Evidence {
    pub source: String,
    pub detail: String,
}
#[derive(Debug, Serialize, PartialEq, Eq, Clone)]
pub enum Status {
    Skipped,
    Scanned,
    NeedsConfirmation,
    NoRelease,
    NoMatchingAsset,
    UnknownVersion,
    Current,
    UpdateAvailable,
    Ahead,
    Error,
}

/// Recheck a confirmed binding without replacing it with guessed evidence.
pub async fn inspect_managed(
    binding: &crate::storage::ManagedApp,
    app: App,
    source: &crate::source::GitHubReleaseSource,
) -> Report {
    let local = version::detect(&app).await;
    let mut report = Report {
        app,
        local,
        repository: Some(binding.repository.clone()),
        latest: None,
        status: Status::NoRelease,
        confidence: Confidence::High,
        matched_asset: None,
        evidence: vec![],
        error: None,
    };
    report.note("Managed", binding.repository.clone());
    match source
        .check_release(&binding.repository, binding.include_prerelease, false)
        .await
        .map(|c| c.release)
    {
        Ok(Some(release)) => {
            let asset = crate::updater::matched_asset(binding, &release);
            report.apply(binding.repository.clone(), release, asset);
            if report.latest == binding.skipped_tag {
                report.status = Status::Skipped;
            }
        }
        Ok(None) => {}
        Err(e) => {
            report.error = Some(e);
            report.status = Status::Error;
        }
    }
    report
}
#[derive(Debug, Serialize, Clone)]
pub struct Report {
    pub app: App,
    pub local: Option<LocalVersion>,
    pub repository: Option<String>,
    pub latest: Option<String>,
    pub status: Status,
    pub confidence: Confidence,
    pub matched_asset: Option<String>,
    pub evidence: Vec<Evidence>,
    pub error: Option<String>,
}
impl Report {
    fn note(&mut self, source: &str, detail: impl Into<String>) {
        self.evidence.push(Evidence {
            source: source.into(),
            detail: detail.into(),
        });
    }
    pub(crate) fn apply(&mut self, repo: String, release: Release, asset: Option<String>) {
        if let Some(name) = &asset {
            self.note("Release", format!("{repo} matches {name}"));
            self.confidence = Confidence::High;
        }
        self.repository = Some(repo);
        self.latest = Some(release.tag_name.clone());
        self.status = if asset.is_none() {
            Status::NoMatchingAsset
        } else {
            self.version_status(&release.tag_name)
        };
        self.matched_asset = asset;
    }
    pub(crate) fn version_status(&self, tag: &str) -> Status {
        match (
            self.local.as_ref().and_then(|v| normalize(&v.raw)),
            normalize(tag),
        ) {
            (Some(a), Some(b)) => match a.cmp(&b) {
                std::cmp::Ordering::Equal => Status::Current,
                std::cmp::Ordering::Less => Status::UpdateAvailable,
                std::cmp::Ordering::Greater => Status::Ahead,
            },
            _ => Status::UnknownVersion,
        }
    }
}

fn identity(app: &App) -> Vec<String> {
    let mut names = vec![app.name.clone()];
    if let Some(stem) = app.executable.file_stem().and_then(|s| s.to_str())
        && key(stem) != key(&app.name)
    {
        names.push(stem.to_owned());
    }
    names
}

#[derive(Default)]
struct Candidates {
    direct: bool,
    repos: Vec<String>,
    sponsors: Vec<String>,
    evidence: Vec<Evidence>,
}
impl Candidates {
    fn collect(&mut self, links: Links, source: &str) {
        for repo in links.repos {
            if !self.repos.iter().any(|s| s.eq_ignore_ascii_case(&repo)) {
                self.repos.push(repo.clone());
            }
            self.evidence.push(Evidence {
                source: source.into(),
                detail: repo,
            });
        }
        for owner in links.sponsors {
            if !self.sponsors.contains(&owner) {
                self.sponsors.push(owner.clone());
            }
            self.evidence.push(Evidence {
                source: format!("{source} sponsor"),
                detail: owner,
            });
        }
    }
}

fn candidates(app: &App, rules: &Rules) -> Candidates {
    let mut found = Candidates::default();
    let mut parse = |source: &str, raw: &str| {
        let mut links = Links::default();
        let _ = links.scan(raw.as_bytes(), rules);
        found.collect(links, source);
    };
    for (source, url) in &app.links {
        parse(source, url);
    }
    if app.mode != InstallMode::SingleBinaryCli {
        for file in version::MANIFESTS {
            let Some(data) = version::metadata(&app.directory().join(file)) else {
                continue;
            };
            for field in [
                "/repository/url",
                "/repository",
                "/homepage",
                "/html_url",
                "/url",
                "/publish/url",
            ] {
                if let Some(url) = data.pointer(field).and_then(|x| x.as_str()) {
                    if field == "/repository" && crate::source::valid_repo(url) {
                        parse(file, &format!("github.com/{url}"));
                    } else {
                        parse(file, url);
                    }
                }
            }
            if let (Some(owner), Some(repo)) = (data["owner"].as_str(), data["repo"].as_str())
                && data["provider"] == "github"
            {
                parse(file, &format!("github.com/{owner}/{repo}"));
            }
            if let Some(platforms) = data["platforms"].as_object() {
                for value in platforms.values() {
                    if let Some(url) = value["url"].as_str() {
                        parse(file, url);
                    }
                }
            }
        }
        if let Some(git) = read_small(&app.directory().join(".git/config")) {
            for line in git.lines() {
                if let Some((k, url)) = line.split_once('=')
                    && k.trim() == "url"
                {
                    parse(".git/config", url);
                }
            }
        }
    }
    if !found.repos.is_empty() {
        found.direct = true;
        return found;
    }

    let mut paths = vec![app.executable.clone()];
    if app.mode != InstallMode::SingleBinaryCli {
        for entry in fs::read_dir(app.directory())
            .into_iter()
            .flatten()
            .flatten()
        {
            let file = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if (file == "unins000.dat" || file.starts_with("license") || file.starts_with("readme"))
                && entry.file_type().is_ok_and(|t| t.is_file())
            {
                paths.push(entry.path());
            }
        }
    }
    for path in paths {
        let mut links = Links::default();
        if let Ok(f) = fs::File::open(&path)
            && links.scan(f, rules).is_ok()
        {
            found.collect(links, &path.file_name().unwrap().to_string_lossy());
        }
    }
    let keys: Vec<_> = identity(app).iter().map(|n| key(n)).collect();
    let matching = |r: &String| {
        r.split_once('/')
            .is_some_and(|(_, project)| keys.contains(&key(project)))
    };
    if !found.sponsors.is_empty() {
        found.repos.retain(|r| {
            r.split_once('/').is_some_and(|(owner, _)| {
                found.sponsors.iter().any(|s| s.eq_ignore_ascii_case(owner))
            })
        });
    } else if found.repos.iter().any(matching) {
        found.repos.retain(matching);
    } else if found.repos.len() > 5 {
        // Too many unrelated runtime/library URLs. Never query arbitrary owners en masse.
        found.repos.clear();
    }
    found
        .evidence
        .retain(|e| found.repos.contains(&e.detail) || found.sponsors.contains(&e.detail));
    found
}

async fn verify(
    report: &mut Report,
    found: Candidates,
    source: &dyn ReleaseSource,
) -> Result<(), String> {
    let names = identity(&report.app);
    let mut repos = found.repos;
    let direct = found.direct && repos.len() == 1 && found.sponsors.is_empty();
    if found.sponsors.len() > 2 || repos.len() > 16 {
        report.status = Status::NeedsConfirmation;
        report.note("Review", "Too many competing GitHub identities");
        return Ok(());
    }
    if !found.sponsors.is_empty() {
        let mut eligible = Vec::new();
        for owner in found.sponsors.iter().take(2) {
            let projects = source.repositories(owner).await?;
            let owned: Vec<_> = projects
                .into_iter()
                .filter(|r| {
                    r.split_once('/')
                        .is_some_and(|(o, _)| o.eq_ignore_ascii_case(owner))
                })
                .collect();
            let linked: Vec<_> = owned
                .iter()
                .filter(|r| repos.iter().any(|s| s.eq_ignore_ascii_case(r)))
                .cloned()
                .collect();
            if !linked.is_empty() {
                eligible.extend(linked);
            } else {
                let mut active = owned;
                active.sort_by_key(|r| {
                    !names
                        .iter()
                        .any(|name| key(r.split('/').next_back().unwrap()).contains(&key(name)))
                });
                eligible.extend(active.into_iter().take(8));
            }
            report.note("GitHub", format!("verified public projects of {owner}"));
        }
        repos = eligible;
    } else if repos.len() > 1 {
        // A same-name collision must be checked under each evidenced owner.
        let owners: BTreeSet<_> = repos
            .iter()
            .filter_map(|r| r.split_once('/').map(|(o, _)| o.to_ascii_lowercase()))
            .collect();
        let mut public = BTreeSet::new();
        for owner in owners {
            for project in source.repositories(&owner).await? {
                if project
                    .split_once('/')
                    .is_some_and(|(o, _)| o.eq_ignore_ascii_case(&owner))
                {
                    public.insert(project.to_ascii_lowercase());
                }
            }
        }
        repos.retain(|r| public.contains(&r.to_ascii_lowercase()));
        report.note("GitHub", "Checked competing owners' public projects");
    }
    let mut matches = vec![];
    let mut seen = BTreeSet::new();
    for repo in repos
        .into_iter()
        .filter(|r| seen.insert(r.to_ascii_lowercase()))
        .take(16)
    {
        let Some(release) = source.latest(&repo).await? else {
            if direct {
                report.status = Status::NoRelease;
            }
            continue;
        };
        let asset = names
            .iter()
            .find_map(|n| select_asset(n, report.app.mode, &release));
        if direct || asset.is_some() {
            matches.push((repo, release, asset));
        } else if report.repository.as_ref() == Some(&repo) {
            report.latest = Some(release.tag_name);
            report.status = Status::NoMatchingAsset;
        }
    }
    if matches.len() == 1 {
        let (repo, release, asset) = matches.pop().unwrap();
        report.apply(repo, release, asset);
    } else if !direct {
        report.note(
            "Review",
            if matches.is_empty() {
                "No verified asset"
            } else {
                "Multiple matching repositories"
            },
        );
        if report.status != Status::NoMatchingAsset {
            report.status = Status::NeedsConfirmation;
        }
    }
    Ok(())
}

pub async fn inspect(app: App, rules: &Rules, source: Option<&dyn ReleaseSource>) -> Report {
    let local = version::detect(&app).await;
    let mut found = candidates(&app, rules);
    let unique = found.repos.len() == 1 && found.sponsors.is_empty();
    let confidence = if !unique {
        Confidence::Low
    } else if found.direct {
        Confidence::High
    } else {
        Confidence::Medium
    };
    let mut report = Report {
        app,
        local,
        repository: unique.then(|| found.repos[0].clone()),
        latest: None,
        status: Status::Scanned,
        confidence,
        matched_asset: None,
        evidence: std::mem::take(&mut found.evidence),
        error: None,
    };
    if let Some(s) = source
        && let Err(err) = verify(&mut report, found, s).await
    {
        report.status = Status::Error;
        report.error = Some(err);
    }
    report
}
pub async fn inspect_all(
    apps: Vec<App>,
    rules: &Rules,
    source: Option<&dyn ReleaseSource>,
) -> Vec<Report> {
    stream::iter(apps)
        .map(|app| inspect(app, rules, source))
        .buffered(4)
        .collect()
        .await
}
