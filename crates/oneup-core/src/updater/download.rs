use super::*;
use sha2::{Digest, Sha256};
use std::io::Write;

pub(super) fn discover(r: &Release, name: &str) -> Option<String> {
    let prefix = format!("{}.sha256", name.to_lowercase());
    r.assets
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
                    ".zip",
                    ".tar.gz",
                    ".exe.sha256",
                    ".msi.sha256",
                    ".zip.sha256",
                    ".gz.sha256",
                ]
                .iter()
                .any(|e| s.ends_with(e))
            {
                2
            } else {
                return None;
            };
            Some((rank, &a.name))
        })
        .min()
        .map(|(_, n)| n.clone())
}
fn expected(text: &str, name: &str, per_file: bool) -> Result<String> {
    let mut found = None;
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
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
    found.context("Checksum file has no entry for selected asset")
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
        Ok(self.client.get(url).send().await?.error_for_status()?)
    }
    pub(super) async fn download(
        &self,
        a: &ManagedApp,
        p: &UpdatePlan,
        root: &Path,
        emit: &Progress<'_>,
    ) -> Result<(PathBuf, ChecksumStatus)> {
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
        let mut hash = Sha256::new();
        while let Some(chunk) = response.chunk().await? {
            downloaded_bytes += chunk.len() as u64;
            ensure!(
                downloaded_bytes <= 2 * 1024 * 1024 * 1024,
                "Package exceeds 2 GiB"
            );
            file.write_all(&chunk)?;
            hash.update(&chunk);
            emit(Event::Downloading {
                downloaded_bytes,
                total_bytes,
            });
        }
        ensure!(downloaded_bytes > 0, "Empty download");
        file.sync_all()?;
        drop(file);
        emit(Event::VerifyingChecksum);
        let Some(sibling) = &p.checksum_asset else {
            return Ok((path, ChecksumStatus::NotProvided));
        };
        let mut manifest = self.get(a, p, sibling).await?;
        let mut data = Vec::new();
        while let Some(chunk) = manifest.chunk().await? {
            ensure!(
                data.len() + chunk.len() <= 4 * 1024 * 1024,
                "Checksum file too large"
            );
            data.extend_from_slice(&chunk);
        }
        let expected = expected(
            std::str::from_utf8(&data)?,
            &p.asset,
            sibling
                .to_lowercase()
                .starts_with(&format!("{}.sha256", p.asset.to_lowercase())),
        )?;
        let actual = format!("{:x}", hash.finalize());
        if expected != actual {
            return Err(UpdateError::ChecksumMismatch { expected, actual }.into());
        }
        Ok((path, ChecksumStatus::Verified(actual)))
    }
}
