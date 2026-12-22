use crate::storage::{ProxyMode, StateStore};
use async_trait::async_trait;
use reqwest::{Client, StatusCode, header};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Mutex, time::Duration};

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Asset {
    pub name: String,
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

#[derive(Default)]
struct Session {
    limit: Option<u32>,
    etags: HashMap<String, (String, Vec<u8>)>,
    remaining: Option<u32>,
    limited: Option<String>,
}
pub struct GitHubReleaseSource {
    cache: Option<StateStore>,
    client: Client,
    session: Mutex<Session>,
}

fn valid_part(s: &str) -> bool {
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
impl GitHubReleaseSource {
    pub fn new(token: Option<String>) -> Result<Self, String> {
        Self::configured(token, None, &ProxyMode::System)
    }
    pub async fn release(
        &self,
        repo: &str,
        include_prerelease: bool,
    ) -> Result<Option<Release>, String> {
        if !include_prerelease {
            return self.latest(repo).await;
        }
        if !valid_repo(repo) {
            return Err("Invalid GitHub repository".into());
        }
        #[derive(Deserialize)]
        struct Item {
            draft: bool,
            #[serde(flatten)]
            release: Release,
        }
        let items: Vec<Item> = self
            .get(format!("repos/{repo}/releases"))
            .await?
            .unwrap_or_default();
        Ok(items.into_iter().find(|i| !i.draft).map(|i| i.release))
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
        if let Some(t) = token
            .or_else(|| std::env::var("GITHUB_TOKEN").ok())
            .filter(|x| !x.trim().is_empty())
        {
            let mut auth = header::HeaderValue::from_str(&format!("Bearer {}", t.trim()))
                .map_err(|_| "Invalid token format")?;
            auth.set_sensitive(true);
            headers.insert(header::AUTHORIZATION, auth);
        }
        // Keep reqwest's automatic environment and Windows system proxy discovery.
        let client = with_proxy(Client::builder(), proxy)?
            .user_agent(concat!("OneUp/", env!("CARGO_PKG_VERSION")))
            .default_headers(headers)
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            cache,
            client,
            session: Mutex::default(),
        })
    }
    pub fn remaining(&self) -> Option<u32> {
        self.session.lock().unwrap().remaining
    }
    pub fn quota(&self) -> Quota {
        let s = self.session.lock().unwrap();
        Quota {
            remaining: s.remaining,
            limit: s.limit,
        }
    }
    pub async fn test_connection(&self) -> Result<Quota, String> {
        #[derive(Deserialize)]
        struct Response {
            rate: Quota,
        }
        self.get::<Response>("rate_limit".into())
            .await?
            .map(|r| r.rate)
            .ok_or_else(|| "GitHub 未返回配额".into())
    }

    pub(crate) async fn get<T: serde::de::DeserializeOwned>(
        &self,
        path: String,
    ) -> Result<Option<T>, String> {
        let request = self.client.get(format!("https://api.github.com/{path}"));
        self.fetch(path, request).await
    }

    async fn fetch<T: serde::de::DeserializeOwned>(
        &self,
        path: String,
        mut request: reqwest::RequestBuilder,
    ) -> Result<Option<T>, String> {
        let key = path
            .strip_prefix("repos/")
            .and_then(|p| p.strip_suffix("/releases/latest"))
            .unwrap_or(&path);
        let cached = match &self.cache {
            Some(db) => db.cached(key).map_err(|e| e.to_string())?,
            None => self.session.lock().unwrap().etags.get(&path).cloned(),
        };
        {
            let session = self.session.lock().unwrap();
            if let Some(reason) = &session.limited {
                return Err(reason.clone());
            }
            if let Some((tag, _)) = &cached
                && !tag.is_empty()
            {
                request = request.header(header::IF_NONE_MATCH, tag);
            }
        }
        let response = request.send().await.map_err(|e| e.to_string())?;
        let status = response.status();
        let value = |k: &str| response.headers().get(k).and_then(|v| v.to_str().ok());
        let tag = value("etag").map(str::to_owned);
        {
            let mut session = self.session.lock().unwrap();
            session.limit = value("x-ratelimit-limit")
                .and_then(|s| s.parse().ok())
                .or(session.limit);
            let remaining = value("x-ratelimit-remaining").and_then(|v| v.parse().ok());
            if let Some(left) = remaining {
                // Concurrent requests can finish in a different order from dispatch.
                session.remaining = Some(session.remaining.map_or(left, |old| old.min(left)));
            }
            if remaining == Some(0)
                || status == StatusCode::TOO_MANY_REQUESTS
                || value("retry-after").is_some()
            {
                let msg = format!(
                    "GitHub rate limit reached (reset Unix {}, retry-after {}s). Check GITHUB_TOKEN or retry later.",
                    value("x-ratelimit-reset").unwrap_or("unknown"),
                    value("retry-after").unwrap_or("unknown")
                );
                session.limited = Some(msg.clone());
                if !status.is_success() && status != StatusCode::NOT_MODIFIED {
                    return Err(msg);
                }
            }
            if status == StatusCode::NOT_MODIFIED {
                let (_, body) = cached.as_ref().ok_or("304 without cached data")?;
                return serde_json::from_slice(body)
                    .map(Some)
                    .map_err(|e| e.to_string());
            }
        }
        if status == StatusCode::NOT_FOUND {
            if let Some(db) = &self.cache {
                db.invalidate_cache(key).map_err(|e| e.to_string())?;
            }
            return Ok(None);
        }
        if !status.is_success() {
            return Err(format!(
                "GitHub {status} for {path} (check token, permissions or secondary rate limit)"
            ));
        }
        let bytes = response.bytes().await.map_err(|e| e.to_string())?;
        let parsed = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        if let Some(db) = &self.cache {
            // Keep release notes even when a proxy strips the optional ETag.
            if tag.is_some() || path.starts_with("repos/") {
                db.cache(key, tag.as_deref().unwrap_or_default(), &bytes)
                    .map_err(|e| e.to_string())?;
            }
        } else if let Some(etag) = tag {
            self.session
                .lock()
                .unwrap()
                .etags
                .insert(path, (etag, bytes.to_vec()));
        }
        Ok(Some(parsed))
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Quota {
    pub remaining: Option<u32>,
    pub limit: Option<u32>,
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
        self.get(format!("repos/{repo}/releases/latest")).await
    }
    async fn repositories(&self, owner: &str) -> Result<Vec<String>, String> {
        if !valid_part(owner) {
            return Err("Invalid GitHub owner".into());
        }
        #[derive(Deserialize)]
        struct Project {
            full_name: String,
            fork: bool,
            archived: bool,
        }
        let projects: Vec<Project> = self
            .get(format!("users/{owner}/repos?sort=pushed&per_page=100"))
            .await?
            .unwrap_or_default();
        Ok(projects
            .into_iter()
            .filter(|p| !p.fork && !p.archived)
            .map(|p| p.full_name)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    #[tokio::test]
    async fn conditional_get_and_quota_exhaustion() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/release", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (index, (status, headers, body)) in [
                ("200 OK", "ETag: \"v1\"\r\nX-RateLimit-Remaining: 1", "[1]"),
                ("304 Not Modified", "X-RateLimit-Remaining: 1", ""),
                (
                    "403 Forbidden",
                    "X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: 123",
                    "",
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let (mut socket, _) = listener.accept().unwrap();
                let request = BufReader::new(&socket)
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|s| !s.is_empty())
                    .collect::<Vec<_>>();
                assert_eq!(
                    request
                        .iter()
                        .any(|s| s.eq_ignore_ascii_case("if-none-match: \"v1\"")),
                    index > 0
                );
                write!(socket,"HTTP/1.1 {status}\r\n{headers}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        let temp = tempfile::tempdir().unwrap();
        let paths = crate::storage::AppPaths::new(temp.path());
        let open = || GitHubReleaseSource {
            cache: Some(StateStore::open(&paths).unwrap()),
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap(),
            session: Mutex::default(),
        };
        let first = open();
        let path = "repos/demo/demo/releases/latest";
        assert_eq!(
            first
                .fetch::<Vec<i32>>(path.into(), first.client.get(&url))
                .await
                .unwrap(),
            Some(vec![1])
        );
        drop(first);
        let source = open();
        let fetch = || source.fetch::<Vec<i32>>(path.into(), source.client.get(&url));
        assert_eq!(fetch().await.unwrap(), Some(vec![1]));
        assert_eq!(source.remaining(), Some(1));
        for _ in 0..2 {
            assert!(fetch().await.unwrap_err().contains("123"));
        }
        assert_eq!(source.remaining(), Some(0));
        server.join().unwrap();
    }
}
