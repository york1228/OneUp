//! One undo per managed app. The update lock serializes publication, restore
//! and cleanup. An interrupted update never overwrites a live payload.
use super::*;
use crate::{
    source::GitHubReleaseSource,
    storage::{Prepared, RollbackRecord},
};
use sha2::{Digest, Sha256};
use std::io::{self, Write};

mod packages;

const RETENTION: i64 = 14 * 24 * 60 * 60;

#[derive(Debug, Serialize)]
pub struct Info {
    pub from_version: String,
    pub expires_at: i64,
    pub generation: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupItem {
    pub app_id: String,
    pub app_name: String,
    pub from_version: String,
    pub to_version: String,
    pub size_bytes: u64,
    pub expires_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Usage {
    pub app_count: usize,
    pub size_bytes: u64,
    pub items: Vec<BackupItem>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "status")]
pub enum RollbackResult {
    Completed {
        version: String,
    },
    ConfirmUninstall {
        installer: PathBuf,
        confirmation: String,
    },
    Interrupted {
        installer: PathBuf,
        reason: String,
    },
}

pub(super) fn sha256(path: &Path) -> Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

fn atomic_manifest(dir: &Path, record: &RollbackRecord) -> Result<()> {
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&serde_json::to_vec(record)?)?;
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join("manifest.json"))?;
    Ok(())
}

impl RollbackRecord {
    pub(super) fn pending(a: &ManagedApp, p: &UpdatePlan, package: &Path) -> Result<Self> {
        let from_version = p
            .from_version
            .as_deref()
            .and_then(normalize)
            .context("无法识别原版本，未继续更新")?
            .to_string();
        // Imported ids are not necessarily UUIDs. Never interpret one as a path.
        files::safe_name(Path::new(&a.id))?;
        ensure!(Path::new(&a.id).components().count() == 1, "软件标识无效");
        let root = package
            .parent()
            .and_then(Path::parent)
            .context("下载目录无效")?;
        Ok(Self {
            generation: Uuid::new_v4().to_string(),
            app_id: a.id.clone(),
            directory: root.join("rollback").join(&a.id),
            executable: a.executable.clone(),
            mode: a.mode,
            repository: a.repository.clone(),
            asset_pattern: a.asset_pattern.clone(),
            asset_rule: a.asset_rule.clone(),
            asset: p.asset.clone(),
            tag_hint: format!("v{from_version}"),
            from_version,
            to_version: p.to_version.clone(),
            uninstall: None,
            created_at: now(),
            files: vec![],
        })
    }

    pub(super) fn payload(&self) -> PathBuf {
        self.directory.join("payload").join(&self.generation)
    }

    fn installer(&self) -> bool {
        matches!(
            self.mode,
            InstallMode::UserInstaller | InstallMode::SystemInstaller
        )
    }

    fn exists(&self) -> Result<bool> {
        let dir = &self.directory;
        ensure!(
            dir.is_absolute()
                && dir.ends_with(
                    Path::new(".oneup-cache")
                        .join("rollback")
                        .join(&self.app_id)
                )
                && dir.file_name() == Some(self.app_id.as_ref())
                && Uuid::parse_str(&self.generation).is_ok(),
            "回退备份目录无效"
        );
        cache::directory(dir, false)
    }

    fn matches(&self, a: &ManagedApp) -> bool {
        a.verified
            && a.id == self.app_id
            && a.mode == self.mode
            && a.executable == self.executable
            && a.repository == self.repository
            && a.executable.is_file()
            && self.created_at.saturating_add(RETENTION) > now()
    }

    fn check(&self) -> Result<()> {
        let manifest = self.directory.join("manifest.json");
        ensure!(
            self.exists()?
                && files::regular(&manifest)?
                && fs::read(manifest)? == serde_json::to_vec(self)?,
            "回退备份已丢失或损坏"
        );
        if !self.installer() {
            ensure!(!self.files.is_empty(), "回退备份为空");
            for item in &self.files {
                files::safe_name(&item.path)?;
                if item.sha256.is_some() {
                    let path = self.payload().join(&item.path);
                    ensure!(
                        cache::directory(path.parent().unwrap(), false)?
                            && files::regular(&path)?
                            && path.is_file(),
                        "回退备份不完整"
                    );
                }
            }
        }
        Ok(())
    }

    /// Publish immutable payloads by generation. SQLite is the authority for
    /// which generation can run. Keep the old files until both writes succeed.
    pub(super) fn publish(mut self, store: &StateStore, package: &Path) -> Result<()> {
        let previous = store.rollback_record(&self.app_id)?;
        self.created_at = now();
        cache::directory(&self.directory, true)?;
        if !self.installer() {
            cache::directory(&self.directory.join("payload"), true)?;
            fs::rename(package.with_file_name("snapshot"), self.payload())?;
        }
        if let Err(e) =
            atomic_manifest(&self.directory, &self).and_then(|()| store.publish_rollback(&self))
        {
            let _ = self.clean();
            if let Some(old) = previous.filter(|r| r.directory == self.directory) {
                cache::directory(&old.directory, true)?;
                atomic_manifest(&old.directory, &old)?;
            }
            return Err(e);
        }
        if let Some(old) = previous {
            let _ = old.clean();
        }
        Ok(())
    }

    fn clean(&self) -> Result<()> {
        if !self.exists()? {
            return Ok(());
        }
        if !self.installer() && cache::directory(&self.payload(), false)? {
            cache::finish(&self.payload())?;
        }
        // A successor may share the directory. Never remove its manifest.
        let manifest = self.directory.join("manifest.json");
        if files::regular(&manifest)? && fs::read(&manifest)? == serde_json::to_vec(self)? {
            fs::remove_file(manifest)?;
        }
        let _ = fs::remove_dir(&self.directory);
        let _ = fs::remove_dir(self.directory.parent().unwrap());
        Ok(())
    }

    pub(super) fn complete(
        &self,
        store: &StateStore,
        actual: &str,
        started_at: i64,
        installer: Option<&str>,
    ) -> Result<()> {
        let activity = History {
            app_id: self.app_id.clone(),
            from_version: Some(self.to_version.clone()),
            to_version: actual.into(),
            asset_name: installer.unwrap_or("本地备份").into(),
            checksum_status: "Verified".into(),
            outcome: Outcome::ManualRollback,
            message: if installer.is_some() {
                "已重新安装旧版"
            } else {
                "已恢复原版本"
            }
            .into(),
            started_at,
            finished_at: now(),
        };
        store.consume(&self.app_id, Some(&activity))?;
        let _ = self.clean();
        Ok(())
    }
}

pub fn available(store: &StateStore, app: &ManagedApp) -> Result<Option<Info>> {
    let Some(record) = store.rollback_record(&app.id)? else {
        return Ok(None);
    };
    if !record.matches(app)
        || record.check().is_err()
        || app.last_known_version.as_deref().and_then(normalize) != normalize(&record.to_version)
    {
        return Ok(None);
    }
    Ok(Some(Info {
        from_version: record.from_version,
        expires_at: record.created_at + RETENTION,
        generation: record.generation,
    }))
}

pub fn usage(store: &StateStore) -> Result<Usage> {
    let mut usage = Usage::default();
    let names: std::collections::HashMap<String, String> =
        store.apps()?.into_iter().map(|a| (a.id, a.name)).collect();
    for r in store.rollback_records(i64::MAX)? {
        usage.app_count += 1;
        let mut item_bytes = 0u64;
        if r.exists()? {
            let manifest = r.directory.join("manifest.json");
            if files::regular(&manifest)? {
                item_bytes += manifest.metadata()?.len();
            }
            for item in &r.files {
                if item.sha256.is_some() {
                    let path = r.payload().join(&item.path);
                    if cache::directory(path.parent().unwrap(), false)? && files::regular(&path)? {
                        item_bytes += path.metadata()?.len();
                    }
                }
            }
        }
        usage.size_bytes += item_bytes;
        let app_name = names
            .get(&r.app_id)
            .cloned()
            .unwrap_or_else(|| r.app_id.clone());
        usage.items.push(BackupItem {
            app_id: r.app_id,
            app_name,
            from_version: r.from_version,
            to_version: r.to_version,
            size_bytes: item_bytes,
            expires_at: r.created_at + RETENTION,
            kind: Some("app".into()),
        });
    }
    for r in store.all_npm_rollbacks()? {
        if r.created_at.saturating_add(RETENTION) <= now() {
            continue;
        }
        usage.app_count += 1;
        let app_name = names
            .get(&r.app_id)
            .cloned()
            .unwrap_or_else(|| r.npm_package.clone());
        usage.items.push(BackupItem {
            app_id: r.app_id,
            app_name,
            from_version: r.from_version,
            to_version: r.to_version,
            size_bytes: 0,
            expires_at: r.created_at + RETENTION,
            kind: Some("cli".into()),
        });
    }
    let skill_names: std::collections::HashMap<String, String> = store
        .skills()?
        .into_iter()
        .map(|s| (s.id, s.name))
        .collect();
    for r in store.all_skill_rollbacks(i64::MAX)? {
        if r.created_at.saturating_add(RETENTION) <= now() || !r.snapshot_path.is_file() {
            continue;
        }
        usage.app_count += 1;
        usage.size_bytes += r.size_bytes;
        let app_name = skill_names
            .get(&r.skill_id)
            .cloned()
            .unwrap_or_else(|| r.skill_id.clone());
        let from_ver = r
            .from_ref
            .as_deref()
            .map(|s| s.chars().take(7).collect::<String>())
            .unwrap_or_else(|| "更新前".into());
        let to_ver = r
            .to_ref
            .as_deref()
            .map(|s| s.chars().take(7).collect::<String>())
            .unwrap_or_else(|| "当前".into());
        usage.items.push(BackupItem {
            app_id: r.skill_id,
            app_name,
            from_version: from_ver,
            to_version: to_ver,
            size_bytes: r.size_bytes,
            expires_at: r.created_at + RETENTION,
            kind: Some("skill".into()),
        });
    }
    usage.items.sort_by(|a, b| {
        a.app_name
            .to_lowercase()
            .cmp(&b.app_name.to_lowercase())
            .then_with(|| b.expires_at.cmp(&a.expires_at))
    });
    Ok(usage)
}

fn discard(store: &StateStore, through: i64) -> Result<()> {
    for record in store.rollback_records(through)? {
        record.clean()?;
        store.consume(&record.app_id, None)?;
    }
    Ok(())
}

pub(super) fn expire(store: &StateStore) -> Result<()> {
    discard(store, now() - RETENTION)
}

pub fn cleanup(paths: &AppPaths, store: &StateStore, all: bool) -> Result<()> {
    let _guard = lock(paths)?;
    let through = if all { i64::MAX } else { now() - RETENTION };
    store.clear_npm_rollbacks(through)?;
    crate::skills::expire_rollbacks(store, all)?;
    if all {
        discard(store, i64::MAX)
    } else {
        expire(store)
    }
}

pub fn installer_dir(store: &StateStore, id: &str) -> Result<PathBuf> {
    let prepared = store.prepared(id)?.context("找不到旧版安装包")?;
    let dir = prepared.path.parent().context("安装包目录无效")?;
    ensure!(
        dir.is_absolute() && cache::directory(dir, false)?,
        "找不到安装包目录"
    );
    Ok(dir.into())
}

impl Engine<'_> {
    pub async fn rollback(
        &self,
        a: &ManagedApp,
        generation: &str,
        confirmation: Option<&str>,
        github: Option<&GitHubReleaseSource>,
        emit: &Progress<'_>,
    ) -> Result<RollbackResult> {
        let _guard = lock(self.paths)?;
        a.validate()?;
        let r = self
            .store
            .rollback_record(&a.id)?
            .context("没有可用的回退备份")?;
        ensure!(
            r.matches(a) && r.generation == generation,
            "回退备份已过期或软件信息已改变，请重新查看详情"
        );
        r.check()?;
        emit(Event::Queued);
        if r.installer() {
            return self
                .rollback_installer(a, &r, confirmation, github, emit)
                .await;
        }
        ensure!(confirmation.is_none(), "回退请求已失效");
        files::restore(self, a, &r, emit).await?;
        Ok(RollbackResult::Completed {
            version: r.from_version,
        })
    }
}
