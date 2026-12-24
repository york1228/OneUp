use super::*;
use time::{OffsetDateTime, format_description::well_known::Rfc2822};

pub(crate) const PAUSED: &str = "GitHub 已暂停检查，请在恢复后重试";
pub(crate) const DEFERRED: &str = "等待 GitHub 恢复后检查";

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Quota {
    pub remaining: Option<u32>,
    pub limit: Option<u32>,
    pub reset: Option<i64>,
    pub retry_at: Option<i64>,
    pub secondary: bool,
    pub web_retry_at: Option<i64>,
    #[serde(skip)]
    pub(crate) strikes: u32,
}

impl Quota {
    pub(super) fn at(mut self, now: i64) -> Self {
        if self.web_retry_at.is_some_and(|t| t <= now) {
            self.web_retry_at = None;
        }
        if self.reset.is_some_and(|t| t <= now) {
            self.remaining = None;
            self.reset = None;
        }
        if self.retry_at.is_some_and(|t| t <= now) {
            self.retry_at = None;
            self.secondary = false;
            if self.remaining == Some(0) {
                self.remaining = None;
            }
        }
        self
    }

    pub(crate) fn update(
        &mut self,
        now: i64,
        status: StatusCode,
        headers: &header::HeaderMap,
        secondary: bool,
    ) {
        let get = |key: &str| headers.get(key).and_then(|h| h.to_str().ok());
        let remaining = get("x-ratelimit-remaining").and_then(|x| x.parse().ok());
        self.remaining = remaining.or(self.remaining);
        self.limit = get("x-ratelimit-limit")
            .and_then(|x| x.parse().ok())
            .or(self.limit);
        let reset = get("x-ratelimit-reset")
            .and_then(|x| x.parse::<i64>().ok())
            .filter(|t| *t > now);
        self.reset = reset.or(self.reset);
        let retry = get("retry-after").and_then(|v| {
            v.parse::<i64>()
                .ok()
                .filter(|s| *s > 0)
                .map(|s| now.saturating_add(s))
                .or_else(|| {
                    OffsetDateTime::parse(v, &Rfc2822)
                        .ok()
                        .map(|t| t.unix_timestamp())
                        .filter(|t| *t > now)
                })
        });
        let primary = remaining == Some(0);
        let throttled = secondary
            || status == StatusCode::TOO_MANY_REQUESTS
            || headers.contains_key("retry-after");
        if primary || throttled {
            self.secondary = throttled;
            let backoff = now + 60 * (1_i64 << self.strikes.min(6));
            let until = if primary {
                self.reset.unwrap_or(backoff).max(retry.unwrap_or(now))
            } else {
                retry.unwrap_or(backoff)
            };
            self.retry_at = Some(self.retry_at.unwrap_or(now).max(until));
            self.strikes = self.strikes.saturating_add(1);
        } else if status.is_success() || status == StatusCode::NOT_MODIFIED {
            self.strikes = 0;
        }
    }
}

pub(super) fn secondary_message(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_ascii_lowercase))
        .is_some_and(|msg| msg.contains("secondary rate limit") || msg.contains("abuse detection"))
}

impl GitHubReleaseSource {
    fn limit_for(&self, scope: &str) -> Result<Quota, String> {
        Ok(if let Some(db) = &self.cache {
            db.github_limit(scope).map_err(|e| e.to_string())?
        } else if scope == "shared" {
            *self.shared_limit.lock().unwrap()
        } else {
            *self.local_limit.lock().unwrap()
        }
        .at(self.now()))
    }
    fn save_limit(&self, scope: &str, q: Quota) -> Result<(), String> {
        if let Some(db) = &self.cache {
            db.save_github_limit(scope, q).map_err(|e| e.to_string())?;
        } else if scope == "shared" {
            *self.shared_limit.lock().unwrap() = q;
        } else {
            *self.local_limit.lock().unwrap() = q;
        }
        Ok(())
    }
    pub(super) fn read_limit(&self) -> Result<Quota, String> {
        let mut q = self.limit_for(&self.scope)?;
        let shared = self.limit_for("shared")?;
        // Respect old persisted secondary holds too. Only a REST primary limit
        // allows the public website to continue.
        q.web_retry_at = if q.secondary { q.retry_at } else { None }.max(shared.retry_at);
        q.secondary = q.web_retry_at.is_some();
        q.retry_at = q.retry_at.max(q.web_retry_at);
        Ok(q)
    }
    pub(super) fn throttle_web(
        &self,
        status: StatusCode,
        headers: &header::HeaderMap,
    ) -> Result<(), String> {
        let mut q = self.limit_for("shared")?;
        q.update(self.now(), status, headers, true);
        self.save_limit("shared", q)
    }

    pub(super) fn permit(&self) -> Result<(), String> {
        if self.read_limit()?.retry_at.is_some() {
            return Err(DEFERRED.into());
        }
        Ok(())
    }
    pub(super) fn observe(
        &self,
        status: StatusCode,
        headers: &header::HeaderMap,
        body: &[u8],
    ) -> Result<(), String> {
        let mut q = self.limit_for(&self.scope)?;
        let message = if status == StatusCode::FORBIDDEN {
            serde_json::from_slice::<serde_json::Value>(body)
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_ascii_lowercase))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let secondary = message.contains("secondary rate limit")
            || message.contains("abuse detection")
            || (message.contains("rate limit exceeded")
                && !headers
                    .get("x-ratelimit-remaining")
                    .is_some_and(|v| v == "0"));
        q.update(self.now(), status, headers, secondary);
        if q.secondary {
            self.throttle_web(status, headers)?;
            // The shared hold can expire independently of a REST primary pause.
            q.secondary = false;
            if q.remaining != Some(0) {
                q.retry_at = None;
            }
        } else if status.is_success() || status == StatusCode::NOT_MODIFIED {
            self.save_limit("shared", Quota::default())?;
        }
        self.save_limit(&self.scope, q)?;
        if self.read_limit()?.retry_at.is_some()
            && !status.is_success()
            && status != StatusCode::NOT_MODIFIED
        {
            return Err(PAUSED.into());
        }
        Ok(())
    }

    pub fn remaining(&self) -> Option<u32> {
        self.quota().remaining
    }
    pub fn quota(&self) -> Quota {
        self.read_limit().unwrap_or_default()
    }
    pub async fn test_connection(&self) -> Result<Quota, String> {
        #[derive(Deserialize)]
        struct Response {
            rate: Quota,
        }
        self.get::<Response>("rate_limit".into())
            .await?
            .map(|r| Quota {
                retry_at: self.quota().retry_at,
                web_retry_at: self.quota().web_retry_at,
                secondary: self.quota().secondary,
                ..r.rate
            })
            .ok_or_else(|| "GitHub 未返回配额".into())
    }
}
