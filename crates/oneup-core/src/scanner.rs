use crate::{InstallMode, key, read_small, rules::Rules};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize)]
pub struct App {
    pub name: String,
    pub executable: PathBuf,
    pub mode: InstallMode,
    pub updater_hints: Vec<String>,
    #[serde(skip)]
    pub(crate) links: Vec<(String, String)>,
    #[serde(skip)]
    pub(crate) display_version: Option<String>,
    #[serde(skip)]
    pub(crate) trusted_cli: bool,
}
impl App {
    pub fn directory(&self) -> &Path {
        self.executable.parent().expect("absolute executable path")
    }
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub directories: Vec<PathBuf>,
    pub cli_dirs: Vec<PathBuf>,
    /// Only explicit absolute paths may be probed with --version.
    pub trusted_cli: Vec<PathBuf>,
    pub only: Vec<String>,
    pub rules: Rules,
    pub registry: bool,
}
impl Default for ScanOptions {
    fn default() -> Self {
        let mut directories = Vec::new();
        let mut cli_dirs = Vec::new();
        let mut trusted_cli = Vec::new();
        if let Some(home) = env::var_os("USERPROFILE") {
            let home = PathBuf::from(home);
            directories.push(home.join("Apps"));
            let bin = home.join(".local/bin");
            trusted_cli.push(bin.join("rtk.exe"));
            cli_dirs.push(bin);
        }
        Self {
            directories,
            cli_dirs,
            trusted_cli,
            only: vec![],
            rules: Rules::default(),
            registry: true,
        }
    }
}

struct Record {
    uninstall: Option<String>,
    name: String,
    dir: PathBuf,
    icon: Option<PathBuf>,
    mode: InstallMode,
    links: Vec<(String, String)>,
    version: Option<String>,
}
#[cfg(windows)]
fn registry() -> Vec<Record> {
    use winreg::{RegKey, enums::*};
    let mut records = Vec::new();
    for (hive, mode) in [
        (HKEY_CURRENT_USER, InstallMode::UserInstaller),
        (HKEY_LOCAL_MACHINE, InstallMode::SystemInstaller),
    ] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(root) = RegKey::predef(hive).open_subkey_with_flags(
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
                KEY_READ | view,
            ) else {
                continue;
            };
            for id in root.enum_keys().flatten() {
                let Ok(item) = root.open_subkey_with_flags(id, KEY_READ | view) else {
                    continue;
                };
                let get = |key: &str| {
                    item.get_value::<String, _>(key)
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                };
                let Some(name) = get("DisplayName") else {
                    continue;
                };
                let icon = get("DisplayIcon")
                    .map(|s| {
                        PathBuf::from(s.split(',').next().unwrap_or("").trim().trim_matches('"'))
                    })
                    .filter(|p| is_exe(p));
                let Some(dir) = get("InstallLocation")
                    .map(|s| PathBuf::from(s.trim().trim_matches('"')))
                    .or_else(|| Some(icon.as_ref()?.parent()?.to_owned()))
                else {
                    continue;
                };
                let links = ["URLInfoAbout", "HelpLink"]
                    .into_iter()
                    .filter_map(|k| Some((k.into(), get(k)?)))
                    .collect();
                records.push(Record {
                    uninstall: get("UninstallString"),
                    name,
                    dir,
                    icon,
                    mode,
                    links,
                    version: get("DisplayVersion"),
                });
            }
        }
    }
    records
}
#[cfg(not(windows))]
fn registry() -> Vec<Record> {
    vec![]
}

/// Match the actual installation and hive. A similar display name alone must
/// never be allowed to select an uninstaller.
pub(crate) fn uninstall_command(app: &crate::storage::ManagedApp) -> Option<String> {
    let same = |p: &Path, q: &Path| {
        p.components()
            .map(|c| c.as_os_str().to_ascii_lowercase())
            .eq(q.components().map(|c| c.as_os_str().to_ascii_lowercase()))
    };
    let mut records = registry().into_iter().filter(|r| {
        r.mode == app.mode
            && same(&r.dir, &app.install_path)
            && (r.icon.as_ref().is_some_and(|p| same(p, &app.executable))
                || key(&r.name) == key(&app.name))
    });
    let command = records.next()?.uninstall?;
    records.next().is_none().then_some(command)
}

fn label(p: &Path) -> &str {
    p.file_name().and_then(|s| s.to_str()).unwrap_or_default()
}
fn stem(p: &Path) -> &str {
    p.file_stem().and_then(|s| s.to_str()).unwrap_or_default()
}
fn is_exe(p: &Path) -> bool {
    let n = stem(p).to_ascii_lowercase();
    p.extension().is_some_and(|s| s.eq_ignore_ascii_case("exe"))
        && !n.starts_with("unins")
        && !n.starts_with("setup")
        && !n.ends_with("-setup")
        && !n.ends_with("updater")
}

/// Resolve an explicitly selected executable or an unambiguous directory.
pub fn selected(path: &Path, mode: Option<InstallMode>) -> std::io::Result<(PathBuf, InstallMode)> {
    let mut path = std::path::absolute(path)?;
    if path.is_dir() {
        let mut choices = entries(&path)
            .into_iter()
            .filter(|p| p.is_file() && is_exe(p));
        path = choices
            .next()
            .ok_or_else(|| std::io::Error::other("No executable found"))?;
        if choices.next().is_some() {
            return Err(std::io::Error::other(
                "Multiple executables, specify the main .exe",
            ));
        }
    }
    if !path.is_file() {
        return Err(std::io::Error::other("Missing executable"));
    }
    let dir = path.parent().unwrap();
    let mode = mode.unwrap_or_else(|| {
        if dir.join("portable.ini").is_file() {
            return InstallMode::Portable;
        }
        if let Some(r) = registry().into_iter().find(|r| {
            r.dir == dir && primary(dir, &r.name, r.icon.as_deref()).as_ref() == Some(&path)
        }) {
            return r.mode;
        }
        if label(dir).eq_ignore_ascii_case("bin") {
            InstallMode::SingleBinaryCli
        } else {
            InstallMode::Portable
        }
    });
    Ok((path, mode))
}
fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_symlink()))
        .map(|e| e.path())
        .collect();
    paths.sort();
    paths
}
fn primary(dir: &Path, name: &str, icon: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = icon.filter(|p| p.parent() == Some(dir) && p.is_file()) {
        return Some(p.to_owned());
    }
    let mut exes: Vec<_> = entries(dir)
        .into_iter()
        .filter(|p| is_exe(p) && p.is_file())
        .collect();
    let wanted = key(name);
    let folder = key(label(dir));
    exes.sort_by_key(|p| {
        let id = key(stem(p));
        (
            id != wanted,
            id != folder,
            std::cmp::Reverse(p.metadata().map(|m| m.len()).unwrap_or_default()),
        )
    });
    exes.into_iter().next()
}

pub(crate) fn hints(app: &App, rules: &Rules) -> Vec<String> {
    if app.mode == InstallMode::SingleBinaryCli {
        return vec![];
    }
    let mut dirs = vec![app.directory().to_owned()];
    let id = key(&app.name);
    let config = rules.config_dirs.get(&id).unwrap_or(&app.name);
    if Path::new(config).components().count() == 1
        && !config.contains(['/', '\\', ':'])
        && config != ".."
    {
        for root in ["APPDATA", "LOCALAPPDATA"]
            .into_iter()
            .filter_map(env::var_os)
        {
            dirs.push(PathBuf::from(root).join(config));
        }
    }
    let mut result = Vec::new();
    for dir in dirs {
        for file in ["settings.json", "update-state.json", "preferences.json"] {
            let Some(text) = read_small(&dir.join(file)) else {
                continue;
            };
            let Ok(serde_json::Value::Object(obj)) = serde_json::from_str(&text) else {
                continue;
            };
            let before = result.len();
            for (k, v) in obj {
                if (key(&k).contains("update") || key(&k) == "autocheck") && v.is_boolean() {
                    result.push(format!("{file} {k}={v}"));
                }
            }
            if result.len() == before && file == "update-state.json" {
                result.push(format!("{file} present"));
            }
        }
    }
    result
}
fn allowed(dir: &Path, rules: &Rules) -> bool {
    dir.is_absolute()
        && !dir.to_string_lossy().starts_with(r"\\")
        && !dir.ancestors().any(|d| rules.excluded(label(d)))
}

pub fn discover(options: &ScanOptions) -> Vec<App> {
    let mut apps = BTreeMap::new();
    let only: Vec<_> = options.only.iter().map(|n| key(n)).collect();
    let wanted = |n: &str| only.is_empty() || only.contains(&key(n));
    let mut add = |path: PathBuf, mut mode: InstallMode, record: Option<Record>| {
        let name = record.as_ref().map(|r| r.name.clone()).unwrap_or_else(|| {
            if mode == InstallMode::Portable
                && key(label(path.parent().unwrap())) == key(stem(&path))
            {
                label(path.parent().unwrap()).to_owned()
            } else {
                stem(&path).to_owned()
            }
        });
        if !(wanted(&name) || wanted(stem(&path))) || options.rules.excluded(&name) {
            return;
        }
        let id = path.to_string_lossy().replace('/', "\\").to_lowercase();
        if apps.contains_key(&id) {
            return;
        }
        if path.parent().unwrap().join("portable.ini").is_file() {
            mode = InstallMode::Portable;
        }
        let trusted_cli =
            options.trusted_cli.contains(&path) && path.is_absolute() && !path.is_symlink();
        let (links, display_version) = record.map(|r| (r.links, r.version)).unwrap_or_default();
        let mut app = App {
            name,
            executable: path,
            mode,
            links,
            display_version,
            trusted_cli,
            updater_hints: vec![],
        };
        app.updater_hints = hints(&app, &options.rules);
        apps.insert(id, app);
    };
    if options.registry {
        for r in registry() {
            if !allowed(&r.dir, &options.rules)
                || !(wanted(&r.name)
                    || wanted(label(&r.dir))
                    || r.icon.as_ref().is_some_and(|p| wanted(stem(p))))
            {
                continue;
            }
            if let Some(p) = primary(&r.dir, &r.name, r.icon.as_deref()) {
                add(p, r.mode, Some(r));
            }
        }
    }
    for root in options.cli_dirs.iter().chain(&options.directories) {
        let Ok(dir) = std::path::absolute(root) else {
            continue;
        };
        if !allowed(&dir, &options.rules) {
            continue;
        }
        let cli = options.cli_dirs.contains(root) || label(&dir).eq_ignore_ascii_case("bin");
        if cli {
            for p in entries(&dir) {
                if is_exe(&p) && p.is_file() {
                    add(p, InstallMode::SingleBinaryCli, None);
                }
            }
            continue;
        }
        let mut dirs = entries(&dir);
        if dir.parent().is_some() {
            dirs.push(dir);
        }
        for folder in dirs {
            if !allowed(&folder, &options.rules) || !folder.is_dir() {
                continue;
            }
            if let Some(p) = primary(&folder, label(&folder), None) {
                add(p, InstallMode::Portable, None);
            }
        }
    }
    let mut result: Vec<_> = apps.into_values().collect();
    result.retain(|a| !label(&a.executable).eq_ignore_ascii_case("oneup-desktop.exe"));
    result.sort_by_key(|a| key(&a.name));
    result
}
