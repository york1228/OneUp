use super::*;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct ProgramFile {
    pub path: PathBuf,
    // None means the update added this file. Undo only the update's own files.
    pub sha256: Option<String>,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct RollbackRecord {
    pub generation: String,
    pub app_id: String,
    pub directory: PathBuf,
    pub executable: PathBuf,
    pub mode: InstallMode,
    pub repository: String,
    pub asset_pattern: Option<String>,
    pub asset_rule: Option<AssetRule>,
    pub asset: String,
    pub from_version: String,
    pub to_version: String,
    pub tag_hint: String,
    pub uninstall: Option<String>,
    pub created_at: i64,
    pub files: Vec<ProgramFile>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Prepared {
    pub path: PathBuf,
    pub sha256: String,
    pub asset: String,
    pub confirmation: String,
}

impl StateStore {
    pub(crate) fn rollback_record(&self, id: &str) -> Result<Option<RollbackRecord>> {
        let value: Option<String> = self
            .db()
            .query_row(
                "SELECT manifest_json FROM rollback_records WHERE app_id=? AND state='ready'",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.map(|v| serde_json::from_str(&v)).transpose()?)
    }

    pub(crate) fn rollback_records(&self, through: i64) -> Result<Vec<RollbackRecord>> {
        let db = self.db();
        let mut query =
            db.prepare("SELECT manifest_json FROM rollback_records WHERE created_at<=?")?;
        let rows = query.query_map([through], |row| row.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    pub(crate) fn publish_rollback(&self, record: &RollbackRecord) -> Result<()> {
        self.db().execute(
            "INSERT OR REPLACE INTO rollback_records(app_id,created_at,state,manifest_json)
             VALUES(?,?,'ready',?)",
            params![record.app_id, record.created_at, json(record)?],
        )?;
        Ok(())
    }

    pub(crate) fn prepared(&self, id: &str) -> Result<Option<Prepared>> {
        let value: Option<String> = self
            .db()
            .query_row(
                "SELECT prepared_json FROM rollback_records WHERE app_id=?",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(value.map(|v| serde_json::from_str(&v)).transpose()?)
    }

    pub(crate) fn save_prepared(&self, id: &str, prepared: &Prepared) -> Result<()> {
        ensure!(
            self.db().execute(
                "UPDATE rollback_records SET prepared_json=? WHERE app_id=?",
                params![json(prepared)?, id],
            )? == 1,
            "回退备份已失效"
        );
        Ok(())
    }

    /// Keep the user's skip preference untouched. The latest release is still
    /// the latest after a rollback and must be offered again.
    pub(crate) fn consume(&self, id: &str, activity: Option<&History>) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        if let Some(h) = activity {
            Self::insert_history(&tx, h)?;
            ensure!(tx.execute(
                "UPDATE managed_apps SET last_known_version=?,updated_at=unixepoch() WHERE id=?",
                params![h.to_version,id],
            )? == 1, "软件已移除");
        }
        ensure!(
            tx.execute("DELETE FROM rollback_records WHERE app_id=?", [id])? == 1,
            "回退备份已失效"
        );
        tx.commit()?;
        Ok(())
    }
}
