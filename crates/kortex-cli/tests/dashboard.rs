mod support;

use serde_json::Value;
use std::{fs, process::Command};

#[test]
fn dashboard_preflight_selects_only_registered_graph_and_never_starts_service() {
    let dir = support::tempdir().unwrap();
    let project = dir.path().join("project");
    let other = dir.path().join("other");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&other).unwrap();
    fs::write(project.join("example.py"), "def sample():\n    pass\n").unwrap();
    let registry = dir.path().join("registry.db");
    let run = |cwd: &std::path::Path, args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_kortex"))
            .current_dir(cwd)
            .env("KORTEX_REGISTRY", &registry)
            .args(args)
            .output()
            .unwrap()
    };
    let indexed = run(&project, &["index", ".", "--json"]);
    assert!(
        indexed.status.success(),
        "{}",
        String::from_utf8_lossy(&indexed.stdout)
    );
    let indexed: Value = serde_json::from_slice(&indexed.stdout).unwrap();
    let checked = run(&project, &["dashboard", "--check", "--json"]);
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stdout)
    );
    let checked: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(checked["repo_id"], indexed["repo_id"]);
    assert_eq!(checked["generation_id"], indexed["generation_id"]);
    let unavailable = run(&project, &["dashboard", "--json"]);
    assert!(!unavailable.status.success());
    let unavailable: Value = serde_json::from_slice(&unavailable.stdout).unwrap();
    assert_eq!(unavailable["error"]["code"], "DASHBOARD_UNAVAILABLE");
    let missing = run(&other, &["dashboard", "--check", "--json"]);
    assert!(!missing.status.success());
    let missing: Value = serde_json::from_slice(&missing.stdout).unwrap();
    assert_eq!(missing["error"]["code"], "REPO_NOT_FOUND");
    assert!(!other.join(".kortex").exists());
}
