use std::{fs, process::Command};

fn init(root: &std::path::Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kortex"))
        .args(["init", "--json"])
        .env("KORTEX_REGISTRY", root.join("registry/registry.db"))
        .arg(root)
        .output()
        .unwrap()
}

#[test]
fn creates_and_reuses_config_and_instructions() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("example.py"),
        "def init_example():\n    return 42\n",
    )
    .unwrap();
    let first = init(dir.path());
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(result["config_status"], "created");
    assert_eq!(result["agents_status"], "created");
    assert_eq!(result["index"]["status"], "created");
    let generation = result["index"]["generation_id"].clone();
    assert!(dir.path().join(".kortex/index.db").is_file());
    assert!(result["index"]["symbols"].as_u64().unwrap() > 0);
    let agents = fs::read_to_string(dir.path().join("AGENTS.md")).unwrap();
    assert!(agents.contains("index freshness"));
    assert!(agents.contains("fall back to ordinary search"));
    let config = fs::read(dir.path().join(".kortex.toml")).unwrap();
    let second = init(dir.path());
    assert!(second.status.success());
    let result: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    assert_eq!(result["config_status"], "existing");
    assert_eq!(result["agents_status"], "current");
    assert_eq!(result["index"]["status"], "existing");
    assert_eq!(result["index"]["generation_id"], generation);
    assert_eq!(fs::read(dir.path().join(".kortex.toml")).unwrap(), config);
    assert_eq!(
        fs::read_to_string(dir.path().join("AGENTS.md")).unwrap(),
        agents
    );
}

#[test]
fn appends_preserves_and_does_not_update_noninteractively() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("AGENTS.md");
    fs::write(&path, "# Existing\nkeep this").unwrap();
    assert!(init(dir.path()).status.success());
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .starts_with("# Existing\nkeep this\n\n")
    );
    let old = "before\n<!-- kortex:instructions:start version=0 -->\nold\n<!-- kortex:instructions:end -->\nafter\n";
    fs::write(&path, old).unwrap();
    let output = init(dir.path());
    assert!(output.status.success());
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["agents_status"], "update_declined");
    assert_eq!(fs::read_to_string(&path).unwrap(), old);
    fs::write(&path, "<!-- kortex:instructions:start broken -->").unwrap();
    assert!(!init(dir.path()).status.success());
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "<!-- kortex:instructions:start broken -->"
    );
}

#[test]
fn corrupt_existing_index_is_not_replaced() {
    let dir = tempfile::tempdir().unwrap();
    assert!(init(dir.path()).status.success());
    let db = dir.path().join(".kortex/index.db");
    fs::write(&db, b"corrupt index evidence").unwrap();
    let result = init(dir.path());
    assert!(!result.status.success());
    assert_eq!(fs::read(db).unwrap(), b"corrupt index evidence");
}

#[cfg(unix)]
#[test]
fn refuses_symlink_without_touching_target() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::NamedTempFile::new().unwrap();
    fs::write(outside.path(), "outside").unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("AGENTS.md")).unwrap();
    assert!(!init(dir.path()).status.success());
    assert_eq!(fs::read_to_string(outside.path()).unwrap(), "outside");
}

#[test]
fn init_succeeds_on_repository_exceeding_resource_limits_with_partial_fresh_index() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join("a_small.py"), "def small():\n    return 1\n").unwrap();
    let big: String = (0..300)
        .map(|i| format!("def f{i}():\n    return small()\n"))
        .collect();
    fs::write(root.join("b_big.py"), big).unwrap();
    // A deliberately small (downward-only) budget stands in for a very large repository.
    fs::write(
        root.join(".kortex.toml"),
        "schema_version = 1\n[index.resources]\nmax_parsed_bytes = 20000\n",
    )
    .unwrap();
    let output = init(&root);
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["config_status"], "existing");
    assert_eq!(result["index"]["status"], "created");
    assert_eq!(result["index"]["partial"], true);
    assert_eq!(result["index"]["skipped_files"], 1);
    let query = Command::new(env!("CARGO_BIN_EXE_kortex"))
        .args(["--repo"])
        .arg(&root)
        .args(["query", "small", "--json"])
        .env("KORTEX_REGISTRY", root.join("registry/registry.db"))
        .output()
        .unwrap();
    assert!(query.status.success());
    let query: serde_json::Value = serde_json::from_slice(&query.stdout).unwrap();
    // The excluded file keeps its hash, so the index is fresh, but results are partial.
    assert_eq!(query["index_status"], "fresh");
    assert_eq!(query["partial"], true);
    assert!(
        query["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["symbol"]["file_path"] == "a_small.py")
    );
    let run = |command: &str| -> serde_json::Value {
        let output = Command::new(env!("CARGO_BIN_EXE_kortex"))
            .args(["--repo"])
            .arg(&root)
            .args([command, "--json"])
            .env("KORTEX_REGISTRY", root.join("registry/registry.db"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{command}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let status = run("status");
    assert_eq!(status["index_status"], "fresh");
    assert_eq!(status["data"]["skipped_files"], 1);
    assert_eq!(status["data"]["integrity_check"], "quick");
    assert!(
        status["data"]["diagnostics"][0]
            .as_str()
            .unwrap()
            .contains("1 of 3 files were excluded")
    );
    assert!(
        status["data"]["parser_diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d.as_str().unwrap().starts_with("b_big.py: resource budget"))
    );
    let doctor = run("doctor");
    assert_eq!(doctor["data"]["integrity"], "ok");
    assert_eq!(doctor["data"]["integrity_check"], "full");
}
