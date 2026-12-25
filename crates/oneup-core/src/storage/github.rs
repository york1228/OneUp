use super::*;
use crate::source::{Cached, Quota};

impl StateStore {
    pub(crate) fn github_cache(&self, key: &str) -> Result<Cached> {
        Ok(self.db().query_row(
            "SELECT e.etag,e.cached_release_json,e.updated_at,c.checked_at,c.problem,w.enabled,w.tag,
                    p.repo_key IS NOT NULL, s.repo_key IS NOT NULL
             FROM (SELECT ? AS repo_key) k LEFT JOIN etag_cache e USING(repo_key)
             LEFT JOIN github_checks c USING(repo_key) LEFT JOIN github_public_web w USING(repo_key)
             LEFT JOIN github_public_evidence p USING(repo_key) LEFT JOIN github_stale s USING(repo_key)",
            [key],
            |r| {
                let rest_at = r.get(2)?;
                Ok(Cached {
                    etag: r.get(0)?,
                    bytes: r.get(1)?,
                    rest_at,
                    checked_at: r.get::<_, Option<i64>>(3)?.or(rest_at),
                    problem: r.get(4)?,
                    web_enabled: r.get(5)?,
                    web_tag: r.get(6)?,
                    public_evidence: r.get(7)?,
                    stale: r.get(8)?,
                })
            },
        )?)
    }

    pub(crate) fn remember_public(&self, keys: &[String]) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        for key in keys {
            tx.execute(
                "INSERT OR IGNORE INTO github_public_evidence VALUES(?)",
                [key],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn allow_public_web(&self, keys: &[String], enabled: bool) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        for key in keys {
            let previous: Option<bool> = tx
                .query_row(
                    "SELECT enabled FROM github_public_web WHERE repo_key=?",
                    [key],
                    |r| r.get(0),
                )
                .optional()?;
            tx.execute(
                "INSERT INTO github_public_web VALUES(?,?,NULL) ON CONFLICT(repo_key) DO UPDATE SET enabled=excluded.enabled",
                params![key, enabled],
            )?;
            if previous != Some(enabled) {
                tx.execute("INSERT OR IGNORE INTO github_stale VALUES(?)", [key])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn record_web(&self, key: &str, now: i64, tag: &str) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        // A web observation never overwrites the REST body or its review time.
        tx.execute("INSERT INTO github_public_web VALUES(?,1,?) ON CONFLICT(repo_key) DO UPDATE SET tag=excluded.tag",params![key,tag])?;
        tx.execute(
            "REPLACE INTO github_checks VALUES(?,?,NULL)",
            params![key, now],
        )?;
        tx.execute("DELETE FROM github_stale WHERE repo_key=?", [key])?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn record_check(
        &self,
        key: &str,
        now: i64,
        data: Option<(&str, &[u8])>,
        problem: Option<&str>,
    ) -> Result<()> {
        let mut db = self.db();
        let tx = db.transaction()?;
        if let Some((etag, bytes)) = data {
            tx.execute(
                "UPDATE github_public_web SET tag=NULL WHERE repo_key=?",
                [key],
            )?;
            tx.execute(
                "REPLACE INTO etag_cache VALUES(?,?,?,?)",
                params![key, etag, bytes, now],
            )?;
        }
        tx.execute(
            "INSERT INTO github_checks VALUES(?,?,?) ON CONFLICT(repo_key) DO UPDATE SET
             checked_at=coalesce(excluded.checked_at,github_checks.checked_at),
             problem=excluded.problem",
            params![key, problem.is_none().then_some(now), problem],
        )?;
        if problem.is_none() {
            tx.execute("DELETE FROM github_stale WHERE repo_key=?", [key])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn github_limit(&self, scope: &str) -> Result<Quota> {
        Ok(self
            .db()
            .query_row(
                "SELECT remaining,total,reset,retry_at,secondary,strikes
             FROM github_limits WHERE scope=?",
                [scope],
                |r| {
                    Ok(Quota {
                        remaining: r.get(0)?,
                        limit: r.get(1)?,
                        reset: r.get(2)?,
                        retry_at: r.get(3)?,
                        secondary: r.get(4)?,
                        strikes: r.get(5)?,
                        ..Quota::default()
                    })
                },
            )
            .optional()?
            .unwrap_or_default())
    }
    pub(crate) fn save_github_limit(&self, scope: &str, q: Quota) -> Result<()> {
        self.db().execute(
            "REPLACE INTO github_limits VALUES(?,?,?,?,?,?,?)",
            params![
                scope,
                q.remaining,
                q.limit,
                q.reset,
                q.retry_at,
                q.secondary,
                q.strikes
            ],
        )?;
        Ok(())
    }
}
