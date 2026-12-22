use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub blocked_owners: Vec<String>,
    pub exclude: Vec<String>,
    pub config_dirs: BTreeMap<String, String>,
}
impl Default for Rules {
    fn default() -> Self {
        Self::from_json(include_str!("rules.json")).expect("invalid built-in rules")
    }
}
impl Rules {
    /// Replace the embedded rule set with a complete user-supplied document.
    pub fn from_json(json: &str) -> serde_json::Result<Self> {
        serde_json::from_str(json)
    }
    pub fn blocked(&self, owner: &str) -> bool {
        self.blocked_owners
            .iter()
            .any(|n| owner.eq_ignore_ascii_case(n))
    }
    pub fn excluded(&self, name: &str) -> bool {
        self.exclude.iter().any(|n| name.eq_ignore_ascii_case(n))
    }
}
#[test]
fn embedded_and_custom_rules() {
    let mut r = Rules::default();
    for owner in [
        "Rust-Lang",
        "microsoft",
        "serde-rs",
        "tauri-apps",
        "electron",
        "zed-industries",
        "tokio-rs",
        "chromium",
    ] {
        assert!(r.blocked(owner));
    }
    assert!(!r.blocked("rust-lang-tools"));
    r.blocked_owners.push("local".into());
    assert!(
        Rules::from_json(&serde_json::to_string(&r).unwrap())
            .unwrap()
            .blocked("LOCAL")
    );
}
