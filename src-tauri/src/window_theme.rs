use tauri::{Theme, WebviewWindow};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};

// Read the existing WebView preference while the window is still hidden. This
// also works on the first launch after upgrading from a localStorage-only build.
pub fn show_on_startup(window: WebviewWindow) {
    if window.is_visible().unwrap_or(false) {
        return;
    }
    let ready = window.clone();
    let result = window.eval_with_callback("localStorage.getItem('theme')", move |value| {
        let preference = match value.as_str() {
            r#""dark""# => Some(Theme::Dark),
            r#""light""# => Some(Theme::Light),
            _ => None,
        };
        apply(&ready, preference, Theme::Light);
        let _ = ready.show();
    });
    if result.is_err() {
        let _ = window.show();
    }
}

// CSS #RRGGBB -> Win32 COLORREF (0x00BBGGRR).
const fn colorref(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}

fn caption_colors(theme: Theme) -> (u32, u32) {
    // Keep in sync with --bg and --ink in style.css.
    if theme == Theme::Dark {
        (colorref(0x15181e), colorref(0xeef2fa))
    } else {
        (colorref(0xf8f9fc), colorref(0x192338))
    }
}

pub fn apply(window: &WebviewWindow, preference: Option<Theme>, fallback: Theme) -> Theme {
    // A forced theme also pins WebView2's prefers-color-scheme. Release that
    // override in system mode so Tao keeps forwarding Windows theme changes.
    let _ = window.set_theme(preference);
    let theme = preference
        .or_else(|| window.theme().ok())
        .unwrap_or(fallback);
    let Ok(hwnd) = window.hwnd() else {
        return theme;
    };
    let set = |attribute: i32, value: u32| {
        // All three attributes take a four-byte BOOL or COLORREF, copied by DWM.
        unsafe {
            DwmSetWindowAttribute(
                hwnd.0,
                attribute as u32,
                (&value as *const u32).cast(),
                size_of::<u32>() as u32,
            )
        }
    };
    let dark = u32::from(theme == Theme::Dark);
    if set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark) < 0 {
        set(19, dark); // Older Windows 10 builds.
    }
    // Windows 10 ignores these Windows 11 color attributes.
    let (caption, text) = caption_colors(theme);
    set(DWMWA_CAPTION_COLOR, caption);
    set(DWMWA_TEXT_COLOR, text);
    theme
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_matches_app_background_and_text_in_bgr_order() {
        assert_eq!(colorref(0x123456), 0x00563412);
        assert_eq!(caption_colors(Theme::Dark), (0x001e1815, 0x00faf2ee));
        assert_eq!(caption_colors(Theme::Light), (0x00fcf9f8, 0x00382319));
    }
}
