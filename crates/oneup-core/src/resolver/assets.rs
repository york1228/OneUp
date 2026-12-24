use crate::{InstallMode, key, source::Release};

fn tail<'a>(name: &str, file: &'a str) -> Option<&'a str> {
    let expected = key(name);
    if expected.is_empty() {
        return None;
    }
    let mut actual = String::new();
    for (i, c) in file.char_indices() {
        if !c.is_alphanumeric() {
            continue;
        }
        actual.extend(c.to_lowercase());
        if !expected.starts_with(&actual) {
            return None;
        }
        if actual == expected {
            let suffix = &file[i + c.len_utf8()..];
            return suffix.starts_with(['-', '_', '.', ' ']).then_some(suffix);
        }
    }
    None
}

fn score(name: &str, mode: InstallMode, file: &str) -> Option<u8> {
    let lower = file.to_ascii_lowercase();
    let suffix = tail(name, &lower)?;
    let tokens: Vec<_> = suffix
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    let has = |options: &[&str]| tokens.iter().any(|s| options.contains(s));
    if has(&[
        "darwin", "macos", "mac", "osx", "linux", "android", "arm", "arm64", "aarch64", "i386",
        "i686", "win32", "x32", "debug", "symbols", "source", "sources", "pdb", "oss", "proxy",
    ]) || (has(&["x86"]) && !lower.contains("x86_64"))
    {
        return None;
    }
    let zip = lower.ends_with(".zip");
    let exe = lower.ends_with(".exe");
    let msi = lower.ends_with(".msi");
    let setup = has(&["setup", "installer", "install", "nsis"]) || msi;
    let portable = has(&["portable"]);
    let win = has(&["windows", "win", "win64", "msvc"]);
    let mut points = if win { 2 } else { 0 };
    if has(&["x64", "amd64"]) || lower.contains("x86_64") {
        points += 2;
    }
    if suffix.contains(|c: char| c.is_ascii_digit()) {
        points += 1;
    }
    match mode {
        InstallMode::SystemInstaller | InstallMode::UserInstaller
            if (exe || msi) && setup && !portable =>
        {
            points += 4
        }
        InstallMode::Portable if !setup && (zip || exe) => {
            if portable {
                points += 8;
            }
            if zip {
                points += 4;
            }
        }
        InstallMode::SingleBinaryCli if !setup && (zip || exe || lower.ends_with(".tar.gz")) => {
            if !exe && !win {
                return None;
            }
            if tokens.iter().any(|t| {
                ![
                    "win", "win64", "windows", "pc", "msvc", "x86", "x64", "amd64", "gnu", "zip",
                    "exe", "tar", "gz",
                ]
                .contains(t)
                    && !t
                        .trim_start_matches('v')
                        .chars()
                        .all(|c| c.is_ascii_digit())
            }) {
                return None;
            }
        }
        _ => return None,
    }
    Some(points)
}
pub fn select_asset(name: &str, mode: InstallMode, release: &Release) -> Option<String> {
    let mut ranked: Vec<_> = release
        .assets
        .iter()
        .filter_map(|a| Some((score(name, mode, &a.name)?, &a.name)))
        .collect();
    ranked.sort_unstable_by(|a, b| b.cmp(a));
    let best = ranked.first()?;
    if ranked.get(1).is_some_and(|other| other.0 == best.0) {
        return None;
    }
    Some(best.1.clone())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::Asset;
    fn release(names: &[&str]) -> Release {
        Release {
            tag_name: "v1.0.0".into(),
            assets: names
                .iter()
                .map(|n| Asset {
                    digest: None,
                    name: n.to_string(),
                })
                .collect(),
        }
    }
    #[test]
    fn variant_architecture_and_format() {
        let r = release(&[
            "rtk-oss-x86_64-pc-windows-msvc.zip",
            "rtk-proxy-x86_64-pc-windows-msvc.zip",
            "rtk-aarch64-pc-windows-msvc.zip",
            "rtk-x86_64-pc-windows-msvc.zip",
        ]);
        assert_eq!(
            select_asset("rtk", InstallMode::SingleBinaryCli, &r).unwrap(),
            "rtk-x86_64-pc-windows-msvc.zip"
        );
        let r = release(&[
            "CC-Switch-Windows.msi",
            "CC-Switch-arm64-Portable.zip",
            "CC-Switch-Windows-Portable.zip",
            "CC-Switch-macOS.zip",
        ]);
        assert_eq!(
            select_asset("CC Switch", InstallMode::Portable, &r).unwrap(),
            "CC-Switch-Windows-Portable.zip"
        );
        assert_eq!(
            select_asset("CC Switch", InstallMode::SystemInstaller, &r).unwrap(),
            "CC-Switch-Windows.msi"
        );
    }
    #[test]
    fn tied_unknown_or_partial_names_are_unsafe() {
        for names in [
            &["rtk-oss-win.zip", "rtk-proxy-win.zip"],
            &["rtk-win.zip", "rtk-windows.zip"],
            &["rtkfoo.exe", "rtkbeta.exe"],
        ] {
            assert!(select_asset("rtk", InstallMode::SingleBinaryCli, &release(names)).is_none());
        }
    }
}
