use super::*;
use glob::Pattern;
use std::{
    collections::HashSet,
    io::{self, Read},
    path::Component,
    process::{Command, Stdio},
};
use tempfile::TempDir;

fn regular(path: &Path) -> Result<bool> {
    let m = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        other => other?,
    };
    ensure!(!m.is_symlink(), "Refusing symlink {}", path.display());
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            m.file_attributes() & 0x400 == 0,
            "Refusing reparse point {}",
            path.display()
        );
    }
    Ok(true)
}

fn safe_name(path: &Path) -> Result<()> {
    ensure!(
        path.file_name().is_some() && path.components().all(|c| matches!(c, Component::Normal(_))),
        "Unsafe archive path"
    );
    for part in path.iter() {
        let s = part.to_str().context("Invalid filename")?;
        let base = s.split('.').next().unwrap().trim().to_ascii_uppercase();
        ensure!(
            !s.contains([':', '\\', '*', '?', '<', '>', '"', '|', '~'])
                && !s.ends_with([' ', '.'])
                && !matches!(
                    base.as_str(),
                    "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
                )
                && !((base.starts_with("COM") || base.starts_with("LPT"))
                    && base.chars().count() == 4
                    && base.ends_with(|c: char| c.is_numeric())),
            "Unsafe Windows filename {s}"
        );
    }
    Ok(())
}

// Stage under numeric names. No archive path, link or file mode controls extraction.
type Staged = Vec<(PathBuf, PathBuf)>;
fn unpack(package: &Path, asset: &str, app: &ManagedApp) -> Result<Staged> {
    let target = app.executable.file_name().unwrap();
    if asset.to_lowercase().ends_with(".exe") {
        return Ok(vec![(target.into(), package.into())]);
    }
    let mut files = Staged::new();
    let mut remaining = 4_u64 * 1024 * 1024 * 1024;
    let cli = app.mode == InstallMode::SingleBinaryCli;
    let mut extract = |path: PathBuf, source: &mut dyn Read| -> Result<()> {
        safe_name(&path)?;
        if cli && !path.file_name().unwrap().eq_ignore_ascii_case(target) {
            return Ok(());
        }
        let staged = package.with_file_name(format!("stage-{}", files.len()));
        let mut out = File::create_new(&staged)?;
        let n = io::copy(&mut source.take(remaining + 1), &mut out)?;
        remaining = remaining.checked_sub(n).context("Archive exceeds 4 GiB")?;
        files.push((path, staged));
        Ok(())
    };
    let f = File::open(package)?;
    if asset.to_lowercase().ends_with(".zip") {
        let mut archive = zip::ZipArchive::new(f)?;
        ensure!(archive.len() <= 50000, "Too many entries");
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            ensure!(!entry.is_symlink(), "Archive contains symlink");
            extract(entry.name().replace('\\', "/").into(), &mut entry)?;
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(f));
        for (i, entry) in archive.entries()?.enumerate() {
            ensure!(i < 50000, "Too many entries");
            let mut e = entry?;
            if e.header().entry_type().is_dir() {
                continue;
            }
            ensure!(e.header().entry_type().is_file(), "Unexpected tar entry");
            let path = e
                .path()?
                .components()
                .filter(|c| !matches!(c, Component::CurDir))
                .collect();
            extract(path, &mut e)?;
        }
    }
    if cli {
        ensure!(files.len() == 1, "Missing or ambiguous CLI executable");
        files[0].0 = target.into();
    } else {
        let root = files
            .first()
            .context("Empty archive")?
            .0
            .components()
            .next()
            .unwrap()
            .as_os_str()
            .to_owned();
        if files
            .iter()
            .all(|(p, _)| p.starts_with(&root) && p.components().count() > 1)
        {
            for (path, _) in &mut files {
                *path = path.strip_prefix(&root)?.into();
            }
        }
        let patterns = [
            "portable.ini",
            "*.ini",
            "config",
            "data",
            "userdata",
            "settings.json",
        ]
        .into_iter()
        .chain(app.preserve_patterns.iter().map(String::as_str))
        .map(|s| Pattern::new(&s.replace('\\', "/").trim_end_matches('/').to_lowercase()))
        .collect::<Result<Vec<_>, _>>()?;
        files.retain(|(path, _)| {
            !path.ancestors().any(|p| {
                let s = p.to_string_lossy().replace('\\', "/").to_lowercase();
                patterns.iter().any(|pattern| {
                    pattern.matches(&s) || pattern.matches(s.rsplit('/').next().unwrap())
                })
            })
        });
        ensure!(
            files
                .iter()
                .any(|(p, staged)| p.as_os_str().eq_ignore_ascii_case(target)
                    && staged.metadata().is_ok_and(|m| m.len() > 0)),
            "Missing portable executable"
        );
    }
    let mut seen = HashSet::new();
    for (rel, _) in &files {
        ensure!(
            seen.insert(rel.to_string_lossy().to_lowercase()),
            "Duplicate path"
        );
        let mut path = app.install_path.clone();
        for part in rel.iter() {
            path.push(part);
            regular(&path)?;
        }
    }
    Ok(files)
}

struct Transaction {
    backup: Option<TempDir>,
    changes: Vec<(PathBuf, Option<PathBuf>)>,
    created: Vec<PathBuf>,
}
impl Transaction {
    fn new(root: &Path) -> Result<Self> {
        Ok(Self {
            backup: Some(
                tempfile::Builder::new()
                    .prefix(".oneup-backup-")
                    .tempdir_in(root)?,
            ),
            changes: vec![],
            created: vec![],
        })
    }
    fn replace(&mut self, root: &Path, files: Staged) -> Result<()> {
        for (rel, staged) in files {
            let mut path = root.to_owned();
            for part in rel.parent().unwrap().iter() {
                path.push(part);
                if !regular(&path)? {
                    fs::create_dir(&path)?;
                    self.created.push(path.clone());
                }
            }
            let dest = root.join(rel);
            let old = if regular(&dest)? {
                ensure!(dest.is_file(), "Refusing to replace directory");
                let backup = self
                    .backup
                    .as_ref()
                    .unwrap()
                    .path()
                    .join(self.changes.len().to_string());
                fs::rename(&dest, &backup)?;
                Some(backup)
            } else {
                None
            };
            self.changes.push((dest.clone(), old));
            let mut out = File::create_new(&dest)?;
            io::copy(&mut File::open(staged)?, &mut out)?;
            out.sync_all()?;
            #[cfg(unix)]
            if dest.extension().is_some_and(|s| s == "exe") {
                use std::os::unix::fs::PermissionsExt;
                out.set_permissions(fs::Permissions::from_mode(0o755))?;
            }
        }
        Ok(())
    }
    fn rollback(&mut self) -> Result<()> {
        let Some(backup) = self.backup.take() else {
            return Ok(());
        };
        let mut errors = vec![];
        for (dest, old) in self.changes.iter().rev() {
            let result = if let Some(path) = old {
                fs::rename(path, dest)
            } else {
                fs::remove_file(dest)
            };
            if let Err(e) = result
                && (old.is_some() || e.kind() != io::ErrorKind::NotFound)
            {
                errors.push(format!("{}: {e}", dest.display()));
            }
        }
        for dir in self.created.iter().rev() {
            if let Err(e) = fs::remove_dir(dir) {
                errors.push(e.to_string());
            }
        }
        if !errors.is_empty() {
            bail!(
                "Rollback incomplete, recover from {}: {errors:?}",
                backup.keep().display()
            )
        }
        backup.close()?;
        Ok(())
    }
}
impl Drop for Transaction {
    fn drop(&mut self) {
        let _ = self.rollback();
    }
}

pub(super) struct FileStrategy;
#[async_trait::async_trait]
impl UpdaterStrategy for FileStrategy {
    async fn apply(
        &self,
        engine: &Engine<'_>,
        a: &ManagedApp,
        p: &UpdatePlan,
        package: &Path,
        emit: &Progress<'_>,
    ) -> Result<String> {
        ensure!(
            regular(&a.install_path)? && regular(&a.executable)? && a.executable.is_file(),
            "Missing target"
        );
        let staged = unpack(package, &p.asset, a)?;
        #[cfg(windows)]
        let running =
            a.mode == InstallMode::Portable && windows::stop(a, engine.close_timeout, emit).await?;
        #[cfg(not(windows))]
        let running = false;
        emit(Event::BackingUp);
        let mut tx = Transaction::new(&a.install_path)?;
        emit(Event::Installing);
        let result = async {
            tx.replace(&a.install_path, staged)?;
            emit(Event::VerifyingInstall);
            verify(a, p).await
        }
        .await;
        if let Err(e) = result {
            tx.rollback()
                .with_context(|| format!("Update failed: {e:#}"))?;
            return Err(UpdateError::RolledBack(format!("{e:#}")).into());
        }
        let mut message = format!("Verified, was_running={running}");
        if let Err(e) = tx.backup.take().unwrap().close() {
            message.push_str(&format!(", backup cleanup failed: {e}"));
        }
        if running && engine.relaunch {
            let mut cmd = Command::new(&a.executable);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x00000008 | 0x00000200);
            }
            if let Err(e) = cmd
                .current_dir(&a.install_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                message.push_str(&format!(", relaunch failed: {e}"));
            }
        }
        Ok(message)
    }
}
