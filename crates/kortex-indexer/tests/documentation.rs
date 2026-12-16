//! Documentation structure and cross-links. Documents are read as data and never executed.
use kortex_core::ParsedFile;
use kortex_parse::parse;

const SPEC: &str = "---\ntitle: Spec\n---\n# Kortex Specification\n\nIntro with `Config::validate()` and see [guide](docs/GUIDE.md#setup).\n\n## Requirements\n\n- **REQ-12**: The indexer MUST bound parse time, see `crates/kortex-parse/src/lib.rs:42`.\n- The viewer SHOULD render `Store`.\n- Plain bullet that mentions index_at_root in prose.\n\n```rust\nfn ignored_in_fence() {}\n```\n\n### Details\n\nSee also REQ-12 and kortex::Service.\n\nSetext Title\n============\n\n| ID | Text |\n| FR-3 | Output SHALL be deterministic |\n";

fn names(f: &ParsedFile, kind: &str) -> Vec<String> {
    f.symbols
        .iter()
        .filter(|s| s.kind == kind)
        .map(|s| s.qualified_name.clone())
        .collect()
}
fn refs(f: &ParsedFile, kind: &str) -> Vec<(String, String)> {
    f.references
        .iter()
        .filter(|r| r.kind == kind)
        .map(|r| (r.qualifier.clone().unwrap_or_default(), r.name.clone()))
        .collect()
}

#[test]
fn markdown_sections_requirements_and_references() {
    let f = parse("fixture", "SPEC.md", "markdown", SPEC).unwrap();
    assert_eq!(
        names(&f, "doc_section"),
        [
            "Kortex Specification",
            "Kortex Specification::Requirements",
            "Kortex Specification::Requirements::Details",
            "Setext Title"
        ]
    );
    let reqs = names(&f, "doc_requirement");
    assert!(reqs.iter().any(|r| r.ends_with("::REQ-12")), "{reqs:?}");
    assert!(reqs.iter().any(|r| r.ends_with("::FR-3")), "{reqs:?}");
    assert_eq!(reqs.len(), 3, "{reqs:?}");
    // The code span names a specific symbol; the link names a repository document and anchor.
    assert!(refs(&f, "DOCUMENTS").contains(&("Config".into(), "validate".into())));
    assert!(refs(&f, "LINKS_TO").contains(&("#setup".into(), "docs/GUIDE.md".into())));
    // References inside a requirement belong to that requirement.
    let spec: Vec<_> = f
        .references
        .iter()
        .filter(|r| r.kind == "SPECIFIES")
        .collect();
    assert!(spec.iter().any(
        |r| r.name == "crates/kortex-parse/src/lib.rs" && r.qualifier.as_deref() == Some("L42")
    ));
    assert!(spec.iter().any(|r| r.name == "Store"));
    // Prose identifiers are weaker MENTIONS evidence; fenced code is ignored entirely.
    assert!(
        refs(&f, "MENTIONS")
            .iter()
            .any(|(_, n)| n == "index_at_root")
    );
    assert!(f.references.iter().all(|r| r.name != "ignored_in_fence"));
    // Front matter is metadata, not content.
    assert!(f.symbols.iter().all(|s| s.name != "title"));
}
#[test]
fn requirement_ids_in_prose_reference_the_defining_requirement() {
    let f = parse("fixture", "SPEC.md", "markdown", SPEC).unwrap();
    assert!(
        f.references
            .iter()
            .any(|r| r.name == "REQ-12" && r.qualifier.as_deref() == Some("requirement"))
    );
}
#[test]
fn rst_asciidoc_and_text_headings() {
    let rst = parse(
        "fixture",
        "a.rst",
        "rst",
        "Title\n=====\n\nBody :py:func:`mod.run` and ``Thing``.\n\nSub\n---\n\nText\n",
    )
    .unwrap();
    assert_eq!(names(&rst, "doc_section"), ["Title", "Title::Sub"]);
    assert!(refs(&rst, "DOCUMENTS").contains(&("mod".into(), "run".into())));
    assert!(refs(&rst, "DOCUMENTS").contains(&(String::new(), "Thing".into())));
    let adoc = parse(
        "fixture",
        "a.adoc",
        "asciidoc",
        "= Doc\n\n== Part\n\nSee link:src/main.rs[main].\n",
    )
    .unwrap();
    assert_eq!(names(&adoc, "doc_section"), ["Doc", "Doc::Part"]);
    assert!(refs(&adoc, "LINKS_TO").contains(&(String::new(), "src/main.rs".into())));
    let text = parse(
        "fixture",
        "a.txt",
        "text",
        "1 Scope\n\nThe tool MUST work.\n\n1.1 Details\n\nMore.\n",
    )
    .unwrap();
    assert_eq!(names(&text, "doc_section"), ["Scope", "Scope::Details"]);
    assert_eq!(names(&text, "doc_requirement").len(), 1);
}
#[test]
fn extracted_binary_documents_use_page_breaks_and_headings() {
    let f = parse(
        "fixture",
        "spec.pdf",
        "document",
        "# Overview\n\nThe system SHALL log.\n\u{c}\n## Page two\n\nUses `run()`.\n",
    )
    .unwrap();
    let pages: Vec<_> = f
        .symbols
        .iter()
        .filter(|s| s.kind == "doc_section")
        .map(|s| s.attributes["page"].as_u64().unwrap())
        .collect();
    assert_eq!(pages, [1, 2]);
    assert_eq!(f.symbols[0].attributes["pages"], 2);
}

// ---- Cross-links between documentation, configuration and code. ----
use kortex_core::Snapshot;

fn graph(files: &[(&str, &str, &str)]) -> Snapshot {
    let mut s = Snapshot {
        repo_id: "fixture".into(),
        files: files
            .iter()
            .map(|(p, l, src)| parse("fixture", p, l, src).unwrap())
            .collect(),
        ..Default::default()
    };
    s.edges = kortex_languages::resolve(&s, None);
    s
}
fn edge(s: &Snapshot, kind: &str, from: &str, to: &str) -> Option<String> {
    let name = |id: &str| {
        s.files
            .iter()
            .flat_map(|f| &f.symbols)
            .find(|x| x.symbol_id == id)
            .map(|x| format!("{}#{}", x.file_path, x.qualified_name))
    };
    s.edges
        .iter()
        .find(|e| {
            e.kind == kind
                && name(&e.source_id)
                    .as_deref()
                    .is_some_and(|n| n.starts_with(from))
                && e.target_id
                    .as_deref()
                    .and_then(name)
                    .as_deref()
                    .is_some_and(|n| n.starts_with(to))
        })
        .map(|e| e.resolution.clone())
}

#[test]
fn documents_link_to_code_requirements_paths_and_config() {
    let s = graph(&[
        (
            "src/store.rs",
            "rust",
            "/// Satisfies REQ-12 for bounded parsing.\npub struct Store;\nimpl Store { pub fn open() {} }\npub fn index_at_root() {}\n",
        ),
        ("src/dup1.py", "python", "def shared():\n    pass\n"),
        ("src/dup2.py", "python", "def shared():\n    pass\n"),
        ("tests/t.rs", "rust", "fn test_req_12_bounds() {}\n"),
        (
            "docs/GUIDE.md",
            "markdown",
            "# Guide\n\n## Setup\n\nInstall.\n",
        ),
        (
            "docs/SPEC.md",
            "markdown",
            "# Spec\n\n- **REQ-12**: The indexer MUST bound parsing via `Store::open` in `src/store.rs:3`.\n- **REQ-99**: Nothing implements this, MUST exist.\n\nSee [setup](GUIDE.md#setup), [gone](GONE.md), `shared`, `Missing::symbol`, `index_at_root`.\n\nDetails: see REQ-12.\n",
        ),
        (
            "Cargo.toml",
            "toml",
            "[package]\nname = \"x\"\n[[bin]]\npath = \"src/store.rs\"\n",
        ),
    ]);
    // Qualified code span is exact; plain unique name is inferred; duplicates are ambiguous.
    assert_eq!(
        edge(
            &s,
            "SPECIFIES",
            "docs/SPEC.md#Spec::REQ-12",
            "src/store.rs#Store::open"
        )
        .as_deref(),
        Some("exact")
    );
    assert_eq!(
        edge(
            &s,
            "DOCUMENTS",
            "docs/SPEC.md#Spec",
            "src/store.rs#index_at_root"
        )
        .as_deref(),
        Some("inferred")
    );
    let shared = s
        .edges
        .iter()
        .find(|e| e.kind == "DOCUMENTS" && e.evidence.contains(" shared "))
        .unwrap();
    assert_eq!(
        (
            shared.resolution.as_str(),
            shared.candidates.len(),
            shared.target_id.is_none()
        ),
        ("ambiguous", 2, true)
    );
    // Missing symbols stay visible as unresolved evidence instead of being dropped or guessed.
    assert!(s.edges.iter().any(|e| e.kind == "DOCUMENTS"
        && e.resolution == "unresolved"
        && e.evidence.contains("Missing symbol")));
    // A path with a line number resolves to the innermost symbol at that line.
    assert_eq!(
        edge(
            &s,
            "SPECIFIES",
            "docs/SPEC.md#Spec::REQ-12",
            "src/store.rs#Store"
        )
        .as_deref(),
        Some("exact")
    );
    // Links resolve files and section anchors; broken links are unresolved.
    assert_eq!(
        edge(&s, "LINKS_TO", "docs/SPEC.md", "docs/GUIDE.md#Guide::Setup").as_deref(),
        Some("exact")
    );
    assert!(s.edges.iter().any(|e| e.kind == "LINKS_TO"
        && e.resolution == "unresolved"
        && e.evidence.contains("GONE.md")));
    // Requirement identifiers connect prose, source comments and tests.
    assert_eq!(
        edge(
            &s,
            "REFERENCES",
            "docs/SPEC.md#Spec",
            "docs/SPEC.md#Spec::REQ-12"
        )
        .as_deref(),
        Some("exact")
    );
    assert_eq!(
        edge(
            &s,
            "SATISFIES",
            "src/store.rs#Store",
            "docs/SPEC.md#Spec::REQ-12"
        )
        .as_deref(),
        Some("inferred")
    );
    assert_eq!(
        edge(
            &s,
            "VERIFIES",
            "tests/t.rs#test_req_12_bounds",
            "docs/SPEC.md#Spec::REQ-12"
        )
        .as_deref(),
        Some("inferred")
    );
    assert!(edge(&s, "VERIFIES", "tests/t.rs", "docs/SPEC.md#Spec::REQ-99").is_none());
    // Configuration paths connect manifests to the files they name.
    assert_eq!(
        edge(&s, "CONFIGURES", "Cargo.toml#bin::path", "src/store.rs").as_deref(),
        Some("exact")
    );
    // Coarse file-to-file links are derived for graph views.
    assert!(
        edge(
            &s,
            "DOCUMENTS",
            "docs/SPEC.md#docs/SPEC.md",
            "src/store.rs#src/store.rs"
        )
        .is_some()
    );
}
