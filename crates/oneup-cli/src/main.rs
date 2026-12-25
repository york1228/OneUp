use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use comfy_table::{Table, presets::NOTHING};
use oneup_core::{
    InstallMode,
    resolver::{Confidence, Report, inspect_all, inspect_managed},
    scanner::{ScanOptions, discover, selected},
    source::{GitHubReleaseSource, ReleaseSource},
    storage::{AppPaths, ManagedApp, StateStore},
    updater::{self, Engine, NativeLauncher},
    version,
};
use std::path::PathBuf;

#[derive(Parser)]
#[command(version, about = "OneUp — One Updater Is All You Need")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    List {
        #[arg(long)]
        json: bool,
    },
    Add {
        #[arg(long)]
        repo: String,
        #[arg(long)]
        path: PathBuf,
        #[arg(long,value_parser=parse_mode)]
        mode: Option<InstallMode>,
        #[arg(long)]
        asset_pattern: Option<String>,
    },
    Update {
        app: String,
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        json: bool,
    },
    Export {
        #[arg(long)]
        out: PathBuf,
    },
    Import {
        #[arg(long = "in")]
        input: PathBuf,
    },
    /// Inspect local metadata without accessing GitHub
    Scan(Filter),
    /// Verify GitHub repositories and check stable releases
    Check {
        #[command(flatten)]
        filter: Filter,
        /// GitHub PAT (prefer GITHUB_TOKEN to avoid shell history)
        #[arg(long)]
        token: Option<String>,
        /// Save high-confidence matches and refresh known versions
        #[arg(long)]
        persist: bool,
    },
}
#[derive(Args)]
struct Filter {
    /// Additional app folders or parent directories
    #[arg(long, value_delimiter = ',')]
    dirs: Vec<PathBuf>,
    /// Restrict discovery to app names
    #[arg(long, value_delimiter = ',')]
    only: Vec<String>,
    #[arg(long)]
    json: bool,
}
fn table(reports: &[Report]) {
    let mut t = Table::new();
    t.load_preset(NOTHING).set_header([
        "App",
        "Mode",
        "Local (source)",
        "GitHub Repo",
        "Latest",
        "Status",
        "Confidence",
        "Matched Asset",
        "Evidence",
    ]);
    for r in reports {
        let mut evidence: Vec<_> = r
            .evidence
            .iter()
            .map(|x| format!("{} {}", x.source, x.detail))
            .collect();
        evidence.extend(r.app.updater_hints.iter().cloned());
        evidence.extend(r.error.iter().cloned());
        t.add_row([
            r.app.name.clone(),
            format!("{:?}", r.app.mode),
            r.local
                .as_ref()
                .map(|v| format!("{} ({})", v.normalized, v.source))
                .unwrap_or_else(|| "-".into()),
            r.repository.as_deref().unwrap_or("-").into(),
            r.latest.as_deref().unwrap_or("-").into(),
            format!("{:?}", r.status),
            format!("{:?}", r.confidence),
            r.matched_asset.as_deref().unwrap_or("-").into(),
            evidence.join("\n"),
        ]);
    }
    println!("{t}");
}
fn parse_mode(s: &str) -> Result<InstallMode, String> {
    match s.to_ascii_lowercase().replace('-', "").as_str() {
        "userinstaller" | "user" => Ok(InstallMode::UserInstaller),
        "systeminstaller" | "system" => Ok(InstallMode::SystemInstaller),
        "portable" => Ok(InstallMode::Portable),
        "singlebinarycli" | "cli" => Ok(InstallMode::SingleBinaryCli),
        _ => Err("Expected user, system, portable or cli".into()),
    }
}
fn source(store: &StateStore, token: Option<String>) -> Result<GitHubReleaseSource> {
    let token = token.or_else(|| std::env::var("GITHUB_TOKEN").ok());
    #[cfg(windows)]
    let token = match token {
        Some(t) => Some(t),
        None => {
            use oneup_core::storage::{SecretStore, WindowsSecrets};
            WindowsSecrets.github_token()?
        }
    };
    GitHubReleaseSource::configured(token, Some(store.clone()), &store.settings()?.proxy)
        .map_err(anyhow::Error::msg)
}

#[tokio::main]
async fn main() -> Result<()> {
    let command = Cli::parse().command;
    let paths = AppPaths::standard()?;
    let store = StateStore::open(&paths)?;
    if let Err(e) = updater::sweep(&paths, &store) {
        eprintln!("Cleanup deferred: {e}");
    }
    match command {
        Command::Scan(filter) => scan(&store, filter, None, false).await?,
        Command::Check {
            filter,
            token,
            persist,
        } => scan(&store, filter, Some(source(&store, token)?), persist).await?,
        Command::List { json } => {
            let apps = store.apps()?;
            if json {
                println!("{}", serde_json::to_string_pretty(&apps)?);
            } else {
                for a in apps {
                    if let Some(w) = &a.watch {
                        println!(
                            "{}  {}  WatchOnly  {}  {}",
                            a.id, a.name, a.repository, w.latest_version
                        );
                        continue;
                    }
                    println!(
                        "{}  {}  {:?}  {}  {}",
                        a.id,
                        a.name,
                        a.mode,
                        a.repository,
                        a.executable.display()
                    );
                }
            }
        }
        Command::Add {
            repo,
            path,
            mode,
            asset_pattern,
        } => {
            let (exe, mode) = selected(&path, mode)?;
            let name = exe.file_stem().unwrap().to_string_lossy().into_owned();
            let mut app = ManagedApp::new(name, exe, mode, repo)?;
            app.asset_pattern = asset_pattern;
            app.last_known_version = version::detect(&app.as_app()).await.map(|v| v.normalized);
            store.save(&app)?;
            println!("Added {} ({:?}) {}", app.name, app.mode, app.id);
        }
        Command::Export { out } => {
            use std::io::Write;
            let content = store.export()?;
            std::fs::File::create_new(out)?.write_all(content.as_bytes())?;
        }
        Command::Import { input } => store.import(&std::fs::read_to_string(input)?)?,
        Command::Update { app, dry_run, json } => {
            let mut matches = store.apps()?.into_iter().filter(|a| {
                a.watch.is_none() && (a.id == app || a.name.eq_ignore_ascii_case(&app))
            });
            let mut a = matches
                .next()
                .context("No managed app with that name or ID")?;
            ensure!(matches.next().is_none(), "Ambiguous name, use an ID");
            let release = source(&store, None)?
                .release(&a.repository, a.include_prerelease)
                .await
                .map_err(anyhow::Error::msg)?
                .context("No release")?;
            if dry_run {
                if let Some(v) = version::detect(&a.as_app()).await {
                    a.last_known_version = Some(v.normalized);
                }
                let p = updater::plan(&a, &release)?;
                if json {
                    println!("{}", serde_json::to_string_pretty(&p)?);
                } else {
                    println!(
                        "Dry run: {} {:?} -> {} using {} ({:?}, elevated={})",
                        p.target.display(),
                        p.from_version,
                        p.to_version,
                        p.asset,
                        p.mode,
                        p.elevated
                    );
                }
            } else {
                Engine::new(&paths, &store, &NativeLauncher)?
                    .update(&a, &release, &|event| {
                        if json {
                            println!("{}", serde_json::to_string(&event).unwrap());
                        } else {
                            println!("{event:?}");
                        }
                    })
                    .await?;
            }
        }
    }
    Ok(())
}

async fn scan(
    store: &StateStore,
    filter: Filter,
    client: Option<GitHubReleaseSource>,
    persist: bool,
) -> Result<()> {
    let settings = store.settings()?;
    let ignored = store.ignored()?;
    let bindings = store.apps()?;
    let mut options = ScanOptions {
        only: filter.only,
        ..Default::default()
    };
    options.directories.extend(settings.scan_roots);
    options.directories.extend(filter.dirs);
    let mut apps = discover(&options);
    let same = |l: &std::path::Path, r: &std::path::Path| {
        l.as_os_str().eq_ignore_ascii_case(r.as_os_str())
    };
    let mut managed = vec![];
    if let Some(c) = &client {
        for a in bindings.iter().filter(|a| a.watch.is_none()) {
            let app = if let Some(idx) = apps
                .iter()
                .position(|app| same(&app.executable, &a.executable))
            {
                let mut app = apps.remove(idx);
                app.name = a.name.clone();
                app.mode = a.mode;
                app
            } else if options.only.is_empty()
                || options.only.iter().any(|s| s.eq_ignore_ascii_case(&a.name))
            {
                a.as_app()
            } else {
                continue;
            };
            managed.push(inspect_managed(a, app, c).await);
        }
    }
    apps.retain(|app| {
        let path = app.executable.to_string_lossy();
        !ignored.iter().any(|s| {
            s.eq_ignore_ascii_case(&app.name)
                || s.eq_ignore_ascii_case(&path)
                || s.eq_ignore_ascii_case(&app.directory().to_string_lossy())
        }) && !settings.exclude_patterns.iter().any(|s| {
            let pattern = glob::Pattern::new(&s.to_lowercase()).unwrap();
            pattern.matches(&path.to_lowercase()) || pattern.matches(&app.name.to_lowercase())
        })
    });
    let mut reports = inspect_all(
        apps,
        &options.rules,
        client.as_ref().map(|c| c as &dyn ReleaseSource),
    )
    .await;
    reports.extend(managed);
    if persist {
        for r in &reports {
            if r.confidence != Confidence::High || r.matched_asset.is_none() {
                continue;
            }
            let Some(repo) = &r.repository else { continue };
            let mut a = if let Some(a) = bindings
                .iter()
                .find(|a| same(&a.executable, &r.app.executable))
            {
                a.clone()
            } else {
                let mut a = ManagedApp::new(
                    r.app.name.clone(),
                    r.app.executable.clone(),
                    r.app.mode,
                    repo.clone(),
                )?;
                a.verified = false;
                a.evidence = r
                    .evidence
                    .iter()
                    .map(|e| (e.source.clone(), e.detail.clone()))
                    .collect();
                if a.mode == InstallMode::SingleBinaryCli {
                    a.asset_pattern = r.matched_asset.as_ref().map(|s| glob::Pattern::escape(s));
                }
                a
            };
            if let Some(v) = &r.local {
                a.last_known_version = Some(v.normalized.clone());
            }
            store.save(&a)?;
        }
    }
    if filter.json {
        println!("{}", serde_json::to_string_pretty(&reports)?);
    } else {
        table(&reports);
    }
    if let Some(n) = client.and_then(|c| c.remaining()) {
        eprintln!("GitHub requests remaining: {n}");
    }
    Ok(())
}
