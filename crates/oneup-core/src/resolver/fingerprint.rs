use crate::{rules::Rules, source::valid_repo};
use regex::bytes::Regex;
use std::{
    collections::BTreeSet,
    io::{self, Read},
    sync::LazyLock,
};

#[derive(Default, Debug)]
pub(super) struct Links {
    pub repos: BTreeSet<String>,
    pub sponsors: BTreeSet<String>,
}

static PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i-u)github\.com[/:]|g\x00i\x00t\x00h\x00u\x00b\x00\.\x00c\x00o\x00m\x00[/:]\x00")
        .unwrap()
});

impl Links {
    pub fn add(&mut self, repo: &str, rules: &Rules) {
        let repo = repo.trim_end_matches('.').trim_end_matches(".git");
        if !valid_repo(repo) {
            return;
        }
        let (owner, project) = repo.split_once('/').unwrap();
        if rules.blocked(owner) {
            return;
        }
        if owner.eq_ignore_ascii_case("sponsors") {
            if !rules.blocked(project) {
                self.sponsors.insert(project.into());
            }
        } else {
            self.repos.insert(repo.into());
        }
    }
    fn chunk(&mut self, data: &[u8], limit: usize, rules: &Rules) {
        for hit in PREFIX.find_iter(data) {
            let start = hit.start();
            if start >= limit {
                break;
            }
            let stride = if hit.len() > 12 { 2 } else { 1 };
            if start >= stride {
                let prev = data[start - stride];
                if prev == b'.' || prev == b'-' || prev.is_ascii_alphanumeric() {
                    continue;
                }
            }
            let mut path = String::new();
            let mut slash = false;
            for pair in data[hit.end()..].chunks_exact(stride).take(202) {
                if stride == 2 && pair[1] != 0 {
                    break;
                }
                let c = pair[0];
                if c == b'/' && !slash {
                    slash = true;
                } else if !(c.is_ascii_alphanumeric() || b"._-".contains(&c)) {
                    break;
                }
                path.push(char::from(c));
            }
            self.add(&path, rules);
        }
    }
    pub fn scan(&mut self, mut source: impl Read, rules: &Rules) -> io::Result<()> {
        // Keep whole possible URLs at boundaries, including odd-aligned UTF-16LE.
        const OVERLAP: usize = 512;
        let mut buf = vec![0; 256 * 1024 + OVERLAP];
        let mut used = 0;
        loop {
            let n = source.read(&mut buf[used..])?;
            if n == 0 {
                self.chunk(&buf[..used], used, rules);
                break;
            }
            used += n;
            if used > OVERLAP {
                self.chunk(&buf[..used], used - OVERLAP, rules);
                buf.copy_within(used - OVERLAP..used, 0);
                used = OVERLAP;
            }
        }
        Ok(())
    }
}
#[test]
fn both_encodings_boundaries_and_noise() {
    let mut data = vec![0xff; 256 * 1024 + 499];
    data.extend(
        "https://github.com/sponsors/krisgfx9\0https://github.com/Acme/Test.git/issues"
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );
    data.extend(b"\0https://github.com/A/B/releases github.com/tauri-apps/test https://fakegithub.com/C/D https://api.github.com/repos/abc/project");
    let mut links = Links::default();
    links.scan(&data[..], &Rules::default()).unwrap();
    assert_eq!(
        links.repos,
        BTreeSet::from(["A/B".to_owned(), "Acme/Test".to_owned()])
    );
    assert_eq!(links.sponsors, BTreeSet::from(["krisgfx9".to_owned()]));
}
