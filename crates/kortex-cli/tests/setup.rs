#![cfg(unix)]
mod support;
use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn setup_preserves_existing_settings_and_refuses_conflicts() {
    let home = support::tempdir().unwrap();
    let path = home.path();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_kortex"))
            .env("HOME", path)
            .args(["setup", "--json"])
            .args(args)
            .output()
            .unwrap()
    };
    let dry = run(&["--all", "--dry-run"]);
    assert!(dry.status.success());
    assert!(!path.join(".codex").exists());
    fs::create_dir(path.join(".codex")).unwrap();
    let toml = path.join(".codex/config.toml");
    fs::write(&toml, "# keep comment\nmodel = 'test'\n").unwrap();
    let settings = path.join(".claude.json");
    let initial = r#"{"other":3,"mcpServers":{"existing":{"command":"keep"}}}"#;
    fs::write(&settings, initial).unwrap();
    let first = run(&["--all"]);
    assert!(first.status.success(), "{first:?}");
    assert!(
        fs::read_to_string(toml)
            .unwrap()
            .starts_with("# keep comment")
    );
    assert_eq!(
        fs::read_to_string(settings.with_added_extension("kortex-backup")).unwrap(),
        initial
    );
    let json: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert_eq!(json["mcpServers"]["existing"]["command"], "keep");
    assert_eq!(json["mcpServers"]["kortex"]["args"][0], "mcp");
    let again = run(&["--all"]);
    assert!(again.status.success(), "{again:?}");
    let report: Value = serde_json::from_slice(&again.stdout).unwrap();
    let clients = report["clients"].as_array().unwrap();
    assert_eq!(clients.len(), 11);
    assert!(clients.iter().all(|r| r["status"] == "unchanged"));
    for bad in [
        "{broken",
        r#"{"mcpServers":{"kortex":{"command":"custom"}}}"#,
    ] {
        fs::write(&settings, bad).unwrap();
        assert_eq!(run(&["--harness", "claude"]).status.code(), Some(7));
        assert_eq!(fs::read_to_string(&settings).unwrap(), bad);
    }
    let cursor = path.join(".cursor/mcp.json");
    fs::remove_file(&cursor).unwrap();
    std::os::unix::fs::symlink(&settings, &cursor).unwrap();
    assert_eq!(run(&["--harness", "cursor"]).status.code(), Some(7));
}
