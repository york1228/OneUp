use super::*;
use crate::{
    InstallMode,
    desktop::{CheckState, Desktop},
    resolver::Status,
    storage::{AppPaths, ManagedApp, MemorySecrets},
};
use serde_json::json;
use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::atomic::{AtomicI64, Ordering},
};

#[derive(Default)]
struct Network {
    source_only: bool,
    web: usize,
    expanded: usize,
    downloads: usize,
    pages: bool,
    broken: Option<String>,
    corrupt: bool,
    changed_digest: bool,
    page_throttle: bool,
    rest: usize,
    changes: usize,
    status: HashMap<String, u16>,
    bad_redirect: bool,
    web_limited: bool,
    conditional: usize,
    auth: usize,
    not_modified: bool,
    exhausted: bool,
}
struct Fixture {
    _dir: tempfile::TempDir,
    desktop: Desktop,
    url: String,
    clock: Arc<AtomicI64>,
    net: Arc<Mutex<Network>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Fixture {
    fn new(n: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path().join("data"));
        let desktop = Desktop::new(paths, Arc::new(MemorySecrets::default())).unwrap();
        for i in 0..n {
            let name = format!("app{i}");
            let home = dir.path().join(&name);
            std::fs::create_dir(&home).unwrap();
            let exe = home.join(format!("{name}.exe"));
            std::fs::write(&exe, b"fixture").unwrap();
            std::fs::write(home.join("package.json"), br#"{"version":"1.0.0"}"#).unwrap();
            let a = ManagedApp::new(name, exe, InstallMode::UserInstaller, format!("Org/app{i}"))
                .unwrap();
            desktop.store.save(&a).unwrap();
            desktop
                .store
                .remember_public(&[format!("public:repos/org/app{i}/releases/latest")])
                .unwrap();
        }
        let clock = Arc::new(AtomicI64::new(100000));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let net = Arc::new(Mutex::new(Network::default()));
        let state = net.clone();
        let thread = std::thread::spawn(move || {
            for socket in listener.incoming() {
                let mut socket = socket.unwrap();
                let lines: Vec<_> = BufReader::new(&socket)
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|s| !s.is_empty())
                    .collect();
                if lines.is_empty() {
                    break;
                }
                let mut net = state.lock().unwrap();
                let auth = lines
                    .iter()
                    .any(|s| s.to_ascii_lowercase().starts_with("authorization:"));
                let conditional = lines
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case("if-none-match: \"v1\""));
                let line = &lines[0];
                let path = line.split_whitespace().nth(1).unwrap().to_ascii_lowercase();
                let name = path
                    .split('/')
                    .find(|s| s.starts_with("app"))
                    .unwrap_or("app0");
                let updated = name[3..].parse::<usize>().unwrap() < net.changes;
                let tag = if updated { "v2.0.0" } else { "v1.0.0" };
                let mut headers = String::new();
                let mut body = String::new();
                let code = if line.starts_with("HEAD ") {
                    net.web += 1;
                    assert!(!auth);
                    let owner = if net.bad_redirect { "foreign" } else { "Org" };
                    headers = format!(
                        "Location: https://github.com/{owner}/{name}/releases/tag/{tag}\r\n"
                    );
                    if net.web_limited { 429 } else { 302 }
                } else if path.contains("/expanded_assets/") {
                    net.expanded += 1;
                    assert!(!auth);
                    headers = "Content-Type: text/html; charset=utf-8\r\n".into();
                    let file = format!("{name}-setup.exe");
                    let sha = if net.changed_digest {
                        "b".repeat(64)
                    } else {
                        format!("{:x}", Sha256::digest(b"test"))
                    };
                    if net.page_throttle {
                        headers.push_str("Retry-After: 80\r\n");
                        429
                    } else if !net.pages || net.broken.as_deref() == Some(name) {
                        404
                    } else {
                        body = format!(
                            r#"<div class="Box"><ul><li class="Box-row"><a href="/Org/{name}/releases/download/{tag}/{file}"><span>{file}</span></a><span class="Truncate-text">sha256:{sha}</span><clipboard-copy id="clipboard-button-sha256:{sha}" aria-label="Copy to clipboard digest for {file}" value="sha256:{sha}"></clipboard-copy></li></ul></div>"#
                        );
                        200
                    }
                } else if path.contains("/releases/download/") {
                    assert!(!auth);
                    assert_eq!(
                        path,
                        format!("/org/{name}/releases/download/{tag}/{name}-setup.exe")
                    );
                    net.downloads += 1;
                    body = if net.corrupt { "evil" } else { "test" }.into();
                    200
                } else {
                    net.rest += 1;
                    if auth {
                        net.auth += 1;
                    }
                    if conditional {
                        net.conditional += 1;
                    }
                    let code = if path == "/repos/org/app0" {
                        200
                    } else {
                        net.status.get(name).copied().unwrap_or(200)
                    };
                    match code {
                        403 if net.exhausted => {
                            headers =
                                "X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: 100600\r\n".into();
                        }
                        403 => body = r#"{"message":"Resource not accessible"}"#.into(),
                        429 => headers = "Retry-After: 95\r\n".into(),
                        200 => {
                            headers="ETag: \"v1\"\r\nX-RateLimit-Remaining: 40\r\nX-RateLimit-Limit: 60\r\n".into();
                            let mut item = json!({"tag_name":tag,"draft":false,"prerelease":false,"assets":[{"name":format!("{name}-setup.exe"),"digest":format!("sha256:{}","a".repeat(64))}],"body":"notes"});
                            if net.source_only {
                                item["assets"] = json!([]);
                            }
                            body = if path == "/repos/org/app0" {
                                json!({"full_name":"Org/app0"}).to_string()
                            } else if path.starts_with("/users/") {
                                json!([{"full_name":"org/app0","visibility":"public","private":false,"fork":false,"archived":false},{"full_name":"org/app1","private":true,"visibility":"private","fork":false,"archived":false},{"full_name":"other/app2","private":false,"visibility":"public","fork":false,"archived":false}]).to_string()
                            } else if path.ends_with("/releases") {
                                json!([{"draft":true},{"draft":false,"prerelease":true,"tag_name":"v3.0.0-rc.1","assets":[]},item]).to_string()
                            } else {
                                item.to_string()
                            };
                        }
                        _ => {}
                    }
                    if net.not_modified && conditional {
                        body.clear();
                        304
                    } else {
                        code
                    }
                };
                write!(socket,"HTTP/1.1 {code} Mock\r\n{headers}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        Self {
            _dir: dir,
            desktop,
            url,
            clock,
            net,
            thread: Some(thread),
        }
    }
    fn source(&self, token: &str) -> GitHubReleaseSource {
        let mut client = GitHubReleaseSource::configured(
            Some(token.into()),
            Some(self.desktop.store.clone()),
            &ProxyMode::Direct,
        )
        .unwrap();
        client.mock = Some((self.url.clone(), self.clock.clone()));
        client
    }
    fn advance(&self, seconds: i64) {
        self.clock.fetch_add(seconds, Ordering::SeqCst);
    }
    fn files(&self, n: usize, downloads: usize) {
        let mut net = self.net.lock().unwrap();
        println!("expanded={} downloads={}", net.expanded, net.downloads);
        assert_eq!((net.expanded, net.downloads), (n, downloads));
        net.expanded = 0;
        net.downloads = 0;
    }
    fn counts(&self, stage: &str, web: usize, rest: usize) {
        let mut net = self.net.lock().unwrap();
        println!("{stage}: web={} REST={}", net.web, net.rest);
        assert_eq!((net.web, net.rest), (web, rest), "{stage}");
        net.rest = 0;
        net.web = 0;
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        drop(TcpStream::connect(self.url.trim_start_matches("http://")).unwrap());
        self.thread.take().unwrap().join().unwrap();
    }
}

#[tokio::test]
async fn nine_and_thirty_apps() {
    for n in [9, 30] {
        let f = Fixture::new(n);
        let source = f.source("");
        let all = |force| f.desktop.check_with(None, force, &source);
        let result = all(false).await.unwrap();
        assert!(
            result
                .items
                .iter()
                .all(|r| r.report.status == Status::Current)
        );
        f.counts("cold", n, 0);
        f.advance(TTL - 1);
        assert!(
            all(false)
                .await
                .unwrap()
                .items
                .iter()
                .all(|r| matches!(r.check_state, CheckState::Cached))
        );
        f.counts("cached", 0, 0);
        f.advance(1);
        all(false).await.unwrap();
        f.counts("expired unchanged", n, 0);
        f.advance(TTL);
        f.net.lock().unwrap().changes = 2;
        let rows = all(false).await.unwrap().items;
        assert_eq!(
            rows.iter()
                .filter(|r| r.report.status == Status::UpdateAvailable)
                .count(),
            2
        );
        f.counts("two changed", n, 2);
        all(true).await.unwrap();
        f.counts("force", n, 2);
        f.advance(FULL_REVIEW);
        f.net.lock().unwrap().not_modified = true;
        assert!(
            all(false)
                .await
                .unwrap()
                .items
                .iter()
                .all(|r| r.checked_at == Some(100000 + 2 * TTL + FULL_REVIEW))
        );
        f.counts("daily 304", n, 2);
        assert!(f.net.lock().unwrap().conditional >= 2);
    }
}

#[tokio::test]
async fn forced_check_groups_bindings_by_repo_and_channel() {
    let f = Fixture::new(3);
    let client = f.source("");
    for (index, mut app) in f.desktop.store.apps().unwrap().into_iter().enumerate() {
        app.repository = if index == 0 {
            "Org/APP0".into()
        } else {
            "org/app0".into()
        };
        app.include_prerelease = index == 2;
        f.desktop.store.save(&app).unwrap();
    }
    let result = f.desktop.check_with(None, true, &client).await.unwrap();
    assert_eq!(result.items.len(), 3);
    assert_eq!(
        result
            .items
            .iter()
            .filter(|r| r.report.latest.as_deref() == Some("v1.0.0"))
            .count(),
        2
    );
    f.counts("three bindings, two channels", 1, 1);
}

#[tokio::test]
async fn single_and_batch_share_flight_but_installation_refetches() {
    let f = Fixture::new(9);
    let a = f.source("");
    let b = f.source("");
    let first = f.desktop.store.apps().unwrap().remove(0);
    let (all, one) = tokio::join!(
        f.desktop.check_with(None, false, &a),
        f.desktop.check_with(Some(first.id.clone()), false, &b)
    );
    assert_eq!(all.unwrap().items.len(), 9);
    assert_eq!(one.unwrap().items.len(), 1);
    f.counts("single + batch", 9, 0);
    let (one, two) = tokio::join!(
        a.check_release("ORG/APP0", false, true),
        b.check_release("org/app0", false, true)
    );
    one.unwrap();
    two.unwrap();
    f.counts("concurrent force", 0, 1);
    f.net.lock().unwrap().changes = 1;
    assert_eq!(
        a.release("Org/app0", false)
            .await
            .unwrap()
            .unwrap()
            .tag_name,
        "v2.0.0"
    );
    assert_eq!(f.net.lock().unwrap().conditional, 0);
    f.counts("install preflight", 0, 1);
}

#[tokio::test]
async fn primary_pause_preserves_public_discovery_across_restart() {
    let f = Fixture::new(9);
    let a = f.source("");
    let first = f.desktop.store.apps().unwrap().remove(0);
    {
        let mut net = f.net.lock().unwrap();
        net.changes = 9;
        net.exhausted = true;
        net.status.insert(first.name.clone(), 403);
    }
    let batch = f.desktop.check_with(None, false, &a).await.unwrap();
    assert_eq!(batch.quota.retry_at, Some(100600));
    assert!(!batch.quota.secondary);
    assert!(batch.items.iter().all(|r| r.version_only
        && r.report.latest.as_deref() == Some("v2.0.0")
        && r.report.matched_asset.is_none()
        && r.reviewed_digest.is_none()
        && r.notes.is_none()));
    f.counts("cold first REST limited", 9, 1);
    f.files(9, 0);
    let mut b = f.source("");
    b.cache = Some(StateStore::open(&f.desktop.paths).unwrap());
    assert!(b.release("org/app0", false).await.is_err());
    assert!(b.test_connection().await.is_err());
    f.desktop.check_with(None, false, &b).await.unwrap();
    f.counts("reopened cached and install blocked", 0, 0);
    f.files(0, 0);
    f.advance(300);
    let rows = f.desktop.check_with(None, false, &b).await.unwrap().items;
    assert!(
        rows.iter()
            .all(|r| r.version_only && matches!(r.check_state, CheckState::Checked))
    );
    f.counts("persisted REST zero", 9, 0);
    f.files(9, 0);
    f.net.lock().unwrap().bad_redirect = true;
    let held = f.desktop.check_with(None, true, &b).await.unwrap().items;
    assert!(
        held.iter()
            .all(|r| matches!(r.check_state, CheckState::Deferred)
                && r.report.error.is_none()
                && r.checked_at == Some(100300)
                && r.report.latest.as_deref() == Some("v2.0.0"))
    );
    f.counts("web unavailable, API paused", 9, 0);
    f.advance(300);
    {
        let mut net = f.net.lock().unwrap();
        net.bad_redirect = false;
        net.status.clear();
    }
    let rows = f.desktop.check_with(None, false, &b).await.unwrap().items;
    assert!(
        rows.iter()
            .all(|r| !r.version_only && r.reviewed_digest.is_some())
    );
    f.counts("recovered", 9, 9);
}
#[tokio::test]
async fn mixed_visibility_and_web_throttle() {
    let f = Fixture::new(3);
    let a = f.source("");
    let mut apps = f.desktop.store.apps().unwrap();
    apps[1].include_prerelease = true;
    f.desktop.store.save(&apps[1]).unwrap();
    f.desktop
        .store
        .allow_public_web(&[a.key(&apps[2].repository, false)], false)
        .unwrap();
    let rows = f.desktop.check_with(None, false, &a).await.unwrap().items;
    assert_eq!(rows.iter().filter(|r| r.version_only).count(), 1);
    f.counts("public, prerelease and disabled", 1, 2);
    f.desktop
        .check_with(None, false, &f.source("fixture-token"))
        .await
        .unwrap();
    f.counts("authorized", 0, 3);
    f.net.lock().unwrap().web_limited = true;
    let stopped = f.desktop.check_with(None, true, &a).await.unwrap();
    assert!(stopped.quota.secondary);
    assert!(
        stopped
            .items
            .iter()
            .all(|r| matches!(r.check_state, CheckState::Limited | CheckState::Deferred))
    );
    f.desktop
        .check_with(None, true, &f.source("fixture-token"))
        .await
        .unwrap();
    f.counts("web throttle also stops REST", 1, 0);
}
#[tokio::test]
async fn channel_permission_error_and_secondary_limits() {
    let f = Fixture::new(9);
    let a = f.source("");
    f.net
        .lock()
        .unwrap()
        .status
        .extend([("app2".into(), 403), ("app3".into(), 500)]);
    f.net.lock().unwrap().bad_redirect = true;
    let batch = f.desktop.check_with(None, false, &a).await.unwrap();
    assert_eq!(
        batch
            .items
            .iter()
            .filter(|r| matches!(r.check_state, CheckState::Failed))
            .count(),
        2
    );
    assert!(batch.quota.retry_at.is_none());
    f.counts("partial failure", 9, 9);
    let private = f.source("fake-secret");
    let other = f.source("another-fake-secret");
    assert!(!private.key("org/app0", false).contains("fake-secret"));
    for source in [&private, &other] {
        assert!(source.cached("Org/app0", false).unwrap().bytes.is_none());
        source
            .check_release("Org/app0", false, false)
            .await
            .unwrap();
    }
    assert_eq!(
        a.check_release("Org/app0", true, false)
            .await
            .unwrap()
            .release
            .unwrap()
            .tag_name,
        "v3.0.0-rc.1"
    );
    assert_eq!(
        a.check_release("Org/app0", false, false)
            .await
            .unwrap()
            .release
            .unwrap()
            .tag_name,
        "v1.0.0"
    );
    f.counts("two scopes and prerelease", 0, 3);
    assert_eq!(f.net.lock().unwrap().auth, 2);
    f.net.lock().unwrap().status.insert("app0".into(), 429);
    assert!(a.check_release("Org/app0", false, true).await.is_err());
    assert_eq!(a.quota().retry_at, Some(100095));
    assert!(a.quota().secondary);
    assert_eq!(private.quota().retry_at, Some(100095));
    assert!(a.bound_version("Org/app0", false, true).await.is_err());
    f.advance(94);
    assert!(a.check_release("Org/app1", false, true).await.is_err());
    f.counts("retry-after", 0, 1);
    f.advance(1);
    a.check_release("Org/app1", false, true).await.unwrap();
    f.counts("retry after deadline", 0, 1);
}
#[tokio::test]
async fn untrusted_redirect_uses_rest_but_throttling_does_not() {
    let f = Fixture::new(1);
    let a = f.source("");
    a.bound_version("org/app0", false, false).await.unwrap();
    f.counts("cold", 1, 0);
    f.net.lock().unwrap().bad_redirect = true;
    f.advance(TTL);
    a.bound_version("org/app0", false, false).await.unwrap();
    f.counts("wrong repository", 1, 1);
    f.net.lock().unwrap().web_limited = true;
    f.advance(TTL);
    assert!(a.bound_version("org/app0", false, false).await.is_err());
    assert_eq!(a.quota().retry_at, Some(100660));
    f.counts("web throttled", 1, 0);
    f.advance(60);
    f.net.lock().unwrap().web_limited = false;
    f.net.lock().unwrap().status.insert("app0".into(), 429);
    assert!(a.bound_version("org/app0", false, false).await.is_err());
    f.counts("website restored, wrong repository, REST throttled", 1, 1);
}
#[test]
fn strict_redirect_and_backoff() {
    for bad in [
        "http://github.com/o/r/releases/tag/v1",
        "https://github.com@evil/o/r/releases/tag/v1",
        "https://github.com/x/r/releases/tag/v1",
        "https://github.com/o/r/releases/tag/%2e%2e",
        "https://github.com/o/r/releases/tag/v1?url=evil",
        "https://github.com/o/r/releases/tag/..",
        "//github.com/o/r/releases/tag/v1",
        "https://github.com/o/r/releases/tag/v1/evil",
    ] {
        assert_eq!(redirect_tag("o/r", bad), None);
    }
    assert_eq!(
        redirect_tag("O/R", "https://github.com/o/r/releases/tag/v1.2.0"),
        Some("v1.2.0")
    );
    let mut q = Quota::default();
    let mut h = header::HeaderMap::new();
    q.update(1, StatusCode::FORBIDDEN, &h, true);
    assert_eq!(q.retry_at, Some(61));
    q = q.at(61);
    q.update(61, StatusCode::TOO_MANY_REQUESTS, &h, false);
    assert_eq!(q.retry_at, Some(181));
    h.insert(
        header::RETRY_AFTER,
        "Thu, 01 Jan 1970 00:05:00 GMT".parse().unwrap(),
    );
    q.update(181, StatusCode::TOO_MANY_REQUESTS, &h, false);
    assert_eq!(q.retry_at, Some(300));
    h.insert("x-ratelimit-remaining", "0".parse().unwrap());
    h.insert("x-ratelimit-reset", "400".parse().unwrap());
    q.update(200, StatusCode::OK, &h, false);
    assert_eq!(q.retry_at, Some(400));
    assert_eq!(q.remaining, Some(0));
    h.insert(header::RETRY_AFTER, "250".parse().unwrap());
    q.update(200, StatusCode::FORBIDDEN, &h, false);
    assert_eq!(q.retry_at, Some(450));
}

#[tokio::test]
async fn a_successful_final_response_pauses_without_losing_its_result() {
    let f = Fixture::new(1);
    let source = f.source("");
    source
        .check_release("org/app0", false, false)
        .await
        .unwrap();
    let mut headers = header::HeaderMap::new();
    headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
    headers.insert("x-ratelimit-reset", "100200".parse().unwrap());
    source.observe(StatusCode::OK, &headers, &[]).unwrap();
    f.counts("last success", 0, 1);
    let reopened = f.source("");
    assert!(
        reopened
            .check_release("org/app0", false, false)
            .await
            .unwrap()
            .reused
    );
    assert!(
        reopened
            .check_release("org/app1", false, true)
            .await
            .is_err()
    );
    assert!(
        reopened
            .get::<Value>("repos/org/app0/releases/tags/v1".into())
            .await
            .is_err()
    );
    f.counts("cached and rollback during pause", 0, 0);
    f.advance(200);
    let data = br#"{"message":"You have exceeded a secondary rate limit."}"#;
    assert!(
        reopened
            .observe(StatusCode::FORBIDDEN, &header::HeaderMap::new(), data)
            .is_err()
    );
    assert!(reopened.quota().secondary);
    assert!(reopened.quota().retry_at.unwrap() >= 100260);
}
#[tokio::test]
async fn legacy_cache_does_not_grant_web_access_or_supply_an_asset() {
    let f = Fixture::new(0);
    let a = f.source("");
    let repo = "Org/app0";
    let db = &f.desktop.store;
    db.record_check(
        repo,
        100000,
        Some(("old", br#"{"tag_name":"v9.0.0","assets":[]}"#)),
        None,
    )
    .unwrap();
    let cached = a.cached(repo, false).unwrap();
    assert_eq!(a.web_access(false, &cached), WebAccess::Unconfirmed);
    assert!(cached.bytes.is_none());
    db.allow_public_web(&[a.key(repo, false)], true).unwrap();
    assert_eq!(
        a.web_access(false, &a.cached(repo, false).unwrap()),
        WebAccess::Unconfirmed
    );
    db.remember_public(&[a.key(repo, false)]).unwrap();
    let mut h = header::HeaderMap::new();
    h.insert("x-ratelimit-remaining", "0".parse().unwrap());
    h.insert("x-ratelimit-reset", "100600".parse().unwrap());
    a.observe(StatusCode::OK, &h, &[]).unwrap();
    let found = a.bound_version(repo, false, false).await.unwrap();
    assert!(found.release.is_none());
    assert_eq!(found.candidate.as_deref(), Some("v1.0.0"));
    assert!(a.release(repo, false).await.is_err());
    f.counts("upgrade with no API quota", 1, 0);
    f.net.lock().unwrap().web_limited = true;
    assert!(a.bound_version(repo, false, true).await.is_err());
    assert_eq!(a.quota().web_retry_at, Some(100060));
    assert_eq!(a.quota().retry_at, Some(100600));
    f.advance(60);
    f.net.lock().unwrap().web_limited = false;
    assert!(a.bound_version(repo, false, true).await.is_ok());
    assert!(a.release(repo, false).await.is_err());
    f.counts("web hold expires before primary", 2, 0);
}
#[tokio::test]
async fn review_only_pending_even_inside_ttl_and_stop_again() {
    let f = Fixture::new(9);
    let source = f.source("");
    f.net.lock().unwrap().changes = 5;
    let mut h = header::HeaderMap::new();
    h.insert("x-ratelimit-remaining", "0".parse().unwrap());
    h.insert("x-ratelimit-reset", "100030".parse().unwrap());
    source.observe(StatusCode::OK, &h, &[]).unwrap();
    let rows = f
        .desktop
        .check_with(None, false, &source)
        .await
        .unwrap()
        .items;
    let ids: Vec<_> = rows
        .iter()
        .filter(|r| r.report.status == Status::UpdateAvailable)
        .map(|r| r.binding.id.clone())
        .collect();
    assert_eq!(ids.len(), 5);
    assert!(
        rows.iter()
            .all(|r| r.version_only && r.report.matched_asset.is_none())
    );
    f.counts("nine with five new", 9, 0);
    let review = |which| f.desktop.check_targets(None, false, &source, Some(which));
    review(&ids).await.unwrap();
    f.counts("before deadline", 0, 0);
    f.advance(30);
    let single = review(&ids[..1]).await.unwrap();
    assert!(single.items[0].reviewed_digest.is_some());
    f.counts("one inside TTL", 0, 1);
    f.net.lock().unwrap().status.insert("app2".into(), 429);
    let partial = review(&ids).await.unwrap();
    assert!(partial.quota.secondary);
    assert_eq!(partial.items.iter().filter(|r| r.version_only).count(), 3);
    f.counts("partial, limited again", 0, 2);
    f.advance(95);
    f.net.lock().unwrap().status.clear();
    let all = review(&ids).await.unwrap();
    assert!(all.items.iter().all(|r| r.reviewed_digest.is_some()));
    f.counts("resume only pending inside TTL", 0, 3);
    review(&ids).await.unwrap();
    f.counts("already complete", 0, 0);
}

#[tokio::test]
async fn unknown_uses_api_then_learns_and_respects_opt_out() {
    let f = Fixture::new(0);
    let s = f.source("");
    let repo = "org/app0";
    let db = &f.desktop.store;
    s.bound_version(repo, false, false).await.unwrap();
    f.counts("unproven name", 0, 1);
    f.advance(TTL);
    s.bound_version(repo, false, false).await.unwrap();
    f.counts("anonymous REST proves public", 1, 0);
    db.allow_public_web(&[s.key(repo, false)], false).unwrap();
    f.advance(TTL);
    s.bound_version(repo, false, false).await.unwrap();
    f.counts("prior opt out", 0, 1);
    let mut h = header::HeaderMap::new();
    h.insert("x-ratelimit-remaining", "0".parse().unwrap());
    s.observe(StatusCode::OK, &h, &[]).unwrap();
    assert!(s.bound_version("org/app9", false, false).await.is_err());
    f.counts("unknown when limited", 0, 0);
}
#[tokio::test]
async fn owner_listing_only_learns_visible_anonymous_same_owner_projects() {
    let f = Fixture::new(0);
    let anon = f.source("");
    f.source("fake").repositories("org").await.unwrap();
    let access = |repo| anon.web_access(false, &anon.cached(repo, false).unwrap());
    assert_eq!(access("org/app0"), WebAccess::Unconfirmed);
    anon.repositories("org").await.unwrap();
    assert_eq!(access("org/app0"), WebAccess::Public);
    assert_eq!(access("org/app1"), WebAccess::Unconfirmed);
    assert_eq!(access("other/app2"), WebAccess::Unconfirmed);
    anon.bound_version("ORG/APP0", false, false).await.unwrap();
    f.counts("two existing listings, one proven repository", 1, 2);
}
fn exhausted(f: &Fixture) -> GitHubReleaseSource {
    let s = f.source("");
    let mut h = header::HeaderMap::new();
    h.insert("x-ratelimit-remaining", "0".parse().unwrap());
    h.insert("x-ratelimit-reset", "100600".parse().unwrap());
    s.observe(StatusCode::OK, &h, &[]).unwrap();
    s
}
#[tokio::test]
async fn five_updates_rest_or_expanded_and_recovery() {
    for mode in 0..=3 {
        let f = Fixture::new(9);
        let s = if mode >= 2 {
            exhausted(&f)
        } else {
            f.source("")
        };
        {
            let mut n = f.net.lock().unwrap();
            n.changes = 5;
            n.pages = true;
            if mode == 1 {
                n.exhausted = true;
                n.status.insert("app0".into(), 403);
            }
            if mode == 3 {
                n.broken = Some("app3".into());
            }
        }
        let rows = f.desktop.check_with(None, false, &s).await.unwrap().items;
        assert_eq!(
            rows.iter()
                .filter(|r| r.report.status == Status::UpdateAvailable)
                .count(),
            5
        );
        assert_eq!(
            rows.iter().filter(|r| r.reviewed_digest.is_some()).count(),
            if mode == 3 { 4 } else { 5 }
        );
        f.counts(&format!("five updates mode {mode}"), 9, [5, 1, 0, 0][mode]);
        f.files(if mode == 0 { 0 } else { 5 }, 0);
        if mode == 3 {
            assert!(rows[3].report.error.is_some());
            f.advance(600);
            f.desktop.check_with(None, false, &s).await.unwrap();
            f.counts("REST restored", 9, 5);
            f.files(0, 0);
        } else {
            f.desktop.check_with(None, false, &s).await.unwrap();
            f.counts("within TTL", 0, 0);
            f.files(0, 0);
        }
    }
}
#[tokio::test]
async fn web_hold_and_private_scope_do_not_fallback() {
    let f = Fixture::new(9);
    let s = exhausted(&f);
    {
        let mut n = f.net.lock().unwrap();
        n.changes = 5;
        n.page_throttle = true;
    }
    assert!(
        s.install_release("org/app0", true, "v2.0.0", Some("x"))
            .await
            .is_err()
    );
    f.desktop.check_with(None, false, &s).await.unwrap();
    assert_eq!(s.quota().web_retry_at, Some(100080));
    f.desktop.check_with(None, true, &s).await.unwrap();
    f.counts("expanded throttled", 1, 0);
    f.files(1, 0);
}
#[tokio::test]
async fn primary_only_single_and_batch_pin_files_before_fake_launch() {
    use crate::{
        desktop::Target,
        updater::{Engine, InstallerLauncher, InstallerPlan, UpdateProgressEvent},
    };
    struct Fake(Mutex<usize>);
    impl InstallerLauncher for Fake {
        fn launch(&self, p: &InstallerPlan) -> anyhow::Result<u32> {
            assert_eq!(std::fs::read(&p.path)?, b"test");
            *self.0.lock().unwrap() += 1;
            Ok(1) // stop at the execution boundary, without running any file
        }
    }
    for (count, tamper, changed) in [
        (1, false, false),
        (2, false, false),
        (1, true, false),
        (1, false, true),
    ] {
        let f = Fixture::new(count);
        let s = exhausted(&f);
        {
            let mut n = f.net.lock().unwrap();
            n.changes = count;
            n.pages = true;
        }
        let rows = f.desktop.check_with(None, false, &s).await.unwrap().items;
        let targets = rows
            .into_iter()
            .map(|r| Target {
                id: r.binding.id,
                repository: r.binding.repository,
                tag: r.report.latest.unwrap(),
                asset: r.report.matched_asset.unwrap(),
                reviewed_digest: r.reviewed_digest,
                reviewed_manifest: r.reviewed_manifest,
            })
            .collect();
        f.counts("check before install", count, 0);
        f.files(count, 0);
        {
            let mut n = f.net.lock().unwrap();
            n.corrupt = tamper;
            n.changed_digest = changed;
        }
        let fake = Fake(Mutex::new(0));
        let engine = Engine::new(&f.desktop.paths, &f.desktop.store, &fake)
            .unwrap()
            .loopback(f.url.trim_start_matches("http://").parse().unwrap())
            .unwrap();
        let events = f
            .desktop
            .update_targets(targets, Ok((s, engine)), |_| {})
            .await
            .unwrap();
        for e in events {
            let UpdateProgressEvent::Failed { reason } = e.event else {
                panic!("unexpected event")
            };
            println!("fake boundary {reason}");
            if changed {
                assert!(reason.contains("摘要发生变化"));
            }
            if tamper {
                assert!(reason.contains("ChecksumMismatch"));
            }
        }
        assert_eq!(
            *fake.0.lock().unwrap(),
            if tamper || changed { 0 } else { count }
        );
        f.counts("install preflight", count, 0);
        f.files(count, if changed { 0 } else { count });
    }
}
#[tokio::test]
async fn no_anonymous_asset_probe_for_unknown_opted_out_private_or_failed_verification() {
    let f = Fixture::new(1);
    let s = exhausted(&f);
    f.desktop
        .store
        .allow_public_web(&[s.key("org/app0", false)], false)
        .unwrap();
    let private = f.source("test-scope");
    let mut h = header::HeaderMap::new();
    h.insert("x-ratelimit-remaining", "0".parse().unwrap());
    private.observe(StatusCode::OK, &h, &[]).unwrap();
    for (client, repo) in [
        (&s, "org/app0"),
        (&s, "org/unknown"),
        (&private, "org/app0"),
    ] {
        assert!(
            client
                .install_release(repo, false, "v1.0.0", Some("test"))
                .await
                .is_err()
        );
    }
    f.counts("ineligible", 0, 0);
    f.files(0, 0);
    f.advance(601);
    f.desktop
        .store
        .allow_public_web(&[s.key("org/app0", false)], true)
        .unwrap();
    f.net.lock().unwrap().pages = true;
    assert!(
        s.confirm_candidate("org/app0", "v2.0.0", true)
            .await
            .unwrap_err()
            .contains("不一致")
    );
    f.counts("REST tag conflict", 0, 1);
    f.files(0, 0);
}

#[tokio::test]
async fn smart_cache_bypass_on_settings_web_toggle_and_failure() {
    let f = Fixture::new(1);
    let s = f.source("fixture-token");
    // Initial check populates cache.
    f.desktop.check_with(None, false, &s).await.unwrap();
    f.counts("initial", 0, 1);
    // Repeat inside 5-minute TTL reuses cache.
    f.advance(60);
    f.desktop.check_with(None, false, &s).await.unwrap();
    f.counts("ttl hit", 0, 0);
    // Changing proxy marks cached checks stale and bypasses TTL without force=true.
    let mut settings = f.desktop.store.settings().unwrap();
    settings.proxy = ProxyMode::Direct;
    f.desktop.store.set_settings(&settings).unwrap();
    f.desktop.check_with(None, false, &s).await.unwrap();
    f.counts("proxy changed bypass", 0, 1);
    // Succeeding clears stale flag, so next repeat inside TTL reuses cache again.
    f.advance(30);
    f.desktop.check_with(None, false, &s).await.unwrap();
    f.counts("ttl hit after recovery", 0, 0);
    // Toggling public web mode marks that repo stale and bypasses TTL.
    let anon = f.source("");
    f.desktop.check_with(None, false, &anon).await.unwrap();
    f.counts("anon initial", 1, 0);
    f.desktop
        .store
        .allow_public_web(&[anon.key("org/app0", false)], false)
        .unwrap();
    f.desktop.check_with(None, false, &anon).await.unwrap();
    f.counts("web toggle bypass", 0, 1);
    // Recording a problem bypasses TTL even inside the 5-minute window.
    f.desktop
        .store
        .record_check(
            &s.key("org/app0", false),
            f.clock.load(std::sync::atomic::Ordering::SeqCst),
            None,
            Some("boom"),
        )
        .unwrap();
    f.desktop.check_with(None, false, &s).await.unwrap();
    f.counts("problem bypass", 0, 1);
}

#[tokio::test]
async fn self_update_falls_back_to_public_web_when_rest_quota_exhausted() {
    let f = Fixture::new(0);
    let s = exhausted(&f);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    let setup = "OneUp_9.9.9_x64-setup.exe";
    let digest = format!("sha256:{}", "a".repeat(64));
    let sums_digest = format!("sha256:{}", "b".repeat(64));
    let html = format!(
        r#"<div class="Box"><ul>
<li class="Box-row"><a href="/york1228/OneUp/releases/download/v9.9.9/{setup}">{setup}</a><clipboard-copy id="clipboard-button-{digest}" aria-label="Copy to clipboard digest for {setup}" value="{digest}"></clipboard-copy><span class="Truncate-text">{digest}</span></li>
<li class="Box-row"><a href="/york1228/OneUp/releases/download/v9.9.9/SHA256SUMS.txt">SHA256SUMS.txt</a><clipboard-copy id="clipboard-button-{sums_digest}" aria-label="Copy to clipboard digest for SHA256SUMS.txt" value="{sums_digest}"></clipboard-copy><span class="Truncate-text">{sums_digest}</span></li>
</ul></div>"#
    );
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        for step in 0..2 {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            if step == 0 {
                assert!(req.starts_with("HEAD /york1228/OneUp/releases/latest "));
                write!(
                    sock,
                    "HTTP/1.1 302 Found\r\nLocation: https://github.com/york1228/OneUp/releases/tag/v9.9.9\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            } else {
                assert!(req.starts_with("GET /york1228/OneUp/releases/expanded_assets/v9.9.9 "));
                write!(
                    sock,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                    html.len()
                )
                .unwrap();
            }
        }
    });
    let mut client = s;
    client.mock = Some((base, f.clock.clone()));
    let info = f.desktop.check_self_update_with(&client).await.unwrap();
    server.join().unwrap();
    assert_eq!(info.latest_version, "9.9.9");
    assert!(info.update_available);
    assert_eq!(info.asset_name.as_deref(), Some(setup));
    assert!(
        info.checksum_url
            .as_deref()
            .is_some_and(|u| u.ends_with("SHA256SUMS.txt"))
    );
}

#[tokio::test]
async fn watch_source_only_check_cache_read_and_convert() {
    let f = Fixture::new(0);
    let d = &f.desktop;
    f.net.lock().unwrap().source_only = true;
    let p = d.inspect_with("Org/app0", &f.source("")).await.unwrap();
    assert!(p.candidates.is_empty());
    let id = d.subscribe(&p.release_url, p.release_notes).unwrap();
    assert!(d.subscribe(&p.release_url, String::new()).is_err());
    let app = d.get(&id).unwrap();
    assert!(app.executable.as_os_str().is_empty());
    assert_eq!(app.watch.as_ref().unwrap().seen_version, "v1.0.0");
    assert!(
        crate::updater::plan(
            &app,
            &Release {
                tag_name: "v2".into(),
                assets: vec![]
            }
        )
        .is_err()
    );
    f.counts("inspect", 0, 1);
    f.net.lock().unwrap().changes = 1;
    let result = d.check_with(None, false, &f.source("")).await.unwrap();
    let r = &result.items[0];
    assert_eq!(r.report.status, Status::UpdateAvailable);
    assert_eq!(r.notes.as_deref(), Some("notes"));
    assert!(r.report.matched_asset.is_none());
    f.counts("check", 0, 1);
    f.advance(TTL - 1);
    let result = d
        .check_with(Some(id.clone()), false, &f.source(""))
        .await
        .unwrap();
    assert!(matches!(result.items[0].check_state, CheckState::Cached));
    f.counts("cached", 0, 0);
    d.store.mark_watch_seen(&id).unwrap();
    let row = d.detail(&id).await.unwrap().row;
    assert_eq!(row.report.status, Status::Current);
    assert_eq!(row.binding.watch.unwrap().seen_version, "v2.0.0");
    f.files(0, 0);
    let mut local = ManagedApp::new(
        "app0".into(),
        f._dir.path().join("app0.exe"),
        InstallMode::Portable,
        "org/App0".into(),
    )
    .unwrap();
    d.store.register_install(&mut local).unwrap();
    assert_eq!(local.id, id);
    assert_eq!(d.store.apps().unwrap().len(), 1);
    assert!(d.get(&id).unwrap().watch.is_none());
    assert!(d.store.mark_watch_seen(&id).is_err());
}
#[tokio::test]
async fn watch_public_fallback_needs_no_windows_assets() {
    let f = Fixture::new(0);
    let d = &f.desktop;
    d.inspect_with("Org/app0", &f.source("")).await.unwrap();
    f.counts("public inspection", 0, 1);
    d.subscribe("https://github.com/Org/app0/releases/tag/v0", "".into())
        .unwrap();
    let r = d.check_with(None, false, &exhausted(&f)).await.unwrap();
    assert_eq!(r.items[0].report.latest.as_deref(), Some("v1.0.0"));
    assert_eq!(r.items[0].report.status, Status::UpdateAvailable);
    f.counts("web", 1, 0);
    f.files(0, 0);
}

#[tokio::test]
async fn watch_before_first_release() {
    let f = Fixture::new(0);
    let d = &f.desktop;
    f.net.lock().unwrap().status.insert("app0".into(), 404);
    let mut settings = d.store.settings().unwrap();
    let base = f._dir.path().join("New Apps");
    settings.default_install_dir = Some(base.clone());
    d.store.set_settings(&settings).unwrap();
    let p = d.inspect_with("Org/app0", &f.source("")).await.unwrap();
    assert!(p.tag_name.is_empty() && p.candidates.is_empty());
    assert_eq!(p.suggested_dir, Some(base.join("app0")));
    assert_eq!(p.default_install_dir, base.join("app0"));
    d.subscribe(&p.release_url, p.release_notes).unwrap();
    let check = d.check_with(None, false, &f.source("")).await.unwrap();
    assert_eq!(check.items[0].report.status, Status::Scanned);
    f.counts("verify repository and check", 0, 3);
    f.net.lock().unwrap().status.clear();
    d.check_with(None, false, &f.source("")).await.unwrap();
    f.counts("no release cached", 0, 0);
    f.advance(TTL + 1);
    let check = d.check_with(None, false, &f.source("")).await.unwrap();
    assert_eq!(check.items[0].report.status, Status::UpdateAvailable);
    f.counts("first release", 0, 1);
}
#[tokio::test]
async fn watch_preview_when_expanded_assets_are_unavailable() {
    let f = Fixture::new(0);
    let preview = f
        .desktop
        .inspect_with("Org/app0", &exhausted(&f))
        .await
        .unwrap();
    assert!(preview.used_web_fallback && preview.candidates.is_empty());
    assert_eq!(preview.tag_name, "v1.0.0");
    f.files(1, 0);
}
