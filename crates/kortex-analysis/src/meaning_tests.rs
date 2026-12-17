//! Search by meaning end to end with the real embedded model: index a tiny project, build the
//! meaning index, then check each layer on its own.
use super::*;
use crate::meaning::{build_meaning, meaning_complete, shared_embedder};
use kortex_storage::meaning::QueryEmbedder;
use std::fs;

fn project() -> (tempfile::TempDir, std::path::PathBuf, kortex_config::Config) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repo");
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("guard.ts"),
        "/** Reject requests that carry no valid login session. */\nexport function requireAuth(req: Request) {\n  return req.session !== undefined;\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("chart.ts"),
        "/** Draw a bar chart of monthly revenue. */\nexport function renderChart(data: number[]) {\n  return data.map((n) => n * 2);\n}\n",
    )
    .unwrap();
    fs::write(
        root.join("mailer.ts"),
        "export function sendWelcomeEmail(to: string) {\n  return to.length;\n}\n",
    )
    .unwrap();
    let config = kortex_config::Config::default();
    kortex_indexer::index_at_root(&root, &config, &Default::default()).unwrap();
    let root = root.canonicalize().unwrap();
    (temp, root, config)
}

fn names(layer: &Value) -> Vec<String> {
    layer
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["name"].as_str().unwrap_or("").to_owned())
        .collect()
}

#[test]
fn both_layers_find_auth_code_from_the_word_authentication() {
    let (_temp, root, config) = project();
    let built = build_meaning(&root, &config, &mut |_, _| {}).unwrap();
    assert!(built["cards"].as_u64().unwrap() >= 3);
    assert_eq!(built["missing_vectors"], 0);
    assert!(meaning_complete(&root, &config).unwrap());

    let store = Store::open_with_storage(&root, &config.index.storage, false).unwrap();
    store.read_session().unwrap();

    // Layer 1 alone: no embedder, so the Meaning layer says why it is empty.
    let layers = store.search_layers("authentication", 10, None).unwrap();
    let determined = names(&layers["determined"]);
    assert!(
        determined.contains(&"requireAuth".to_owned()),
        "{determined:?}"
    );
    assert!(!determined.contains(&"renderChart".to_owned()));
    let why = layers["determined"][0]["why"].to_string();
    assert!(why.contains("concept authentication"), "{why}");
    assert!(layers["meaning"].as_array().unwrap().is_empty());
    assert!(layers["notes"].to_string().contains("model not loaded"));

    // Layer 2: words that share nothing with the code still land on it.
    let layers = store
        .search_layers(
            "block people who are not logged in",
            10,
            Some(shared_embedder()),
        )
        .unwrap();
    let meaning = names(&layers["meaning"]);
    let determined = names(&layers["determined"]);
    let found = meaning
        .iter()
        .chain(determined.iter())
        .position(|n| n == "requireAuth");
    assert!(
        found.is_some(),
        "meaning {meaning:?} determined {determined:?}"
    );
    let sim = layers["meaning"][0]["similarity"].as_f64().unwrap_or(0.0);
    assert!((0.22..=1.0).contains(&sim), "similarity {sim}");

    // Unrelated code is not pulled in by Layer 1.
    let layers = store
        .search_layers("revenue chart", 10, Some(shared_embedder()))
        .unwrap();
    let top: Vec<String> = names(&layers["determined"]).into_iter().take(2).collect();
    assert!(top.contains(&"renderChart".to_owned()), "{top:?}");
    assert!(!names(&layers["determined"]).contains(&"requireAuth".to_owned()));
}

#[test]
fn rebuilding_reuses_vectors_and_never_changes_the_graph() {
    let (_temp, root, config) = project();
    let first = build_meaning(&root, &config, &mut |_, _| {}).unwrap();
    assert!(first["embedded_now"].as_u64().unwrap() > 0);
    let edges_before = {
        let store = Store::open_with_storage(&root, &config.index.storage, false).unwrap();
        store.read_session().unwrap();
        store
            .meaning_status(kortex_search::bundled::MODEL_KEY)
            .unwrap()
    };
    let second = build_meaning(&root, &config, &mut |_, _| {}).unwrap();
    assert_eq!(
        second["embedded_now"], 0,
        "unchanged cards are not embedded again"
    );
    assert_eq!(second["terms_built"], false);
    assert_eq!(
        edges_before.vectors as u64,
        second["vectors"].as_u64().unwrap()
    );
    // Vectors only rank: the node/edge tables are untouched by the meaning tables.
    let db = rusqlite::Connection::open_with_flags(
        root.join(".kortex/index.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let embedding_edges: i64 = db
        .query_row(
            "SELECT count(*) FROM edges WHERE kind LIKE '%EMBED%' OR kind LIKE '%SIMILAR%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(embedding_edges, 0);
}

#[test]
fn the_shared_embedder_is_unit_length_and_thread_safe() {
    let e = shared_embedder();
    let v = e.embed_query("parse a configuration file").unwrap();
    assert_eq!(v.len(), 384);
    let norm: f32 = v.iter().map(|x| x * x).sum();
    assert!((norm - 1.0).abs() < 1e-3);
    std::thread::scope(|s| {
        let hs: Vec<_> = (0..3)
            .map(|_| {
                s.spawn(|| {
                    shared_embedder()
                        .embed_query("parse a configuration file")
                        .unwrap()
                })
            })
            .collect();
        for h in hs {
            assert_eq!(h.join().unwrap(), v);
        }
    });
}
