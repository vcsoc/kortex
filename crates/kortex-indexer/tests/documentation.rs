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
