//! Every command works end to end and reads as a table or facts block, not a JSON dump.
mod support;
use std::{fs, process::Command};

struct Project {
    dir: tempfile::TempDir,
}
impl Project {
    fn new() -> Self {
        let dir = support::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::create_dir_all(dir.path().join("docs")).unwrap();
        fs::write(
            dir.path().join("src/app.py"),
            "from fastapi import FastAPI\nfrom auth import require_auth, hash_password\n\napp = FastAPI()\n\n@app.get(\"/users\")\ndef list_users():\n    return load_users()\n\n@app.post(\"/login\")\ndef login(name, password):\n    require_auth(name)\n    return hash_password(password)\n\ndef load_users():\n    return []\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("src/auth.py"),
            "import hashlib\n\ndef require_auth(name):\n    \"\"\"Reject requests without a valid login session.\"\"\"\n    return name == \"admin\"\n\ndef hash_password(p):\n    return hashlib.sha256(p.encode()).hexdigest()\n",
        )
        .unwrap();
        fs::write(
            dir.path().join("docs/README.md"),
            "# Demo\n\nThe `require_auth` function guards every route. See [missing](../src/missing.py).\n\n## Requirements\n\n- The system MUST hash passwords using `hash_password`.\n",
        )
        .unwrap();
        fs::write(dir.path().join("rules.json"), r#"{"rules":[{"id":"app-not-auth","kind":"forbid_dependency","from":{"path":"src/app.py"},"to":{"path":"src/auth.py"},"edge_kinds":["CALLS"]}]}"#).unwrap();
        assert!(
            Command::new("git")
                .arg("init")
                .arg("-q")
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success()
        );
        let project = Self { dir };
        let out = project.run(&["index", ".", "--no-meaning"]);
        assert!(out.0, "index failed: {}", out.2);
        project
    }
    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_kortex"))
            .current_dir(self.dir.path())
            .env("KORTEX_REGISTRY", self.dir.path().join("registry.db"))
            .env("COLUMNS", "120")
            .env("NO_COLOR", "1")
            .args(args)
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

#[test]
fn every_command_succeeds_and_prints_a_readable_table() {
    let p = Project::new();
    // (arguments, text the human output must contain)
    let cases: &[(&[&str], &[&str])] = &[
        (&["version"], &["Version", "Index format"]),
        (
            &["status"],
            &["Files", "Symbols", "Relationships", "Integrity"],
        ),
        (
            &["repos", "list"],
            &["Registered projects", "PROJECT", "GENERATION"],
        ),
        (
            &["query", "auth", "--no-meaning"],
            &[
                "Matches by name and path",
                "KIND",
                "SYMBOL",
                "LOCATION",
                "require_auth",
            ],
        ),
        (
            &["context", "require_auth"],
            &["CALLERS", "Callers", "login", "src/app.py"],
        ),
        (
            &["impact", "require_auth"],
            &[
                "Files that depend on it",
                "Affected symbols",
                "login",
                "Risk",
            ],
        ),
        (
            &["trace", "--from", "login", "--to", "hash_password"],
            &["Path found", "STEP", "CALLS", "hash_password"],
        ),
        (
            &["graph", "login"],
            &["Relationships by kind", "KIND", "COUNT", "Symbols"],
        ),
        (
            &["routes"],
            &["METHOD", "PATH", "/login", "/users", "fastapi"],
        ),
        (
            &["flows"],
            &[
                "Execution flows",
                "POST /login",
                "STEPS",
                "require_auth",
                "exact",
            ],
        ),
        (
            &["flows", "--entry", "list_users"],
            &["Execution flows", "list_users", "load_users"],
        ),
        (
            &["communities", "--min-size", "1"],
            &["Communities", "SYMBOLS", "COHESION", "TOP SYMBOLS"],
        ),
        (&["docs"], &["DOCUMENT", "docs/README.md", "SECTIONS"]),
        (&["docs", "require_auth"], &["RELATIONSHIP", "DOCUMENTS"]),
        (&["drift"], &["SEVERITY", "broken_link", "LOCATION"]),
        (&["changes"], &["Changed files", "Compared"]),
        (
            &["check", "--rules-file", "rules.json"],
            &["Violations", "RULE", "app-not-auth"],
        ),
        (
            &["config", "show"],
            &["SECTION", "SETTING", "VALUE", "query_timeout_ms"],
        ),
        (&["config", "path"], &["SCOPE", "PATH", "EXISTS"]),
        (&["config", "validate"], &["valid"]),
        (
            &["doctor"],
            &[
                "CHECK",
                "Index integrity",
                "Search by meaning",
                "Free space inside",
            ],
        ),
        (&["dashboard", "--check"], &["Files", "Symbols"]),
        (
            &["setup", "--dry-run", "--harness", "codex"],
            &["CLIENT", "RESULT", "CONFIGURATION FILE", "codex"],
        ),
    ];
    for (args, expected) in cases {
        let (ok, out, err) = p.run(args);
        // `check` deliberately exits 10 when it proves a violation.
        let allowed = ok || (args[0] == "check" && out.contains("violations found"));
        assert!(allowed, "{args:?} failed: {err}\n{out}");
        assert!(
            !out.trim_start().starts_with('{'),
            "{args:?} printed JSON instead of a readable view:\n{out}"
        );
        for text in *expected {
            assert!(out.contains(text), "{args:?} output lacks {text:?}:\n{out}");
        }
        for line in out.lines() {
            assert!(
                line.chars().count() <= 120,
                "{args:?} line wider than the terminal ({}): {line}",
                line.chars().count()
            );
        }
    }
}

#[test]
fn json_mode_stays_machine_readable_for_every_command() {
    let p = Project::new();
    for args in [
        &["status"][..],
        &["query", "auth", "--no-meaning"],
        &["context", "require_auth"],
        &["impact", "require_auth"],
        &["routes"],
        &["flows"],
        &["communities", "--min-size", "1"],
        &["docs"],
        &["drift"],
        &["graph", "login"],
        &["repos", "list"],
        &["config", "show"],
        &["version"],
    ] {
        let mut with_json: Vec<&str> = args.to_vec();
        with_json.push("--json");
        let (ok, out, err) = p.run(&with_json);
        assert!(ok, "{args:?}: {err}");
        serde_json::from_str::<serde_json::Value>(&out)
            .unwrap_or_else(|e| panic!("{args:?} is not JSON ({e}): {out}"));
    }
}

#[test]
fn failures_explain_what_to_do_next() {
    let p = Project::new();
    let (ok, _, err) = p.run(&["context", "no_such_symbol_anywhere"]);
    assert!(!ok);
    assert!(
        err.contains("error:") && err.contains("hint:") && err.contains("kortex query"),
        "{err}"
    );
    let (ok, _, err) = p.run(&["repos", "remove", "not-a-repo"]);
    assert!(!ok && err.contains("kortex repos list"), "{err}");
    let (ok, _, err) = p.run(&["check"]);
    assert!(
        !ok && err.contains("--rules-file") && err.contains("--rules-json"),
        "{err}"
    );
}

#[test]
fn a_python_script_importing_its_neighbour_resolves_the_call() {
    // `from auth import require_auth` inside src/ is a sibling import, not a repository-root one.
    let p = Project::new();
    let (ok, out, err) = p.run(&["context", "require_auth", "--json"]);
    assert!(ok, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let callers = v["data"]["callers"].as_array().unwrap();
    assert!(
        callers.iter().any(|e| e["resolution"] == "exact"),
        "no exact caller: {callers:?}"
    );
}
