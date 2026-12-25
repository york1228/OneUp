//! Accept only GitHub's expanded asset list, never the release body.
//! Each link must round-trip to the exact path used by Engine::get.
use super::*;
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};

const INVALID: &str = "发布页的文件链接或 SHA-256 无法核实，请手动查看发布页";
fn attr(e: &BytesStart<'_>, key: &str) -> Option<String> {
    let mut value = None;
    for a in e.html_attributes() {
        let a = a.ok()?;
        if a.key.as_ref() == key {
            if value.is_some() {
                return None;
            }
            value = Some(a.value.into_owned());
        }
    }
    value
}
#[derive(Default)]
struct FileRow {
    href: Option<String>,
    label: Option<String>,
    digest: Option<String>,
    displayed: Option<String>,
    name: Option<String>,
}
impl FileRow {
    fn finish(self, repo: &str, tag: &str, assets: &mut Vec<Asset>) -> Option<()> {
        let path = self.href?.strip_prefix('/')?.to_owned();
        let (project, suffix) = path
            .split_once("/releases/download/")
            .or_else(|| path.split_once("/archive/refs/tags/"))?;
        if !project.eq_ignore_ascii_case(repo) {
            return None;
        }
        if path.contains("/archive/refs/tags/") && !path.contains("/releases/download/") {
            return (self.digest.is_none()
                && (suffix == format!("{tag}.zip") || suffix == format!("{tag}.tar.gz")))
            .then_some(());
        }
        let (version, name) = suffix.split_once('/')?;
        let digest = self.digest?;
        let hash = digest.strip_prefix("sha256:")?;
        if version != tag
            || !valid_part(name)
            || self.name?.as_str() != name
            || self.label? != format!("Copy to clipboard digest for {name}")
            || self.displayed? != digest
            || hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || assets.iter().any(|a| a.name.eq_ignore_ascii_case(name))
        {
            return None;
        }
        assets.push(Asset {
            name: name.into(),
            digest: Some(digest),
        });
        Some(())
    }
}
pub(super) fn parse(html: &str, repo: &str, tag: &str) -> Option<Release> {
    if !valid_repo(repo) || !valid_part(tag) {
        return None;
    }
    let mut reader = Reader::from_str(html);
    let mut stack = Vec::<String>::new();
    let mut row = None::<FileRow>;
    let mut assets = vec![];
    let mut root = false;
    let mut list = false;
    let mut digest_depth = None;
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) => {
                let node = e.name().as_ref().to_owned();
                match (stack.len(), node.as_str()) {
                    (0, "div")
                        if !root && attr(&e, "class")?.split_whitespace().any(|s| s == "Box") =>
                    {
                        root = true
                    }
                    (1, "ul") if !list => list = true,
                    (2, "li")
                        if attr(&e, "class")?
                            .split_whitespace()
                            .any(|s| s == "Box-row") =>
                    {
                        row = Some(FileRow::default())
                    }
                    (0..=2, _) => return None,
                    (_, "a") => {
                        let file = row.as_mut()?;
                        if file.href.is_some() {
                            return None;
                        }
                        file.href = Some(attr(&e, "href")?);
                    }
                    (_, "clipboard-copy") => {
                        let file = row.as_mut()?;
                        if file.digest.is_some() {
                            return None;
                        }
                        let digest = attr(&e, "value")?;
                        if attr(&e, "id")? != format!("clipboard-button-{digest}") {
                            return None;
                        }
                        file.label = Some(attr(&e, "aria-label")?);
                        file.digest = Some(digest);
                    }
                    (_, "span") if attr(&e, "class").is_some_and(|s| s == "Truncate-text") => {
                        if digest_depth.is_some() {
                            return None;
                        }
                        digest_depth = Some(stack.len() + 1);
                    }
                    (_, "div" | "span" | "svg" | "path" | "relative-time") if stack.len() < 32 => {}
                    _ => return None,
                }
                stack.push(node);
            }
            Event::Text(t) => {
                let raw = t.as_ref().trim();
                if raw.is_empty() {
                    continue;
                }
                let file = row.as_mut()?;
                if digest_depth == Some(stack.len()) {
                    if file.displayed.replace(raw.into()).is_some() {
                        return None;
                    }
                } else if stack.iter().any(|s| s == "a") {
                    file.name.get_or_insert_with(String::new).push_str(raw);
                } else if raw.contains("sha256:") {
                    return None;
                }
            }
            Event::End(_) => {
                if digest_depth == Some(stack.len()) {
                    digest_depth = None;
                }
                if stack.pop()? == "li" {
                    row.take()?.finish(repo, tag, &mut assets)?;
                }
            }
            Event::Eof => break,
            _ => return None,
        }
    }
    (stack.is_empty() && !assets.is_empty()).then(|| Release {
        tag_name: tag.into(),
        assets,
    })
}
impl GitHubReleaseSource {
    pub(crate) fn primary_only(&self) -> bool {
        self.read_limit().is_ok_and(|q| {
            q.retry_at.is_some() && q.remaining == Some(0) && q.web_retry_at.is_none()
        })
    }

    fn allowed(&self, repo: &str, tag: &str) -> Result<bool, String> {
        Ok(valid_repo(repo)
            && valid_part(tag)
            && self.primary_only()
            && self.web_access(false, &self.cached(repo, false)?) == WebAccess::Public)
    }

    fn page_key(&self, repo: &str) -> String {
        format!("expanded:{}", self.key(repo, false))
    }

    pub(crate) fn cached_page(&self, repo: &str, tag: &str) -> Option<Release> {
        let cache = self
            .cache
            .as_ref()?
            .github_cache(&self.page_key(repo))
            .ok()?;
        if !recent(cache.checked_at, self.now(), TTL) {
            return None;
        }
        let release: Release = serde_json::from_slice(cache.bytes.as_deref()?).ok()?;
        (release.tag_name == tag).then_some(release)
    }

    async fn files(&self, repo: &str, tag: &str, force: bool) -> Result<Release, String> {
        let _guard = self.requests.gate.lock().await;
        if !self.allowed(repo, tag)? {
            return Err(DEFERRED.into());
        }
        if !force
            && let Some(cache) = self
                .cache
                .as_ref()
                .and_then(|db| db.github_cache(&self.page_key(repo)).ok())
            && recent(cache.checked_at, self.now(), TTL)
        {
            if cache.etag.as_deref() == Some(tag) && cache.bytes.as_deref() == Some(&[]) {
                return Err(INVALID.into());
            }
            if let Some(release) = self.cached_page(repo, tag) {
                return Ok(release);
            }
        }
        // An explicit refresh invalidates earlier evidence, including on failure.
        // A short negative entry also coalesces repeated automatic checks.
        if let Some(db) = &self.cache {
            db.record_check(&self.page_key(repo), self.now(), Some((tag, &[])), None)
                .map_err(|e| e.to_string())?;
        }
        let url = format!(
            "{}/{repo}/releases/expanded_assets/{tag}",
            self.origin(true)
        );
        let mut response = self
            .web
            .get(url)
            .send()
            .await
            .map_err(|_| "无法连接发布页，请重试")?;
        self.check_web_status(&response)?;
        if response.status() != StatusCode::OK
            || response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.split(';').next())
                != Some("text/html")
        {
            return Err("无法读取发布页的文件列表，请重试或手动查看".into());
        }
        let mut bytes = Vec::new();
        while let Some(part) = response
            .chunk()
            .await
            .map_err(|_| "读取文件列表超时，请重试")?
        {
            if bytes.len() + part.len() > 2 * 1024 * 1024 {
                return Err(INVALID.into());
            }
            bytes.extend_from_slice(&part);
        }
        let release =
            parse(std::str::from_utf8(&bytes).map_err(|_| INVALID)?, repo, tag).ok_or(INVALID)?;
        if let Some(db) = &self.cache {
            let data = serde_json::to_vec(&release).map_err(|_| INVALID)?;
            db.record_check(&self.page_key(repo), self.now(), Some(("", &data)), None)
                .map_err(|e| e.to_string())?;
        }
        Ok(release)
    }

    pub(super) async fn candidate_assets(
        &self,
        repo: &str,
        tag: &str,
        force: bool,
    ) -> Result<Release, String> {
        let result = if self.primary_only() {
            Err(DEFERRED.into())
        } else {
            self.read_verified(repo, false, !force, Some(tag)).await
        };
        match result {
            Ok(Some(value)) => serde_json::from_value(value).map_err(|_| "发布信息不完整".into()),
            Ok(None) => Err("未找到对应的正式发布版，请手动核对发布页".into()),
            Err(e) if matches!(e.as_str(), DEFERRED | PAUSED) && self.allowed(repo, tag)? => {
                let cached = self.cached(repo, false)?;
                if cached.web_tag.as_deref() != Some(tag) {
                    return Err(INVALID.into());
                }
                if !recent(cached.checked_at, self.now(), TTL)
                    && self.probe(repo).await?.as_deref() != Some(tag)
                {
                    return Err("正式版已变化，请重新检查更新".into());
                }
                self.files(repo, tag, force).await
            }
            Err(e) => Err(e),
        }
    }

    pub(crate) async fn release_by_tag(
        &self,
        repo: &str,
        tag: Option<&str>,
    ) -> Result<Option<(Release, Option<String>, Option<String>, bool)>, String> {
        if !valid_repo(repo) {
            return Err("仓库地址无效".into());
        }
        if let Some(t) = tag
            && !valid_part(t)
        {
            return Err("发布标签无效".into());
        }
        let path = match tag {
            Some(t) => format!("repos/{}/releases/tags/{t}", repo.to_ascii_lowercase()),
            None => release_path(repo, false),
        };
        let rest_result = if self.primary_only() {
            Err(DEFERRED.into())
        } else {
            self.fetch(&path, None).await
        };
        match rest_result {
            Ok(Some((_, Some(bytes)))) => {
                let raw: Value =
                    serde_json::from_slice(&bytes).map_err(|_| "无法读取发布信息".to_owned())?;
                if raw["draft"] == true {
                    return Ok(None);
                }
                let notes = raw["body"].as_str().map(str::to_owned);
                let published_at = raw["published_at"].as_str().map(str::to_owned);
                let release: Release =
                    serde_json::from_value(raw).map_err(|_| "发布信息不完整".to_owned())?;
                if self.scope == "public"
                    && let Some(db) = &self.cache
                {
                    db.remember_public(&[self.key(repo, false)])
                        .map_err(|e| e.to_string())?;
                }
                Ok(Some((release, notes, published_at, false)))
            }
            Ok(None) => Ok(None),
            Ok(Some((_, None))) => Err("无法读取发布信息".into()),
            Err(e)
                if matches!(e.as_str(), DEFERRED | PAUSED)
                    && self.scope == "public"
                    && self.cached(repo, false)?.web_enabled != Some(false)
                    && self.read_limit()?.web_retry_at.is_none() =>
            {
                let resolved_tag = match tag {
                    Some(t) => t.to_owned(),
                    None => {
                        let Some(t) = self.probe(repo).await? else {
                            return Err(e);
                        };
                        t
                    }
                };
                // An unverified asset list can never authorize installation. A valid
                // latest redirect still suffices for a release subscription.
                let release = match self.fetch_expanded_public(repo, &resolved_tag).await {
                    Ok(r) => r,
                    Err(error)
                        if tag.is_none()
                            || (error == INVALID
                                && self.probe(repo).await?.as_deref() == Some(&resolved_tag)) =>
                    {
                        Release {
                            tag_name: resolved_tag,
                            assets: vec![],
                        }
                    }
                    Err(error) => return Err(error),
                };
                if self.scope == "public"
                    && let Some(db) = &self.cache
                {
                    db.remember_public(&[self.key(repo, false)])
                        .map_err(|e| e.to_string())?;
                }
                Ok(Some((release, None, None, true)))
            }
            Err(e) => Err(e),
        }
    }

    pub(crate) async fn latest_self_release(
        &self,
        repo: &str,
    ) -> Result<Option<(Release, String)>, String> {
        let result = if self.primary_only() {
            Err(DEFERRED.into())
        } else {
            self.read_release(repo, false, false).await
        };
        match result {
            Ok(Some(raw)) => {
                let notes = raw["body"].as_str().unwrap_or_default().to_owned();
                let release: Release =
                    serde_json::from_value(raw).map_err(|_| "发布信息不完整".to_owned())?;
                Ok(Some((release, notes)))
            }
            Ok(None) => Ok(None),
            Err(e)
                if matches!(e.as_str(), DEFERRED | PAUSED)
                    && self.read_limit()?.web_retry_at.is_none() =>
            {
                let Some(tag) = self.probe(repo).await? else {
                    return Err(e);
                };
                let release = self.fetch_expanded_public(repo, &tag).await?;
                Ok(Some((release, String::new())))
            }
            Err(e) => Err(e),
        }
    }

    async fn fetch_expanded_public(&self, repo: &str, tag: &str) -> Result<Release, String> {
        let _guard = self.requests.gate.lock().await;
        if self.read_limit()?.web_retry_at.is_some() {
            return Err(DEFERRED.into());
        }
        let url = format!(
            "{}/{repo}/releases/expanded_assets/{tag}",
            self.origin(true)
        );
        let mut response = self
            .web
            .get(url)
            .send()
            .await
            .map_err(|_| "无法连接发布页，请重试")?;
        self.check_web_status(&response)?;
        if response.status() != StatusCode::OK
            || response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|h| h.to_str().ok())
                .and_then(|s| s.split(';').next())
                != Some("text/html")
        {
            return Err("无法读取发布页的文件列表，请重试或手动查看".into());
        }
        let mut bytes = Vec::new();
        while let Some(part) = response
            .chunk()
            .await
            .map_err(|_| "读取文件列表超时，请重试")?
        {
            if bytes.len() + part.len() > 2 * 1024 * 1024 {
                return Err(INVALID.into());
            }
            bytes.extend_from_slice(&part);
        }
        parse(std::str::from_utf8(&bytes).map_err(|_| INVALID)?, repo, tag)
            .ok_or_else(|| INVALID.into())
    }

    pub(crate) async fn install_release(
        &self,
        repo: &str,
        pre: bool,
        tag: &str,
        pinned: Option<&str>,
    ) -> Result<Option<Release>, String> {
        let result = if self.primary_only() {
            Err(DEFERRED.into())
        } else {
            self.release(repo, pre).await
        };
        match result {
            Err(e)
                if !pre
                    && matches!(e.as_str(), DEFERRED | PAUSED)
                    && self.allowed(repo, tag)? =>
            {
                if pinned.is_none() {
                    return Err("缺少已核对的文件摘要，请重新检查更新".into());
                }
                if self.probe(repo).await?.as_deref() != Some(tag) {
                    return Err("无法确认最新正式版，请重新检查更新".into());
                }
                self.files(repo, tag, true).await.map(Some)
            }
            result => result,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn github_samples() {
        // Public fragments, with icons and layout styles omitted. For Arke
        // retain the versioned setup, its two sidecars and source archive rows.
        for (repo, tag, html, n) in [
            (
                "krezio/roomy",
                "v0.1.9",
                include_str!("fixtures/roomy.html"),
                2,
            ),
            (
                "Koimsurai/Arke",
                "v0.15.0",
                include_str!("fixtures/Arke.html"),
                3,
            ),
            (
                "york1228/OneUp",
                "v0.2.0",
                include_str!("fixtures/OneUp.html"),
                2,
            ),
        ] {
            let release = parse(html, repo, tag).unwrap_or_else(|| panic!("{repo}"));
            assert_eq!(release.assets.len(), n);
            for a in &release.assets {
                println!("{repo} {} {}", a.name, a.digest.as_deref().unwrap());
            }
        }
    }
    #[test]
    fn reject_mismatched_or_injected_assets() {
        let html = include_str!("fixtures/roomy.html");
        for damaged in [
            html.replacen("v0.1.9", "v0.2.0", 1),
            html.replacen("/krezio/roomy/", "//evil/", 1),
            html.replacen("Roomy-Setup.exe", "%2e%2e.exe", 1),
            html.replace("Roomy-Setup.exe", "Roomy-portable.exe"),
            html.replacen("sha256:", "sha256:a", 1),
            html.replace("Truncate-text", "other"),
            html.replace("for Roomy-Setup.exe", "for wrong.exe"),
            html.replacen("<li ", "<li><a href=\"/wrong\"></a></li><li ", 1),
            html.replace("clipboard-copy ", "fake-copy "),
            format!("<article>{html}</article>"),
            html.replacen("href=", "href=\"unsafe\" href=", 1),
        ] {
            assert!(parse(&damaged, "krezio/roomy", "v0.1.9").is_none());
        }
    }

    #[test]
    #[ignore = "manual check of a public expanded_assets response piped on stdin"]
    fn public_stdin() {
        use std::io::Read;
        let mut html = String::new();
        std::io::stdin()
            .take(2097152)
            .read_to_string(&mut html)
            .unwrap();
        let repo = std::env::var("ONEUP_SAMPLE_REPO").unwrap();
        let tag = std::env::var("ONEUP_SAMPLE_TAG").unwrap();
        let release = parse(&html, &repo, &tag).unwrap();
        let name = repo.split_once('/').unwrap().1;
        let chosen =
            crate::resolver::select_asset(name, crate::InstallMode::UserInstaller, &release);
        println!(
            "{} {} assets={} chosen={chosen:?}",
            repo,
            tag,
            release.assets.len()
        );
    }
}
