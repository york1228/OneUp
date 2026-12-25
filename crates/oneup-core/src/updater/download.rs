use super::*;
use sha2::{Digest, Sha256};
use std::io::Write;

const SIDE_EXTS: &[&str] = &[
    ".exe",
    ".msi",
    ".zip",
    ".gz",
    ".xz",
    ".bz2",
    ".tar",
    ".dmg",
    ".deb",
    ".rpm",
    ".appimage",
    ".pkg",
    ".7z",
    ".zst",
    ".whl",
    ".nupkg",
    ".vsix",
];

fn parse_digest(raw: &str, message: &str) -> Result<String> {
    raw.strip_prefix("sha256:")
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
        .with_context(|| message.to_owned())
}

fn is_sidecar_for_other_asset(r: &Release, candidate_lower: &str, asset_lower: &str) -> bool {
    let Some(base) = candidate_lower
        .strip_suffix(".sha256.txt")
        .or_else(|| candidate_lower.strip_suffix(".sha256"))
    else {
        return false;
    };
    if base == asset_lower {
        return false;
    }
    r.assets.iter().any(|a| a.name.eq_ignore_ascii_case(base))
        || SIDE_EXTS.iter().any(|ext| base.ends_with(ext))
}

pub(crate) fn candidates(r: &Release, name: &str) -> Result<Vec<(String, Option<String>)>> {
    let asset_lower = name.to_lowercase();
    let prefix = format!("{asset_lower}.sha256");
    let mut found: Vec<_> = r
        .assets
        .iter()
        .filter_map(|a| {
            let s = a.name.to_lowercase();
            let rank = if s == prefix || s == format!("{prefix}.txt") {
                0
            } else if matches!(
                s.as_str(),
                "sha256sums.txt" | "checksums.txt" | "sha256sums" | "checksums"
            ) {
                1
            } else if s.contains("sha256")
                && ![
                    ".sig",
                    ".asc",
                    ".exe",
                    ".msi",
                    ".zip",
                    ".tar.gz",
                    ".dmg",
                    ".deb",
                    ".rpm",
                    ".appimage",
                ]
                .iter()
                .any(|e| s.ends_with(e))
                && !is_sidecar_for_other_asset(r, &s, &asset_lower)
            {
                2
            } else {
                return None;
            };
            Some((rank, a))
        })
        .collect();
    if found.iter().any(|(rank, _)| *rank < 2) {
        found.retain(|(rank, _)| *rank < 2);
        ensure!(
            found.len() <= 1,
            "存在多份可能适用的校验文件，请手动核对发布页"
        );
    }
    found.sort_by(|a, b| {
        (a.0, a.1.name.to_lowercase(), &a.1.name).cmp(&(b.0, b.1.name.to_lowercase(), &b.1.name))
    });
    found
        .into_iter()
        .map(|(_, asset)| {
            let digest = asset
                .digest
                .as_deref()
                .map(|raw| parse_digest(raw, "校验文件摘要格式异常，请手动核对发布页"))
                .transpose()?;
            Ok((asset.name.clone(), digest))
        })
        .collect()
}

pub(crate) fn digest(release: &Release, name: &str) -> Result<Option<String>> {
    let mut assets = release
        .assets
        .iter()
        .filter(|a| a.name.eq_ignore_ascii_case(name));
    let asset = assets.next().context("未找到安装包，请手动核对发布页")?;
    ensure!(assets.next().is_none(), "安装包不唯一，请手动核对发布页");
    asset
        .digest
        .as_deref()
        .map(|raw| parse_digest(raw, "安装包摘要格式异常，请手动核对发布页"))
        .transpose()
}

fn lookup(text: &str, name: &str, per_file: bool) -> Result<Option<String>> {
    let mut found = None;
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        let (hex, file) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let file = file
            .trim_start()
            .trim_start_matches('*')
            .trim_start_matches("./");
        if !(file == name || per_file && file.is_empty()) {
            continue;
        }
        ensure!(
            hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid SHA-256 for {name}"
        );
        ensure!(found.is_none(), "Duplicate checksum for {name}");
        found = Some(hex.to_ascii_lowercase());
    }
    Ok(found)
}
impl Engine<'_> {
    async fn get(&self, a: &ManagedApp, p: &UpdatePlan, name: &str) -> Result<reqwest::Response> {
        let mut url = self.base.clone();
        let (owner, repo) = a.repository.split_once('/').unwrap();
        ensure!(
            !name.contains(['/', '\\']) && !matches!(name, "" | "." | ".."),
            "Unsafe asset name"
        );
        url.path_segments_mut().unwrap().extend([
            owner,
            repo,
            "releases",
            "download",
            &p.to_version,
            name,
        ]);
        let _guard = self.store.1.gate.lock().await;
        let mut limit = self.store.github_limit("shared")?;
        ensure!(
            limit.retry_at.is_none_or(|until| until <= now()),
            "GitHub 暂停了下载，请稍后重试"
        );
        let response = self
            .client
            .get(url)
            .send()
            .await
            .map_err(reqwest::Error::without_url)?;
        if matches!(
            response.status(),
            reqwest::StatusCode::TOO_MANY_REQUESTS | reqwest::StatusCode::FORBIDDEN
        ) || response
            .headers()
            .contains_key(reqwest::header::RETRY_AFTER)
        {
            limit.update(now(), response.status(), response.headers(), true);
            self.store.save_github_limit("shared", limit)?;
            bail!("GitHub 暂停了下载，请稍后重试");
        }
        ensure!(
            response.status() == reqwest::StatusCode::OK,
            "HTTP status {}",
            response.status()
        );
        Ok(response)
    }
    pub(crate) async fn download(
        &self,
        a: &ManagedApp,
        p: &UpdatePlan,
        root: &Path,
        emit: &Progress<'_>,
    ) -> Result<(PathBuf, ChecksumStatus)> {
        let fallback: Vec<(String, Option<String>)>;
        let candidates = if !p.checksum_candidates.is_empty() {
            &p.checksum_candidates
        } else if let Some(sibling) = &p.checksum_asset {
            fallback = vec![(sibling.clone(), p.checksum_digest.clone())];
            &fallback
        } else {
            fallback = Vec::new();
            &fallback
        };
        ensure!(
            p.digest.is_some() || !candidates.is_empty(),
            "缺少 SHA-256 校验信息，已停止安装，请手动核对发布页"
        );
        let path = root.join(if p.asset.to_lowercase().ends_with(".exe") {
            "package.exe"
        } else if p.asset.to_lowercase().ends_with(".msi") {
            "package.msi"
        } else {
            "package.archive"
        });
        let mut file = File::create_new(&path)?;
        let mut response = self.get(a, p, &p.asset).await?;
        let total_bytes = response.content_length();
        let mut downloaded_bytes = 0;
        // Start each rate sample before the first chunk, even without Content-Length.
        emit(Event::Downloading {
            downloaded_bytes,
            total_bytes,
        });

        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)?
        {
            downloaded_bytes += chunk.len() as u64;
            ensure!(
                downloaded_bytes <= 2 * 1024 * 1024 * 1024,
                "Package exceeds 2 GiB"
            );
            file.write_all(&chunk)?;

            emit(Event::Downloading {
                downloaded_bytes,
                total_bytes,
            });
        }
        ensure!(downloaded_bytes > 0, "Empty download");
        file.sync_all()?;
        drop(file);
        emit(Event::VerifyingChecksum);
        let mut hash = Sha256::new();
        let mut saved = std::fs::File::open(&path)?;
        ensure!(
            std::io::copy(&mut saved, &mut hash)? == downloaded_bytes,
            "下载的安装包大小发生变化"
        );
        let actual = format!("{:x}", hash.finalize());
        if let Some(expected) = &p.digest
            && expected != &actual
        {
            return Err(UpdateError::ChecksumMismatch {
                expected: expected.clone(),
                actual,
            }
            .into());
        }
        if candidates.is_empty() {
            return Ok((path, ChecksumStatus::Verified(actual)));
        }
        let asset_lower = p.asset.to_lowercase();
        let exact_prefix = format!("{asset_lower}.sha256");
        let mut matched_expected: Option<String> = None;
        for (sibling, sibling_digest) in candidates {
            let mut manifest = self.get(a, p, sibling).await?;
            let mut data = Vec::new();
            while let Some(chunk) = manifest
                .chunk()
                .await
                .map_err(reqwest::Error::without_url)?
            {
                ensure!(
                    data.len() + chunk.len() <= 4 * 1024 * 1024,
                    "Checksum file too large"
                );
                data.extend_from_slice(&chunk);
            }
            if let Some(h) = sibling_digest {
                ensure!(
                    *h == format!("{:x}", Sha256::digest(&data)),
                    "作者校验文件的 SHA-256 不一致，请手动核对发布页"
                );
            }
            let lower = sibling.to_lowercase();
            let per_file = lower == exact_prefix || lower == format!("{exact_prefix}.txt");
            let Some(expected) = lookup(std::str::from_utf8(&data)?, &p.asset, per_file)
                .context("校验文件缺少唯一有效的安装包摘要，请手动核对发布页")?
            else {
                continue;
            };
            if let Some(gh_digest) = &p.digest
                && gh_digest != &expected
            {
                return Err(UpdateError::ChecksumMismatch {
                    expected,
                    actual: gh_digest.clone(),
                }
                .into());
            }
            if let Some(previous) = &matched_expected
                && previous != &expected
            {
                return Err(UpdateError::ChecksumMismatch {
                    expected,
                    actual: previous.clone(),
                }
                .into());
            }
            if expected != actual {
                return Err(UpdateError::ChecksumMismatch { expected, actual }.into());
            }
            matched_expected = Some(expected);
        }
        if matched_expected.is_some() || p.digest.is_some() {
            return Ok((path, ChecksumStatus::Verified(actual)));
        }
        bail!("校验文件缺少唯一有效的安装包摘要，请手动核对发布页")
    }
}
