use super::*;
use crate::skills::{SkillCheckRecord, SkillRecord, SkillRollbackRecord};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NpmCacheEntry {
    pub pkg_key: String,
    pub version: String,
    pub payload_json: String,
    pub checked_at: i64,
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NpmRollbackRecord {
    pub app_id: String,
    pub created_at: i64,
    pub generation: String,
    pub npm_package: String,
    pub package_manager: String,
    pub from_version: String,
    pub to_version: String,
}

impl StateStore {
    pub(crate) fn migrate_v030(tx: &Connection) -> Result<()> {
        let cols = [
            ("source_kind", "TEXT NOT NULL DEFAULT 'github'"),
            ("npm_package", "TEXT"),
            ("package_manager", "TEXT"),
            ("cli_command", "TEXT"),
        ];
        for (name, spec) in cols {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('managed_apps') WHERE name=?)",
                [name],
                |r| r.get(0),
            )?;
            if !exists {
                tx.execute_batch(&format!(
                    "ALTER TABLE managed_apps ADD COLUMN {name} {spec}"
                ))?;
            }
        }
        Ok(())
    }

    pub fn npm_cache(&self, pkg_key: &str) -> Result<Option<NpmCacheEntry>> {
        Ok(self
            .db()
            .query_row(
                "SELECT pkg_key,version,payload_json,checked_at,problem FROM npm_cache WHERE pkg_key=?",
                [pkg_key],
                |r| {
                    Ok(NpmCacheEntry {
                        pkg_key: r.get(0)?,
                        version: r.get(1)?,
                        payload_json: r.get(2)?,
                        checked_at: r.get(3)?,
                        problem: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn save_npm_cache(&self, entry: &NpmCacheEntry) -> Result<()> {
        self.db().execute(
            "INSERT OR REPLACE INTO npm_cache(pkg_key,version,payload_json,checked_at,problem)
             VALUES(?,?,?,?,?)",
            params![
                entry.pkg_key,
                entry.version,
                entry.payload_json,
                entry.checked_at,
                entry.problem
            ],
        )?;
        Ok(())
    }

    pub fn clear_npm_cache(&self) -> Result<()> {
        self.db().execute("DELETE FROM npm_cache", [])?;
        Ok(())
    }

    pub fn npm_rollback(&self, app_id: &str) -> Result<Option<NpmRollbackRecord>> {
        Ok(self
            .db()
            .query_row(
                "SELECT app_id,created_at,generation,npm_package,package_manager,from_version,to_version
                 FROM npm_rollbacks WHERE app_id=?",
                [app_id],
                |r| {
                    Ok(NpmRollbackRecord {
                        app_id: r.get(0)?,
                        created_at: r.get(1)?,
                        generation: r.get(2)?,
                        npm_package: r.get(3)?,
                        package_manager: r.get(4)?,
                        from_version: r.get(5)?,
                        to_version: r.get(6)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn all_npm_rollbacks(&self) -> Result<Vec<NpmRollbackRecord>> {
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT app_id,created_at,generation,npm_package,package_manager,from_version,to_version
             FROM npm_rollbacks",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(NpmRollbackRecord {
                app_id: r.get(0)?,
                created_at: r.get(1)?,
                generation: r.get(2)?,
                npm_package: r.get(3)?,
                package_manager: r.get(4)?,
                from_version: r.get(5)?,
                to_version: r.get(6)?,
            })
        })?;
        rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
    }

    pub fn save_npm_rollback(&self, rec: &NpmRollbackRecord) -> Result<()> {
        self.db().execute(
            "INSERT OR REPLACE INTO npm_rollbacks(
                app_id,created_at,generation,npm_package,package_manager,from_version,to_version)
             VALUES(?,?,?,?,?,?,?)",
            params![
                rec.app_id,
                rec.created_at,
                rec.generation,
                rec.npm_package,
                rec.package_manager,
                rec.from_version,
                rec.to_version
            ],
        )?;
        Ok(())
    }

    pub fn consume_npm_rollback(&self, app_id: &str, activity: Option<&History>) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        if let Some(h) = activity {
            Self::insert_history(&tx, h)?;
            tx.execute(
                "UPDATE managed_apps SET last_known_version=?,updated_at=unixepoch() WHERE id=?",
                params![h.to_version, app_id],
            )?;
        }
        tx.execute("DELETE FROM npm_rollbacks WHERE app_id=?", [app_id])?;
        tx.commit()?;
        Ok(())
    }

    pub fn clear_npm_rollbacks(&self, through: i64) -> Result<()> {
        self.db()
            .execute("DELETE FROM npm_rollbacks WHERE created_at<=?", [through])?;
        Ok(())
    }

    pub fn skills(&self) -> Result<Vec<SkillRecord>> {
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT id,name,description,canonical_path,entries_json,source_json,
                    local_fingerprint,baseline_fingerprint,baseline_files_json,skipped_ref
             FROM skills ORDER BY lower(name), id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<String>>(9)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                name,
                description,
                canonical_path,
                entries_json,
                source_json,
                local_fingerprint,
                baseline_fingerprint,
                baseline_files_json,
                skipped_ref,
            ) = row?;
            let entries = serde_json::from_str(&entries_json)?;
            let source = serde_json::from_str(&source_json)?;
            let baseline_files = baseline_files_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default();
            out.push(SkillRecord {
                id,
                name,
                description,
                canonical_path: PathBuf::from(canonical_path),
                entries,
                source,
                local_fingerprint,
                baseline_fingerprint,
                baseline_files,
                skipped_ref,
            });
        }
        Ok(out)
    }

    pub fn skill(&self, id: &str) -> Result<Option<SkillRecord>> {
        Ok(self.skills()?.into_iter().find(|s| s.id == id))
    }

    pub fn save_skills(&self, skills: &[SkillRecord]) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        for s in skills {
            tx.execute(
                "INSERT INTO skills(
                    id,name,description,canonical_path,entries_json,source_json,
                    local_fingerprint,baseline_fingerprint,baseline_files_json,skipped_ref,updated_at)
                 VALUES(?,?,?,?,?,?,?,?,?,?,unixepoch())
                 ON CONFLICT(id) DO UPDATE SET
                    name=excluded.name, description=excluded.description,
                    canonical_path=excluded.canonical_path, entries_json=excluded.entries_json,
                    source_json=excluded.source_json, local_fingerprint=excluded.local_fingerprint,
                    baseline_fingerprint=excluded.baseline_fingerprint,
                    baseline_files_json=excluded.baseline_files_json,
                    skipped_ref=excluded.skipped_ref, updated_at=unixepoch()",
                params![
                    s.id,
                    s.name,
                    s.description,
                    s.canonical_path.to_string_lossy().into_owned(),
                    json(&s.entries)?,
                    json(&s.source)?,
                    s.local_fingerprint,
                    s.baseline_fingerprint,
                    json(&s.baseline_files)?,
                    s.skipped_ref,
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn save_skill(&self, skill: &SkillRecord) -> Result<()> {
        self.save_skills(std::slice::from_ref(skill))
    }

    pub fn delete_missing_skills(&self, keep_ids: &[String]) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        let existing: Vec<String> = {
            let mut stmt = tx.prepare("SELECT id FROM skills")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for id in existing {
            if !keep_ids.contains(&id) {
                tx.execute("DELETE FROM skills WHERE id=?", [&id])?;
                tx.execute("DELETE FROM skill_checks WHERE skill_id=?", [&id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn skill_check(&self, skill_id: &str) -> Result<Option<SkillCheckRecord>> {
        let row = self
            .db()
            .query_row(
                "SELECT skill_id,checked_at,status,remote_ref,remote_version,summary,
                        changed_files_json,diff_preview,diff_truncated,local_modified_json,error
                 FROM skill_checks WHERE skill_id=?",
                [skill_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, Option<String>>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, bool>(8)?,
                        r.get::<_, Option<String>>(9)?,
                        r.get::<_, Option<String>>(10)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            skill_id,
            checked_at,
            status,
            remote_ref,
            remote_version,
            summary,
            changed_files_json,
            diff_preview,
            diff_truncated,
            local_modified_json,
            error,
        )) = row
        else {
            return Ok(None);
        };
        Ok(Some(SkillCheckRecord {
            skill_id,
            checked_at,
            status: serde_json::from_value(status.into())?,
            remote_ref,
            remote_version,
            summary,
            changed_files: changed_files_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default(),
            diff_preview,
            diff_truncated,
            local_modified: local_modified_json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default(),
            error,
        }))
    }

    pub fn save_skill_check(&self, rec: &SkillCheckRecord) -> Result<()> {
        self.db().execute(
            "INSERT OR REPLACE INTO skill_checks(
                skill_id,checked_at,status,remote_ref,remote_version,summary,
                changed_files_json,diff_preview,diff_truncated,local_modified_json,error)
             VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            params![
                rec.skill_id,
                rec.checked_at,
                format!("{:?}", rec.status),
                rec.remote_ref,
                rec.remote_version,
                rec.summary,
                json(&rec.changed_files)?,
                rec.diff_preview,
                rec.diff_truncated,
                json(&rec.local_modified)?,
                rec.error,
            ],
        )?;
        Ok(())
    }

    pub fn skill_rollback(&self, skill_id: &str) -> Result<Option<SkillRollbackRecord>> {
        Ok(self
            .db()
            .query_row(
                "SELECT skill_id,created_at,generation,from_ref,to_ref,snapshot_path,size_bytes
                 FROM skill_rollbacks WHERE skill_id=?",
                [skill_id],
                |r| {
                    Ok(SkillRollbackRecord {
                        skill_id: r.get(0)?,
                        created_at: r.get(1)?,
                        generation: r.get(2)?,
                        from_ref: r.get(3)?,
                        to_ref: r.get(4)?,
                        snapshot_path: PathBuf::from(r.get::<_, String>(5)?),
                        size_bytes: r.get::<_, i64>(6)?.max(0) as u64,
                    })
                },
            )
            .optional()?)
    }

    pub fn all_skill_rollbacks(&self, through: i64) -> Result<Vec<SkillRollbackRecord>> {
        let db = self.db();
        let mut stmt = db.prepare(
            "SELECT skill_id,created_at,generation,from_ref,to_ref,snapshot_path,size_bytes
             FROM skill_rollbacks WHERE created_at<=?",
        )?;
        let rows = stmt.query_map([through], |r| {
            Ok(SkillRollbackRecord {
                skill_id: r.get(0)?,
                created_at: r.get(1)?,
                generation: r.get(2)?,
                from_ref: r.get(3)?,
                to_ref: r.get(4)?,
                snapshot_path: PathBuf::from(r.get::<_, String>(5)?),
                size_bytes: r.get::<_, i64>(6)?.max(0) as u64,
            })
        })?;
        rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
    }

    pub fn save_skill_rollback(&self, rec: &SkillRollbackRecord) -> Result<()> {
        self.db().execute(
            "INSERT OR REPLACE INTO skill_rollbacks(
                skill_id,created_at,generation,from_ref,to_ref,snapshot_path,size_bytes)
             VALUES(?,?,?,?,?,?,?)",
            params![
                rec.skill_id,
                rec.created_at,
                rec.generation,
                rec.from_ref,
                rec.to_ref,
                rec.snapshot_path.to_string_lossy().into_owned(),
                rec.size_bytes as i64,
            ],
        )?;
        Ok(())
    }

    pub fn delete_skill_rollback(&self, skill_id: &str) -> Result<()> {
        self.db()
            .execute("DELETE FROM skill_rollbacks WHERE skill_id=?", [skill_id])?;
        Ok(())
    }
}
