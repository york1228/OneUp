pub mod ai;
pub mod desktop;
pub mod github_install;
pub mod icons;
pub mod npm;
pub mod oauth;
pub mod resolver;
pub mod rules;
pub mod scanner;
pub mod skills;
pub mod source;
pub mod storage;
pub mod updater;
pub mod version;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    #[default]
    Github,
    Npm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallMode {
    UserInstaller,
    SystemInstaller,
    Portable,
    SingleBinaryCli,
}

pub(crate) fn key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(crate) fn read_small(path: &std::path::Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    let f = std::fs::File::open(path).ok()?;
    f.take(1024 * 1024).read_to_string(&mut text).ok()?;
    Some(text.trim_start_matches('\u{feff}').to_owned())
}
