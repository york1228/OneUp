//! GitHub OAuth Device Flow (zero sensitive scopes, public read-only quota upgrade).
use crate::{
    source::{GitHubReleaseSource, Quota, with_proxy},
    storage::{AuthInfo, AuthKind, ProxyMode, SecretStore, StateStore},
};
use anyhow::{Context, Result, ensure};
use reqwest::{Client, header};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// GitHub OAuth App Client ID (Device Flow enabled, zero sensitive scopes).
/// Set to the registered OAuth App Client ID before releasing v0.2.2.
/// Can be overridden via `ONEUP_GITHUB_CLIENT_ID` for local development or tests.
pub const GITHUB_OAUTH_CLIENT_ID: &str = "Ov23lij0lBO8Vi7JJvUf";

pub const PREFILLED_TOKEN_URL: &str =
    "https://github.com/settings/tokens/new?description=OneUp&scopes=";

pub fn client_id() -> Option<String> {
    std::env::var("ONEUP_GITHUB_CLIENT_ID")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let trimmed = GITHUB_OAUTH_CLIENT_ID.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status")]
pub enum PollResult {
    Pending,
    SlowDown { interval: u64 },
    Denied,
    Expired,
    Authorized { login: Option<String>, quota: Quota },
}

pub struct OAuthClient {
    client: Client,
    web_origin: String,
    api_origin: String,
    allow_loopback: bool,
}

impl OAuthClient {
    pub fn configured(proxy: &ProxyMode) -> Result<Self> {
        let client = with_proxy(Client::builder(), proxy)
            .map_err(anyhow::Error::msg)?
            .user_agent(concat!("OneUp/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()
            .context("无法建立 GitHub 授权连接")?;
        Ok(Self {
            client,
            web_origin: "https://github.com".into(),
            api_origin: "https://api.github.com".into(),
            allow_loopback: false,
        })
    }

    #[cfg(test)]
    fn loopback(addr: std::net::SocketAddr) -> Result<Self> {
        ensure!(addr.ip().is_loopback(), "Expected loopback address");
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()?;
        let base = format!("http://{addr}");
        Ok(Self {
            client,
            web_origin: base.clone(),
            api_origin: base,
            allow_loopback: true,
        })
    }

    fn require_client_id(explicit: Option<&str>) -> Result<String> {
        let id = match explicit {
            Some(value) => {
                let trimmed = value.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            }
            None => client_id(),
        };
        id.context("尚未配置 GitHub OAuth Client ID，请先使用手动创建令牌方式")
    }

    pub async fn start_device_flow(&self, explicit_client_id: Option<&str>) -> Result<DeviceCode> {
        let id = Self::require_client_id(explicit_client_id)?;
        let url = format!("{}/login/device/code", self.web_origin);
        let response = self
            .client
            .post(url)
            .header(header::ACCEPT, "application/json")
            .form(&[("client_id", id.as_str()), ("scope", "")])
            .send()
            .await
            .context("无法连接 GitHub 授权服务，请检查网络或代理设置")?;
        ensure!(
            response.status().is_success(),
            "GitHub 授权请求失败（HTTP {}），请稍后重试",
            response.status().as_u16()
        );
        #[derive(Deserialize)]
        struct Raw {
            device_code: Option<String>,
            user_code: Option<String>,
            verification_uri: Option<String>,
            expires_in: Option<u64>,
            interval: Option<u64>,
            error_description: Option<String>,
            error: Option<String>,
        }
        let raw: Raw = response.json().await.context("无法读取 GitHub 授权响应")?;
        if let Some(err) = raw.error {
            let detail = raw.error_description.unwrap_or(err);
            anyhow::bail!("GitHub 授权启动失败：{detail}");
        }
        let device_code = raw
            .device_code
            .filter(|s| !s.is_empty())
            .context("缺少 device_code")?;
        let user_code = raw
            .user_code
            .filter(|s| !s.is_empty())
            .context("缺少 user_code")?;
        let verification_uri = raw
            .verification_uri
            .filter(|s| !s.is_empty())
            .context("缺少 verification_uri")?;
        ensure!(
            verification_uri.starts_with("https://github.com/")
                || (self.allow_loopback && verification_uri.starts_with(&self.web_origin)),
            "GitHub 授权地址异常，已取消"
        );
        Ok(DeviceCode {
            device_code,
            user_code,
            verification_uri,
            expires_in: raw.expires_in.unwrap_or(900).clamp(60, 3600),
            interval: raw.interval.unwrap_or(5).clamp(1, 60),
        })
    }

    pub async fn poll_token(
        &self,
        explicit_client_id: Option<&str>,
        device_code: &str,
        current_interval: u64,
    ) -> Result<RawPoll> {
        let id = Self::require_client_id(explicit_client_id)?;
        ensure!(!device_code.trim().is_empty(), "无效的授权会话");
        let url = format!("{}/login/oauth/access_token", self.web_origin);
        let response = self
            .client
            .post(url)
            .header(header::ACCEPT, "application/json")
            .form(&[
                ("client_id", id.as_str()),
                ("device_code", device_code),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ])
            .send()
            .await
            .context("查询 GitHub 授权状态失败，请检查网络或代理设置")?;
        ensure!(
            response.status().is_success(),
            "GitHub 授权状态查询失败（HTTP {}）",
            response.status().as_u16()
        );
        #[derive(Deserialize)]
        struct Raw {
            access_token: Option<String>,
            error: Option<String>,
            error_description: Option<String>,
            interval: Option<u64>,
        }
        let raw: Raw = response.json().await.context("无法读取 GitHub 授权状态")?;
        if let Some(token) = raw.access_token.filter(|s| !s.trim().is_empty()) {
            let login = self.fetch_login(&token).await;
            return Ok(RawPoll::Authorized { token, login });
        }
        match raw.error.as_deref() {
            Some("authorization_pending") => Ok(RawPoll::Pending),
            Some("slow_down") => {
                let next = raw
                    .interval
                    .unwrap_or(current_interval.saturating_add(5))
                    .max(current_interval.saturating_add(5));
                Ok(RawPoll::SlowDown { interval: next })
            }
            Some("access_denied") => Ok(RawPoll::Denied),
            Some("expired_token") => Ok(RawPoll::Expired),
            Some(other) => {
                let detail = raw.error_description.unwrap_or_else(|| other.to_owned());
                anyhow::bail!("GitHub 授权未完成：{detail}");
            }
            None => anyhow::bail!("GitHub 未返回授权结果，请重试"),
        }
    }

    async fn fetch_login(&self, token: &str) -> Option<String> {
        let url = format!("{}/user", self.api_origin);
        let response = self
            .client
            .get(url)
            .header(header::ACCEPT, "application/vnd.github+json")
            .header(header::AUTHORIZATION, format!("Bearer {}", token.trim()))
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        #[derive(Deserialize)]
        struct User {
            login: String,
        }
        response
            .json::<User>()
            .await
            .ok()
            .map(|u| u.login.trim().to_owned())
            .filter(|s| !s.is_empty())
    }
}

pub enum RawPoll {
    Pending,
    SlowDown {
        interval: u64,
    },
    Denied,
    Expired,
    Authorized {
        token: String,
        login: Option<String>,
    },
}

pub fn persist_authorized_token(
    store: &StateStore,
    secrets: &dyn SecretStore,
    token: &str,
    login: Option<String>,
) -> Result<()> {
    let trimmed = token.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_graphic()),
        "令牌格式无效"
    );
    secrets.set_github_token(trimmed)?;
    store.set_auth_info(Some(&AuthInfo {
        kind: AuthKind::OAuth,
        login,
    }))?;
    store.invalidate_all_checks()?;
    Ok(())
}

impl crate::desktop::Desktop {
    pub async fn start_github_device_flow(&self) -> Result<DeviceCode> {
        let proxy = self.store.settings()?.proxy;
        OAuthClient::configured(&proxy)?
            .start_device_flow(None)
            .await
    }

    pub async fn poll_github_device_flow(
        &self,
        device_code: &str,
        interval: u64,
    ) -> Result<PollResult> {
        let proxy = self.store.settings()?.proxy;
        let client = OAuthClient::configured(&proxy)?;
        match client.poll_token(None, device_code, interval).await? {
            RawPoll::Pending => Ok(PollResult::Pending),
            RawPoll::SlowDown { interval } => Ok(PollResult::SlowDown { interval }),
            RawPoll::Denied => Ok(PollResult::Denied),
            RawPoll::Expired => Ok(PollResult::Expired),
            RawPoll::Authorized { token, login } => {
                persist_authorized_token(
                    &self.store,
                    self.secrets.as_ref(),
                    &token,
                    login.clone(),
                )?;
                let source =
                    GitHubReleaseSource::configured(Some(token), Some(self.store.clone()), &proxy)
                        .map_err(anyhow::Error::msg)?;
                let quota = source
                    .test_connection()
                    .await
                    .unwrap_or_else(|_| source.quota());
                Ok(PollResult::Authorized { login, quota })
            }
        }
    }

    pub fn save_pat_token(&self, token: &str) -> Result<()> {
        let trimmed = token.trim();
        ensure!(
            !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_graphic()),
            "令牌格式无效"
        );
        self.secrets.set_github_token(trimmed)?;
        self.store.set_auth_info(Some(&AuthInfo {
            kind: AuthKind::Pat,
            login: None,
        }))?;
        self.store.invalidate_all_checks()?;
        Ok(())
    }

    pub fn clear_github_auth(&self) -> Result<()> {
        self.secrets.delete_github_token()?;
        self.store.set_auth_info(None)?;
        self.store.invalidate_all_checks()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{AppPaths, MemorySecrets, StateStore};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
    };

    #[tokio::test]
    async fn empty_client_id_fails_cleanly_without_network() {
        let client = OAuthClient::configured(&ProxyMode::Direct).unwrap();
        let err = client.start_device_flow(Some("")).await.unwrap_err();
        assert!(err.to_string().contains("Client ID"));
    }

    #[tokio::test]
    async fn device_flow_start_and_all_poll_states() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = seen.clone();
        let start_body = format!(
            r#"{{"device_code":"dev-123","user_code":"8F4A-2C9E","verification_uri":"http://{addr}/login/device","expires_in":900,"interval":5}}"#
        );
        let responses = vec![
            (200u16, start_body),
            (200, r#"{"error":"authorization_pending"}"#.into()),
            (200, r#"{"error":"slow_down","interval":12}"#.into()),
            (200, r#"{"error":"access_denied"}"#.into()),
            (200, r#"{"error":"expired_token"}"#.into()),
            (200, r#"{"access_token":"gho_test_token_value"}"#.into()),
            (200, r#"{"login":"octocat"}"#.into()),
            (200, r#"{"access_token":"gho_fallback_token"}"#.into()),
            (500, r#"{"message":"boom"}"#.into()),
        ];
        let worker = std::thread::spawn(move || {
            for (code, body) in responses {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap();
                seen_clone
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let resp = format!(
                    "HTTP/1.1 {code} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).unwrap();
            }
        });
        let client = OAuthClient::loopback(addr).unwrap();
        let started = client.start_device_flow(Some("cid-test")).await.unwrap();
        assert_eq!(started.device_code, "dev-123");
        assert_eq!(started.user_code, "8F4A-2C9E");
        assert_eq!(started.interval, 5);
        assert!(matches!(
            client
                .poll_token(Some("cid-test"), "dev-123", 5)
                .await
                .unwrap(),
            RawPoll::Pending
        ));
        assert!(matches!(
            client
                .poll_token(Some("cid-test"), "dev-123", 5)
                .await
                .unwrap(),
            RawPoll::SlowDown { interval: 12 }
        ));
        assert!(matches!(
            client
                .poll_token(Some("cid-test"), "dev-123", 12)
                .await
                .unwrap(),
            RawPoll::Denied
        ));
        assert!(matches!(
            client
                .poll_token(Some("cid-test"), "dev-123", 12)
                .await
                .unwrap(),
            RawPoll::Expired
        ));
        match client
            .poll_token(Some("cid-test"), "dev-123", 5)
            .await
            .unwrap()
        {
            RawPoll::Authorized { token, login } => {
                assert_eq!(token, "gho_test_token_value");
                assert_eq!(login.as_deref(), Some("octocat"));
                let dir = tempfile::tempdir().unwrap();
                let store = StateStore::open(&AppPaths::new(dir.path())).unwrap();
                let secrets = MemorySecrets::default();
                persist_authorized_token(&store, &secrets, &token, login).unwrap();
                assert_eq!(
                    secrets.github_token().unwrap().as_deref(),
                    Some("gho_test_token_value")
                );
                let info = store.auth_info().unwrap().unwrap();
                assert_eq!(info.kind, AuthKind::OAuth);
                assert_eq!(info.login.as_deref(), Some("octocat"));
            }
            _ => panic!("expected Authorized"),
        }
        match client
            .poll_token(Some("cid-test"), "dev-123", 5)
            .await
            .unwrap()
        {
            RawPoll::Authorized { token, login } => {
                assert_eq!(token, "gho_fallback_token");
                assert!(login.is_none());
            }
            _ => panic!("expected Authorized with None login"),
        }
        worker.join().unwrap();
        let reqs = seen.lock().unwrap();
        assert!(reqs[0].contains("POST /login/device/code "));
        assert!(reqs[0].contains("scope="));
        assert!(reqs[0].to_lowercase().contains("accept: application/json"));
        assert!(reqs[1].contains("POST /login/oauth/access_token "));
        assert!(reqs[6].contains("GET /user "));
    }
}
