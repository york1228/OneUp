use std::{fs, process::Command};

#[test]
fn add_list_export_import_in_custom_home() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let run = |home: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_oneup"))
            .env("ONEUP_HOME", dir.path().join(home))
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    fs::create_dir(dir.path().join("app"))?;
    fs::write(dir.path().join("app/test.exe"), b"synthetic")?;
    run(
        "home",
        &[
            "add",
            "--repo",
            "test/project",
            "--path",
            "app",
            "--mode",
            "cli",
            "--asset-pattern",
            "test-x64.zip",
        ],
    );
    let before = run("home", &["list", "--json"]);
    let apps: serde_json::Value = serde_json::from_slice(&before)?;
    assert_eq!(apps[0]["mode"], "SingleBinaryCli");
    assert_eq!(apps[0]["asset_pattern"], "test-x64.zip");
    run("home", &["export", "--out", "export.json"]);
    run("other", &["import", "--in", "export.json"]);
    assert_eq!(run("other", &["list", "--json"]), before);
    assert!(dir.path().join("other/data/oneup.db").is_file());
    Ok(())
}
