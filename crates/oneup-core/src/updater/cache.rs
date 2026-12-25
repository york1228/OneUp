//! Ordinary cleanup only visits job-UUID and saved. Rollback backups and
//! recovery installers have a separate lifetime.
use super::{AppPaths, StateStore, lock};
use crate::storage::Settings;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};
use uuid::Uuid;

#[derive(Debug, Serialize)]
pub struct CacheStatus {
    pub path: PathBuf,
    pub is_custom: bool,
    pub auto_clean: bool,
    pub size_bytes: u64,
    pub file_count: u64,
}
#[derive(Debug, Serialize)]
pub struct CleanResult {
    pub cleaned_bytes: u64,
    pub status: CacheStatus,
}

pub(crate) fn validate_path(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute()
            && !path
                .components()
                .any(|part| matches!(part, Component::ParentDir)),
        "请选择本机的绝对目录"
    );
    #[cfg(windows)]
    ensure!(
        matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_))),
        "请选择本机磁盘上的文件夹"
    );
    Ok(())
}
fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT includes junctions and mount points.
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.is_symlink()
}

pub(crate) fn directory(path: &Path, create: bool) -> Result<bool> {
    // Inspect existing ancestors before creating anything. Never follow a
    // user-provided junction, including one replacing the cache root.
    for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = match fs::symlink_metadata(dir) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if !create {
                    return Ok(false);
                }
                if let Err(e) = fs::create_dir(dir)
                    && e.kind() != io::ErrorKind::AlreadyExists
                {
                    return Err(e.into());
                }
                fs::symlink_metadata(dir)?
            }
            Err(e) => return Err(e.into()),
        };
        ensure!(
            !linked(&meta) && meta.is_dir(),
            "缓存路径不能是文件、链接或挂载点：{}",
            dir.display()
        );
    }
    Ok(true)
}
fn base(paths: &AppPaths, s: &Settings) -> PathBuf {
    s.download_cache_dir
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or_else(|| paths.tmp.clone())
}
pub(crate) fn root(paths: &AppPaths, s: &Settings) -> Result<PathBuf> {
    let path = base(paths, s).join(".oneup-cache");
    directory(&path, true).context("无法创建下载缓存目录")?;
    Ok(path)
}
pub fn open_dir(paths: &AppPaths, store: &StateStore) -> Result<PathBuf> {
    root(paths, &store.settings()?)
}

#[derive(Default)]
struct Usage {
    bytes: u64,
    files: u64,
    jobs: usize,
}
fn walk(dir: &Path, remove: bool, usage: &mut Usage) -> Result<()> {
    let meta = fs::symlink_metadata(dir)?;
    if linked(&meta) {
        return Ok(());
    }
    if meta.is_file() {
        if remove {
            fs::remove_file(dir)?;
        }
        usage.bytes += meta.len();
        usage.files += 1;
    } else if meta.is_dir() {
        for child in fs::read_dir(dir)? {
            let path = child?.path();
            if let Err(e) = walk(&path, remove, usage)
                && !missing(&e)
            {
                return Err(e);
            }
        }
        if remove
            && let Err(e) = fs::remove_dir(dir)
            && e.kind() != io::ErrorKind::DirectoryNotEmpty
        {
            return Err(e.into());
        }
    }
    Ok(())
}
fn missing(e: &anyhow::Error) -> bool {
    e.downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::NotFound)
}
fn visit(paths: &AppPaths, s: &Settings, remove: bool, include_saved: bool) -> Result<Usage> {
    let root = base(paths, s).join(".oneup-cache");
    let mut usage = Usage::default();
    if !directory(&root, false)? {
        return Ok(usage);
    }
    for item in fs::read_dir(&root)? {
        let entry = item?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let job = name
            .strip_prefix("job-")
            .is_some_and(|v| Uuid::parse_str(v).is_ok());
        if !(job || include_saved && name == "saved") {
            continue;
        }
        let path = entry.path();
        let meta = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            other => other?,
        };
        if !meta.is_dir() || linked(&meta) {
            continue;
        }
        if let Err(e) = walk(&path, remove, &mut usage)
            && !missing(&e)
        {
            return Err(e);
        }
        usage.jobs += usize::from(job);
    }
    Ok(usage)
}
fn inspect(paths: &AppPaths, s: &Settings) -> Result<CacheStatus> {
    let u = visit(paths, s, false, true)?;
    Ok(CacheStatus {
        path: base(paths, s),
        is_custom: s.download_cache_dir.is_some(),
        auto_clean: s.auto_clean_downloads,
        size_bytes: u.bytes,
        file_count: u.files,
    })
}
pub fn status(paths: &AppPaths, store: &StateStore) -> Result<CacheStatus> {
    inspect(paths, &store.settings()?)
}
pub fn save(
    paths: &AppPaths,
    store: &StateStore,
    dir: Option<String>,
    auto_clean: bool,
) -> Result<CacheStatus> {
    let _guard = lock(paths)?;
    if let Some(path) = &dir {
        validate_path(Path::new(path))?;
    }
    let s = Settings {
        download_cache_dir: dir,
        auto_clean_downloads: auto_clean,
        ..store.settings()?
    };
    let root = root(paths, &s)?;
    tempfile::NamedTempFile::new_in(&root)
        .context("无法写入下载缓存，请选择其他目录")?
        .close()?;
    let result = inspect(paths, &s)?;
    store.set_settings(&s)?;
    Ok(result)
}
pub fn clean(paths: &AppPaths, store: &StateStore) -> Result<CleanResult> {
    let _guard = lock(paths)?;
    let s = store.settings()?;
    let cleaned_bytes = visit(paths, &s, true, true)?.bytes;
    Ok(CleanResult {
        cleaned_bytes,
        status: inspect(paths, &s)?,
    })
}
pub fn sweep(paths: &AppPaths, store: &StateStore) -> Result<usize> {
    let _guard = lock(paths)?;
    super::rollback::expire(store)?;
    Ok(visit(paths, &store.settings()?, true, false)?.jobs)
}

fn fragment(value: &str) -> String {
    value
        .chars()
        .take(60)
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('.')
        .to_owned()
}
pub(crate) fn retain(
    root: &Path,
    package: &Path,
    app: &str,
    version: &str,
    asset: &str,
) -> Result<()> {
    let dest = root
        .join("saved")
        .join(format!("{}-{}", fragment(app), fragment(version)));
    directory(&dest, true)?;
    let ext = if asset.to_ascii_lowercase().ends_with(".tar.gz") {
        "tar.gz"
    } else if asset.to_ascii_lowercase().ends_with(".zip") {
        "zip"
    } else if asset.to_ascii_lowercase().ends_with(".msi") {
        "msi"
    } else {
        "exe"
    };
    // A separate copy keeps extraction and installation inside the job. Never
    // overwrite a previously saved download, including a link at that name.
    let mut file = tempfile::Builder::new()
        .prefix("package-")
        .suffix(&format!(".{ext}"))
        .tempfile_in(&dest)?;
    io::copy(&mut fs::File::open(package)?, &mut file)?;
    file.keep()?;
    Ok(())
}
pub(crate) fn finish(job: &Path) -> Result<u64> {
    let mut usage = Usage::default();
    directory(job, false)?;
    walk(job, true, &mut usage)?;
    ensure!(!job.try_exists()?, "临时目录含有链接，已跳过清理");
    if let Some(parent) = job.parent() {
        let _ = fs::remove_dir(parent);
    }
    Ok(usage.bytes)
}
