use crate::{desktop::Desktop, storage::ManagedApp};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageFormat, ImageReader};

use sha2::{Digest, Sha256};
use std::{fs, io::Cursor, path::Path};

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
fn fit(img: DynamicImage) -> DynamicImage {
    if img.width().max(img.height()) > 192 {
        img.resize(192, 192, image::imageops::FilterType::Lanczos3)
    } else {
        img
    }
}

pub async fn get(d: &Desktop, app: &ManagedApp) -> Option<String> {
    let root = d.paths.database.parent()?.parent()?.join("icons");
    // v1 thumbnails could be upscaled from 16px. Leave old cache files untouched.
    let key = Sha256::digest(format!(
        "v2|{}|{}",
        app.executable.display(),
        app.repository
    ));
    let path = root.join(format!("{key:x}.png"));
    let data = if let Ok(bytes) = fs::read(&path)
        && bytes.len() < 200_000
        && decode(&bytes).is_some()
    {
        bytes
    } else {
        // Missing icons use the initials in the UI. Rendering a list must not
        // send the user's repository list to GitHub or third-party homepages.
        let img = local(app)?;
        let mut out = Cursor::new(Vec::new());
        fit(img).write_to(&mut out, ImageFormat::Png).ok()?;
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
    #[test]
    fn never_enlarge_small_sources() {
        for size in [16, 32, 128, 192, 512] {
            assert_eq!(
                fit(DynamicImage::new_rgba8(size, size)).width(),
                size.min(192)
            );
        }
    }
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
        let legacy = Sha256::digest(format!("{}|{}", app.executable.display(), app.repository));
        let root = tmp.path().join("icons");
        fs::create_dir_all(&root).unwrap();
        DynamicImage::new_rgba8(128, 128)
            .save(root.join(format!("{legacy:x}.png")))
            .unwrap();
        let first = get(&d, &app).await.unwrap();
        assert_eq!(fs::read_dir(root).unwrap().count(), 2);
        assert!(first.starts_with("data:image/png;base64,iVBOR"));
        fs::remove_file(ico).unwrap();
        assert_eq!(get(&d, &app).await.unwrap(), first);
    }
}
