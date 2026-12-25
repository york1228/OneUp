mod expanded;
mod limits;
use crate::storage::{ProxyMode, StateStore};
use async_trait::async_trait;
pub use limits::Quota;
use limits::secondary_message;
pub(crate) use limits::{DEFERRED, PAUSED};
use reqwest::{Client, StatusCode, header};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::OnceCell;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Asset {
    pub name: String,
    #[serde(default)]
    pub digest: Option<String>,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Release {
    pub tag_name: String,
    pub assets: Vec<Asset>,
}
#[async_trait]
pub trait ReleaseSource: Send + Sync {
    /// None means the repository has no accessible latest stable release.
    async fn latest(&self, repo: &str) -> Result<Option<Release>, String>;
    async fn repositories(&self, owner: &str) -> Result<Vec<String>, String>;
}

pub(crate) fn valid_part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}
pub(crate) fn valid_repo(s: &str) -> bool {
    s.split_once('/')
        .is_some_and(|(owner, project)| valid_part(owner) && valid_part(project))
}

fn recent(time: Option<i64>, now: i64, ttl: i64) -> bool {
    time.is_some_and(|t| t <= now && now.saturating_sub(t) < ttl)
}
const TTL: i64 = 300;
const FULL_REVIEW: i64 = 86400;
#[derive(Default, Clone)]
pub(crate) struct Cached {
    pub(crate) etag: Option<String>,
    pub(crate) bytes: Option<Vec<u8>>,
    pub(crate) rest_at: Option<i64>,
    pub(crate) checked_at: Option<i64>,
    pub(crate) problem: Option<String>,
    pub(crate) public_evidence: bool,
    pub(crate) web_enabled: Option<bool>,
    pub(crate) web_tag: Option<String>,
    pub(crate) stale: bool,
}
#[derive(Clone, Debug)]
pub(crate) struct Check {
    pub(crate) release: Option<Release>,
    pub(crate) candidate: Option<String>,
    pub(crate) reused: bool,
}
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub enum WebAccess {
    ApiOnly,
    Unconfirmed,
    Disabled,
    Public,
}

type Flight = OnceCell<Result<Check, String>>;
#[derive(Default)]
pub(crate) struct Requests {
    pub(crate) gate: tokio::sync::Mutex<()>,
    flights: Mutex<HashMap<String, Weak<Flight>>>,
}
impl Requests {
    fn flight(&self, key: String) -> Arc<Flight> {
        let mut flights = self.flights.lock().unwrap();
        flights.retain(|_, v| v.strong_count() > 0);
        if let Some(f) = flights.get(&key).and_then(Weak::upgrade) {
            return f;
        }
        let f = Arc::new(OnceCell::new());
        flights.insert(key, Arc::downgrade(&f));
        f
    }
}
pub struct GitHubReleaseSource {
    cache: Option<StateStore>,
    client: Client,
    web: Client,
    requests: Arc<Requests>,
    scope: String,
    local_limit: Mutex<Quota>,
    shared_limit: Mutex<Quota>,
    #[cfg(test)]
    mock: Option<(String, Arc<std::sync::atomic::AtomicI64>)>,
}

fn release_path(repo: &str, pre: bool) -> String {
    format!(
        "repos/{}/releases{}",
        repo.to_ascii_lowercase(),
        if pre { "" } else { "/latest" }
    )
}
fn selected(raw: &Value, pre: bool) -> Result<Option<&Value>, String> {
    let bad = || "发布信息不完整，请手动查看发布页".to_owned();
    let item = if pre {
        let entries = raw.as_array().ok_or_else(bad)?;
        let Some(first) = entries.iter().find(|r| r["draft"] == false) else {
            return Ok(None);
        };
        first
    } else {
        raw
    };
    if item["draft"] == true
        || (!pre && item["prerelease"] == true)
        || !item["tag_name"].as_str().is_some_and(|s| !s.is_empty())
        || !item["assets"].is_array()
    {
        return Err(bad());
    }
    Ok(Some(item))
}
impl Cached {
    pub(crate) fn item(&self, pre: bool) -> Option<Value> {
        let raw: Value = serde_json::from_slice(self.bytes.as_deref()?).ok()?;
        selected(&raw, pre).ok()?.cloned()
    }
}

fn redirect_tag<'a>(repo: &str, location: &'a str) -> Option<&'a str> {
    // Only one canonical absolute GitHub URL. Never follow it or decode ambiguous segments.
    let path = location.strip_prefix("https://github.com/")?;
    let (target, tag) = path.split_once("/releases/tag/")?;
    (target.eq_ignore_ascii_case(repo) && valid_part(tag)).then_some(tag)
}
impl GitHubReleaseSource {
    pub fn new(token: Option<String>) -> Result<Self, String> {
        Self::configured(token, None, &ProxyMode::System)
    }
    pub fn configured(
        token: Option<String>,
        cache: Option<StateStore>,
        proxy: &ProxyMode,
    ) -> Result<Self, String> {
        let mut headers = header::HeaderMap::new();
        headers.insert(
            header::ACCEPT,
            header::HeaderValue::from_static("application/vnd.github+json"),
        );
        let mut scope = "public".to_owned();
        if let Some(t) = token
            .or_else(|| std::env::var("GITHUB_TOKEN").ok())
            .filter(|t| !t.trim().is_empty())
        {
            let mut auth = header::HeaderValue::from_str(&format!("Bearer {}", t.trim()))
                .map_err(|_| "令牌格式无效")?;
            auth.set_sensitive(true);
            headers.insert(header::AUTHORIZATION, auth);
            scope = format!("auth-{:x}", Sha256::digest(t.trim().as_bytes()));
        }
        let builder = |secs| -> Result<reqwest::ClientBuilder, String> {
            Ok(with_proxy(Client::builder(), proxy)?
                .user_agent(concat!("OneUp/", env!("CARGO_PKG_VERSION")))
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(4))
                .timeout(Duration::from_secs(secs)))
        };
        let client = builder(15)?
            .default_headers(headers)
            .build()
            .map_err(|_| "无法建立 GitHub 连接")?;
        let web = builder(6)?.build().map_err(|_| "无法建立网页连接")?;
        let requests = cache.as_ref().map(|db| db.1.clone()).unwrap_or_default();
        Ok(Self {
            cache,
            client,
            web,
            requests,
            scope,
            local_limit: Mutex::default(),
            shared_limit: Mutex::default(),
            #[cfg(test)]
            mock: None,
        })
    }
    fn now(&self) -> i64 {
        #[cfg(test)]
        if let Some((_, clock)) = &self.mock {
            return clock.load(std::sync::atomic::Ordering::SeqCst);
        }
        crate::updater::now()
    }
    fn origin(&self, web: bool) -> &str {
        #[cfg(test)]
        if let Some((url, _)) = &self.mock {
            return url;
        }
        if web {
            "https://github.com"
        } else {
            "https://api.github.com"
        }
    }
    pub(crate) fn key(&self, repo: &str, pre: bool) -> String {
        format!("{}:{}", self.scope, release_path(repo, pre))
    }
    pub(crate) fn cached(&self, repo: &str, pre: bool) -> Result<Cached, String> {
        match &self.cache {
            Some(db) => db
                .github_cache(&self.key(repo, pre))
                .map_err(|e| e.to_string()),
            None => Ok(Cached::default()),
        }
    }

    fn check_web_status(&self, response: &reqwest::Response) -> Result<(), String> {
        let status = response.status();
        if matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::FORBIDDEN
        ) || response.headers().contains_key(header::RETRY_AFTER)
        {
            self.throttle_web(status, response.headers())?;
            return Err(PAUSED.into());
        }
        Ok(())
    }
    async fn probe(&self, repo: &str) -> Result<Option<String>, String> {
        let _guard = self.requests.gate.lock().await;
        if self.read_limit()?.web_retry_at.is_some() {
            return Err(DEFERRED.into());
        }
        let url = format!("{}/{repo}/releases/latest", self.origin(true));
        let Ok(response) = self.web.head(url).send().await else {
            return Ok(None);
        };
        self.check_web_status(&response)?;
        if response.status() != StatusCode::FOUND {
            return Ok(None);
        }
        Ok(response
            .headers()
            .get(header::LOCATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| redirect_tag(repo, s))
            .map(str::to_owned))
    }

    pub(crate) fn web_access(&self, pre: bool, cached: &Cached) -> WebAccess {
        if pre || self.scope != "public" {
            return WebAccess::ApiOnly;
        }
        // Old unscoped release bodies and binding verification cannot prove visibility.
        match cached.web_enabled {
            Some(false) => WebAccess::Disabled,
            // A preview2 checkbox alone is not a visibility signal.
            _ if cached.public_evidence
                || cached.web_tag.is_some()
                || cached.item(false).is_some() =>
            {
                WebAccess::Public
            }
            _ => WebAccess::Unconfirmed,
        }
    }

    pub(crate) async fn watch_version(&self, repo: &str, force: bool) -> Result<Check, String> {
        let cached = self.cached(repo, false)?;
        let public = self.web_access(false, &cached) == WebAccess::Public;
        if !force
            && !cached.stale
            && cached.problem.is_none()
            && cached.bytes.is_none()
            && cached.web_tag.is_none()
            && recent(cached.checked_at, self.now(), TTL)
        {
            return Ok(Check {
                release: None,
                candidate: None,
                reused: true,
            });
        }
        if public
            && !force
            && cached.web_tag.is_some()
            && recent(cached.checked_at, self.now(), TTL)
            && cached.problem.is_none()
            && !cached.stale
        {
            return self.discover(repo, false).await;
        }
        match self.check_release(repo, false, force).await {
            Ok(check) if check.release.is_none() && cached.bytes.is_none() => {
                if let Some(db) = &self.cache {
                    db.record_check(&self.key(repo, false), self.now(), None, None)
                        .map_err(|e| e.to_string())?;
                }
                Ok(check)
            }
            Err(e)
                if public
                    && matches!(e.as_str(), DEFERRED | PAUSED)
                    && self.read_limit()?.web_retry_at.is_none() =>
            {
                self.discover(repo, force).await
            }
            result => result,
        }
    }

    pub(crate) async fn bound_version(
        &self,
        repo: &str,
        pre: bool,
        force: bool,
    ) -> Result<Check, String> {
        let cached = self.cached(repo, pre)?;
        if !valid_repo(repo) || self.web_access(pre, &cached) != WebAccess::Public {
            return self.check_release(repo, pre, force).await;
        }
        let key = self.key(repo, false);
        let flight = self.requests.flight(format!("web:{key}:{force}"));
        flight
            .get_or_init(|| async {
                let version = self.discover(repo, force).await;
                if let Err(problem) = &version
                    && let Some(db) = &self.cache
                {
                    db.record_check(&key, self.now(), None, Some(problem))
                        .map_err(|e| e.to_string())?;
                }
                version
            })
            .await
            .clone()
    }

    async fn discover(&self, repo: &str, force: bool) -> Result<Check, String> {
        let cached = self.cached(repo, false)?;
        let now = self.now();
        let fresh = !force
            && !cached.stale
            && cached.problem.is_none()
            && recent(cached.checked_at, now, TTL);
        let full = cached
            .item(false)
            .and_then(|v| serde_json::from_value::<Release>(v).ok());
        let tag = if fresh {
            cached
                .web_tag
                .clone()
                .or_else(|| full.as_ref().map(|r| r.tag_name.clone()))
        } else {
            self.probe(repo).await?
        };
        let Some(tag) = tag else {
            // Missing/unsafe redirects never become version or installation evidence.
            return self.check_release(repo, false, force).await;
        };
        let key = self.key(repo, false);
        if !force
            && recent(cached.rest_at, now, FULL_REVIEW)
            && full.as_ref().is_some_and(|r| r.tag_name == tag)
            && cached.web_tag.is_none()
        {
            if !fresh && let Some(db) = &self.cache {
                db.record_check(&key, self.now(), None, None)
                    .map_err(|e| e.to_string())?;
            }
            return Ok(Check {
                release: full,
                candidate: None,
                reused: fresh,
            });
        }
        if !fresh && let Some(db) = &self.cache {
            db.record_web(&key, self.now(), &tag)
                .map_err(|e| e.to_string())?;
        }
        Ok(Check {
            release: None,
            candidate: Some(tag),
            reused: fresh,
        })
    }

    pub(crate) async fn confirm_candidate(
        &self,
        repo: &str,
        tag: &str,
        force: bool,
    ) -> Result<Check, String> {
        let key = self.key(repo, false);
        let flight = self.requests.flight(format!("confirm:{key}:{tag}:{force}"));
        flight
            .get_or_init(|| async {
                let release = self.candidate_assets(repo, tag, force).await?;
                Ok(Check {
                    release: Some(release),
                    candidate: None,
                    reused: false,
                })
            })
            .await
            .clone()
    }

    pub(crate) async fn check_release(
        &self,
        repo: &str,
        pre: bool,
        force: bool,
    ) -> Result<Check, String> {
        if !valid_repo(repo) {
            return Err("仓库地址无效".into());
        }
        let key = self.key(repo, pre);
        let flight = self.requests.flight(format!("{key}:{force}"));
        flight
            .get_or_init(|| async {
                let result = self.check_once(repo, pre, force).await;
                if let Err(problem) = &result
                    && let Some(db) = &self.cache
                {
                    db.record_check(&key, self.now(), None, Some(problem))
                        .map_err(|e| e.to_string())?;
                }
                result
            })
            .await
            .clone()
    }
    async fn check_once(&self, repo: &str, pre: bool, force: bool) -> Result<Check, String> {
        let cached = self.cached(repo, pre)?;
        let now = self.now();
        if !force
            && !cached.stale
            && cached.problem.is_none()
            && cached.web_tag.is_none()
            && recent(cached.rest_at, now, FULL_REVIEW)
            && recent(cached.checked_at, now, TTL)
            && let Some(value) = cached.item(pre)
            && let Ok(release) = serde_json::from_value::<Release>(value)
        {
            return Ok(Check {
                release: Some(release),
                candidate: None,
                reused: true,
            });
        }
        let raw = self.read_release(repo, pre, !force).await?;
        if raw.is_none() && (pre || cached.bytes.is_some()) {
            return Err("未找到可访问的发行版，请核对仓库和访问权限".into());
        }
        let release = raw
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| "发布信息不完整")?;
        Ok(Check {
            release,
            candidate: None,
            reused: false,
        })
    }

    // Installation always requires a new REST response, even after a successful check.
    pub async fn release(&self, repo: &str, pre: bool) -> Result<Option<Release>, String> {
        self.read_release(repo, pre, false)
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| "无法核对安装包，请手动查看发布页".into())
    }
    pub(crate) async fn read_release(
        &self,
        repo: &str,
        pre: bool,
        conditional: bool,
    ) -> Result<Option<Value>, String> {
        self.read_verified(repo, pre, conditional, None).await
    }
    async fn read_verified(
        &self,
        repo: &str,
        pre: bool,
        conditional: bool,
        expected: Option<&str>,
    ) -> Result<Option<Value>, String> {
        if !valid_repo(repo) {
            return Err("仓库地址无效".into());
        }
        let cached = self.cached(repo, pre)?;
        let etag = if conditional
            && cached
                .item(pre)
                .is_some_and(|v| expected.is_none_or(|tag| v["tag_name"] == tag))
        {
            cached.etag.as_deref()
        } else {
            None
        };
        let Some((tag, bytes)) = self.fetch(&release_path(repo, pre), etag).await? else {
            return Ok(None);
        };
        let (tag, bytes) = if let Some(bytes) = bytes {
            (tag, bytes)
        } else {
            (
                cached.etag.unwrap_or_default(),
                cached.bytes.ok_or("缓存已丢失，请强制刷新")?,
            )
        };
        let raw: Value = serde_json::from_slice(&bytes).map_err(|_| "无法读取发布信息")?;
        let item = selected(&raw, pre)?;
        if let Some(value) = item {
            if expected.is_some_and(|tag| value["tag_name"] != tag) {
                return Err("网页与正式发布版的版本不一致，请手动核对发布页".into());
            }
            if value["draft"] != false || (!pre && value["prerelease"] != false) {
                return Err("无法确认发行版通道，请手动核对发布页".into());
            }
            serde_json::from_value::<Release>(value.clone()).map_err(|_| "发布信息不完整")?;
            if let Some(db) = &self.cache {
                db.record_check(&self.key(repo, pre), self.now(), Some((&tag, &bytes)), None)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(item.cloned())
    }

    pub(crate) async fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: String,
    ) -> Result<Option<T>, String> {
        match self.fetch(&path, None).await? {
            None => Ok(None),
            Some((_, Some(bytes))) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| "无法读取 GitHub 返回的数据".into()),
            _ => Err("GitHub 返回异常，请稍后再试".into()),
        }
    }
    async fn fetch(
        &self,
        path: &str,
        etag: Option<&str>,
    ) -> Result<Option<(String, Option<Vec<u8>>)>, String> {
        let _guard = self.requests.gate.lock().await;
        self.permit()?;
        let mut request = self.client.get(format!("{}/{path}", self.origin(false)));
        if let Some(tag) = etag.filter(|t| !t.is_empty()) {
            request = request.header(header::IF_NONE_MATCH, tag);
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| "无法连接 GitHub，请检查网络或代理设置")?;
        let status = response.status();
        let headers = response.headers().clone();
        // Honor a stop signal even if the error body is truncated or never arrives.
        let has_limit = status == StatusCode::TOO_MANY_REQUESTS
            || headers.contains_key(header::RETRY_AFTER)
            || headers
                .get("x-ratelimit-remaining")
                .is_some_and(|v| v == "0");
        let early = if has_limit {
            self.observe(status, &headers, &[])
        } else {
            Ok(())
        };
        if status != StatusCode::FORBIDDEN {
            early.clone()?;
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "读取 GitHub 数据超时")? {
            if bytes.len() + chunk.len() > 16 * 1024 * 1024 {
                return Err("GitHub 返回的数据过大".into());
            }
            bytes.extend_from_slice(&chunk);
        }
        if !has_limit {
            self.observe(status, &headers, &bytes)?;
        } else if status == StatusCode::FORBIDDEN {
            // A secondary limit may accompany remaining=0. Inspect its message
            // before releasing the gate, even though the primary pause is saved.
            if secondary_message(&bytes) && self.read_limit()?.web_retry_at.is_none() {
                self.throttle_web(status, &headers)?;
            }
            early?;
        }
        let tag = headers
            .get(header::ETAG)
            .and_then(|t| t.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        match status {
            StatusCode::NOT_MODIFIED if etag.is_some() => Ok(Some((tag, None))),
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(format!(
                "GitHub 权限不足（{}），请检查仓库和令牌权限",
                status.as_u16()
            )),
            StatusCode::OK => Ok(Some((tag, Some(bytes)))),
            _ => Err(format!("GitHub 返回 {}，请稍后重试", status.as_u16())),
        }
    }
}

pub(crate) fn with_proxy(
    builder: reqwest::ClientBuilder,
    mode: &ProxyMode,
) -> Result<reqwest::ClientBuilder, String> {
    Ok(match mode {
        ProxyMode::System => builder,
        ProxyMode::Direct => builder.no_proxy(),
        ProxyMode::Custom(url) => {
            builder.proxy(reqwest::Proxy::all(url).map_err(|_| "Invalid proxy")?)
        }
    })
}

#[async_trait]
impl ReleaseSource for GitHubReleaseSource {
    async fn latest(&self, repo: &str) -> Result<Option<Release>, String> {
        if !valid_repo(repo) {
            return Err("Invalid GitHub repository".into());
        }
        self.check_release(repo, false, false)
            .await
            .map(|c| c.release)
    }
    async fn repositories(&self, owner: &str) -> Result<Vec<String>, String> {
        if !valid_part(owner) {
            return Err("Invalid GitHub owner".into());
        }
        #[derive(Deserialize)]
        struct Project {
            full_name: String,
            private: Option<bool>,
            visibility: Option<String>,
            fork: bool,
            archived: bool,
        }
        let projects: Vec<Project> = self
            .get(format!("users/{owner}/repos?sort=pushed&per_page=100"))
            .await?
            .unwrap_or_default();
        // Reuse explicit public visibility from an existing anonymous scan only.
        if self.scope == "public"
            && let Some(db) = &self.cache
        {
            let keys = projects
                .iter()
                .filter(|p| {
                    valid_repo(&p.full_name)
                        && p.full_name
                            .split_once('/')
                            .is_some_and(|(o, _)| o.eq_ignore_ascii_case(owner))
                        && p.private == Some(false)
                        && p.visibility.as_deref() == Some("public")
                })
                .map(|p| self.key(&p.full_name, false))
                .collect::<Vec<_>>();
            db.remember_public(&keys).map_err(|e| e.to_string())?;
        }
        Ok(projects
            .into_iter()
            .filter(|p| !p.fork && !p.archived)
            .map(|p| p.full_name)
            .collect())
    }
}

#[cfg(test)]
mod tests;
