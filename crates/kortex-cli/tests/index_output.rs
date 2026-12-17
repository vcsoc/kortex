mod support;
use std::{fs, process::Command};
#[test]
fn human_reports_and_machine_contract() {
    let d = support::tempdir().unwrap();
    fs::write(d.path().join("demo.py"), "def demo(): pass\n").unwrap();
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_kortex"))
            .current_dir(d.path())
            .env("KORTEX_REGISTRY", d.path().join("registry.db"))
            .args(["index", "."])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out);
        String::from_utf8(out.stdout).unwrap()
    };
    let first = run(&[]);
    assert!(first.contains("1 parsed") && first.contains("python") && !first.contains("Verified"));
    let next = run(&["--verify"]);
    assert!(next.contains("Verified") && next.contains("1 reused"));
    assert!(run(&["--dry-run"]).contains("not saved"));
    // The summary ends like a finished job: success line, totals and what changed since last time.
    assert!(
        next.contains("Repository indexed successfully") && next.contains("1 files |"),
        "{next}"
    );
    assert!(next.contains("none; all 1 files reused"), "{next}");
    assert!(first.contains("Repository indexed successfully"), "{first}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&run(&["--json"])).unwrap()["files"],
        1
    );
}
