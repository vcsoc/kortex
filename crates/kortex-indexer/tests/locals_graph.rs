//! Function-local bindings stay out of the graph but still drive resolution, and an incremental
//! index must give exactly the graph a full index gives.
use kortex_config::Config;
use kortex_indexer::{Options, index};
use std::fs;

const SOURCE: &str = "def helper():\n    return 1\n\n\ndef run(value):\n    result = helper()\n    other = result + value\n    return other\n\n\nCONSTANT = helper()\n";

fn names(snapshot: &kortex_core::Snapshot, kind: &str) -> Vec<String> {
    let mut out: Vec<String> = snapshot
        .symbols()
        .filter(|s| s.kind == kind)
        .map(|s| s.name.clone())
        .collect();
    out.sort();
    out
}

#[test]
fn locals_are_left_out_of_the_graph_but_calls_from_their_initialisers_stay() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("app.py"), SOURCE).unwrap();
    let snapshot = index(root.path(), &Config::default(), &Options::default())
        .unwrap()
        .snapshot;
    // `value`, `result`, `other` are locals; the module-level CONSTANT is kept.
    assert_eq!(names(&snapshot, "variable"), vec!["CONSTANT".to_string()]);
    assert_eq!(snapshot.locals["app.py"].len(), 3);
    let helper = snapshot.symbols().find(|s| s.name == "helper").unwrap();
    let run = snapshot.symbols().find(|s| s.name == "run").unwrap();
    // `result = helper()` is attributed to `run`, not to the dropped local `result`.
    assert!(
        snapshot.edges.iter().any(|e| e.kind == "CALLS"
            && e.source_id == run.symbol_id
            && e.target_id.as_deref() == Some(helper.symbol_id.as_str())),
        "call from a local's initialiser must be attributed to its function"
    );
    // Nothing in the graph points at a symbol that is not in it.
    let ids: std::collections::HashSet<&str> =
        snapshot.symbols().map(|s| s.symbol_id.as_str()).collect();
    for edge in &snapshot.edges {
        assert!(
            ids.contains(edge.source_id.as_str()),
            "dangling source {edge:?}"
        );
        if let Some(target) = &edge.target_id {
            assert!(ids.contains(target.as_str()), "dangling target {edge:?}");
        }
    }
    // With locals kept (resolver tests) they are present again.
    let kept = index(
        root.path(),
        &Config::default(),
        &Options {
            full: true,
            keep_locals: true,
            ..Options::default()
        },
    )
    .unwrap()
    .snapshot;
    assert_eq!(names(&kept, "variable").len(), 4);
    assert!(kept.locals.is_empty());
}

#[test]
fn incremental_index_gives_the_same_graph_as_a_full_one() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("app.py"), SOURCE).unwrap();
    fs::write(
        root.path().join("other.py"),
        "from app import helper\n\n\ndef again(x):\n    y = helper()\n    return y\n",
    )
    .unwrap();
    let first = index(root.path(), &Config::default(), &Options::default()).unwrap();
    let incremental = index(root.path(), &Config::default(), &Options::default()).unwrap();
    // Touch only one file: the other is reused from cached facts together with its locals.
    fs::write(root.path().join("app.py"), format!("{SOURCE}\n# changed\n")).unwrap();
    let changed = index(root.path(), &Config::default(), &Options::default()).unwrap();
    let full = index(
        root.path(),
        &Config::default(),
        &Options {
            full: true,
            ..Options::default()
        },
    )
    .unwrap();
    let key = |s: &kortex_core::Snapshot| {
        let mut e: Vec<_> = s
            .edges
            .iter()
            .map(|e| (e.id.clone(), e.kind.clone(), e.resolution.clone()))
            .collect();
        e.sort();
        (
            names(s, "variable"),
            s.symbols().count(),
            e,
            s.locals.keys().cloned().collect::<Vec<_>>(),
        )
    };
    assert_eq!(key(&first.snapshot), key(&incremental.snapshot));
    assert_eq!(key(&changed.snapshot), key(&full.snapshot));
}
