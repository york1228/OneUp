use crate::{desktop::Desktop, source::with_proxy, storage::ManagedApp};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageFormat, ImageReader};
use reqwest::{Client, Url};
use sha2::{Digest, Sha256};
use std::{fs, io::Cursor, path::Path, time::Duration};

#[cfg(windows)]
fn extract(path: &Path) -> Option<DynamicImage> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};
    use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // Ask Windows for the closest high-DPI frame and render to a top-down BGRA DIB.
    unsafe {
        let mut icon = null_mut();
        if PrivateExtractIconsW(path.as_ptr(), 0, 128, 128, &mut icon, null_mut(), 1, 0) != 1
            || icon.is_null()
        {
            return None;
        }
        let dc = CreateCompatibleDC(null_mut());
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 128,
                biHeight: -128,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        let mut result = None;
        if !dc.is_null() && !bitmap.is_null() && !bits.is_null() {
            bits.cast::<u8>().write_bytes(0, 128 * 128 * 4);
            let old = SelectObject(dc, bitmap);
            if !old.is_null() && DrawIconEx(dc, 0, 0, icon, 128, 128, 0, null_mut(), DI_NORMAL) != 0
            {
                GdiFlush();
                let mut pixels =
                    std::slice::from_raw_parts(bits.cast::<u8>(), 128 * 128 * 4).to_vec();
                for p in pixels.as_chunks_mut::<4>().0 {
                    p.swap(0, 2);
                    let alpha = p[3] as u32;
                    if let Some(alpha) = std::num::NonZeroU32::new(alpha) {
                        for channel in &mut p[..3] {
                            *channel = (*channel as u32 * 255 / alpha).min(255) as u8;
                        }
                    }
                }
                if pixels.as_chunks::<4>().0.iter().any(|p| p[3] > 0) {
                    result =
                        image::RgbaImage::from_raw(128, 128, pixels).map(DynamicImage::ImageRgba8);
                }
            }
            SelectObject(dc, old);
        }
        DeleteObject(bitmap);
        DeleteDC(dc);
        DestroyIcon(icon);
        result
    }
}
#[cfg(not(windows))]
fn extract(_: &Path) -> Option<DynamicImage> {
    None
}

fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}
fn local(app: &ManagedApp) -> Option<DynamicImage> {
    extract(&app.executable).or_else(|| {
        fs::read_dir(&app.install_path)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ico")))
            .take(4)
            .find_map(|p| {
                if p.metadata().ok()?.len() > 2_000_000 {
                    return None;
                }
                decode(&fs::read(p).ok()?)
            })
    })
}
async fn fetch(client: &Client, url: Url) -> Option<Vec<u8>> {
    let mut res = client.get(url).send().await.ok()?;
    if !res.status().is_success() {
        return None;
    }
    let mut data = vec![];
    while let Some(chunk) = res.chunk().await.ok()? {
        if data.len() + chunk.len() > 2_000_000 {
            return None;
        }
        data.extend_from_slice(&chunk);
    }
    Some(data)
}
async fn homepage(client: &Client, url: Url) -> Option<DynamicImage> {
    let mut links = vec![];
    if let Some(html) = fetch(client, url.clone()).await {
        let link = regex::Regex::new(r"(?i)<link\s[^>]*>").ok()?;
        let href = regex::Regex::new(r#"(?i)\bhref\s*=\s*["']([^"']+)"#).ok()?;
        for tag in link.find_iter(&String::from_utf8_lossy(&html)) {
            if tag.as_str().to_lowercase().contains("icon")
                && let Some(m) = href.captures(tag.as_str())
                && let Ok(icon) = url.join(&m[1])
                && icon.origin() == url.origin()
            {
                links.push(icon);
                if links.len() == 3 {
                    break;
                }
            }
        }
    }
    links.push(url.join("/favicon.ico").ok()?);
    for icon in links {
        if let Some(bytes) = fetch(client, icon).await
            && let Some(img) = decode(&bytes)
        {
            return Some(img);
        }
    }
    None
}

async fn remote(d: &Desktop, app: &ManagedApp) -> Option<DynamicImage> {
    let repo = &app.repository;
    let owner = repo.split_once('/')?.0;
    // Only the GitHub API client has credentials. Keep icon redirects on the original HTTPS origin.
    let proxy = d.store.settings().ok()?.proxy;
    let client = with_proxy(Client::builder(), &proxy)
        .ok()?
        .https_only(true)
        .user_agent("OneUp")
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 3
                && attempt
                    .previous()
                    .first()
                    .is_some_and(|first| first.origin() == attempt.url().origin())
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .ok()?;
    let site = async {
        let meta: serde_json::Value =
            d.github().ok()?.get(format!("repos/{repo}")).await.ok()??;
        let url = Url::parse(meta["homepage"].as_str()?).ok()?;
        let host = url.domain()?;
        if url.scheme() != "https"
            || url.port().is_some()
            || !host.contains('.')
            || host.ends_with(".local")
            || host.ends_with(".localhost")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        homepage(&client, url).await
    };
    if let Ok(Some(icon)) = tokio::time::timeout(Duration::from_secs(4), site).await {
        return Some(icon);
    }
    let avatar = Url::parse(&format!(
        "https://avatars.githubusercontent.com/{owner}?size=128"
    ))
    .ok()?;
    decode(&fetch(&client, avatar).await?)
}

pub async fn get(d: &Desktop, app: &ManagedApp) -> Option<String> {
    let root = d.paths.database.parent()?.parent()?.join("icons");
    let key = Sha256::digest(format!("{}|{}", app.executable.display(), app.repository));
    let path = root.join(format!("{key:x}.png"));
    let data = if let Ok(bytes) = fs::read(&path)
        && bytes.len() < 200_000
        && decode(&bytes).is_some()
    {
        bytes
    } else {
        let img = match local(app) {
            Some(i) => i,
            None => remote(d, app).await?,
        };
        let mut out = Cursor::new(Vec::new());
        img.thumbnail(128, 128)
            .write_to(&mut out, ImageFormat::Png)
            .ok()?;
        let bytes = out.into_inner();
        if fs::create_dir_all(root).is_ok() {
            let _ = fs::write(path, &bytes);
        }
        bytes
    };
    Some(format!("data:image/png;base64,{}", STANDARD.encode(data)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        InstallMode,
        storage::{AppPaths, MemorySecrets},
    };
    #[tokio::test]
    async fn isolated_icon_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let d = Desktop::new(
            AppPaths::new(tmp.path()),
            std::sync::Arc::new(MemorySecrets::default()),
        )
        .unwrap();
        let ico = tmp.path().join("test.ico");
        fs::write(&ico, include_bytes!("../../../src-tauri/icons/icon.ico")).unwrap();
        #[cfg(windows)]
        assert!(extract(&ico).is_some());
        let app = ManagedApp::new(
            "Test".into(),
            tmp.path().join("test.exe"),
            InstallMode::Portable,
            "test/demo".into(),
        )
        .unwrap();
        let first = get(&d, &app).await.unwrap();
        assert!(first.starts_with("data:image/png;base64,iVBOR"));
        fs::remove_file(ico).unwrap();
        assert_eq!(get(&d, &app).await.unwrap(), first);
    }
}
