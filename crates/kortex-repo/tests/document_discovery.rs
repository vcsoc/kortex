//! Binary and markup documents are converted in-process during discovery; nothing is executed.
use kortex_config::Config;
use kortex_repo::{discover, language};
use std::io::Write;

fn docx(body: &str) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut out);
        let options = zip::write::SimpleFileOptions::default();
        z.start_file("[Content_Types].xml", options).unwrap();
        z.write_all(br#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#).unwrap();
        z.start_file("word/document.xml", options).unwrap();
        z.write_all(format!(r#"<?xml version="1.0"?><w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}</w:body></w:document>"#).as_bytes()).unwrap();
        z.finish().unwrap();
    }
    out.into_inner()
}

#[test]
fn documents_are_extracted_deterministically_and_corrupt_ones_are_diagnostics() {
    for (name, expected) in [
        ("a.md", "markdown"),
        ("a.rst", "rst"),
        ("a.adoc", "asciidoc"),
        ("a.txt", "text"),
        ("a.html", "html"),
        ("a.docx", "document"),
        ("a.pdf", "document"),
        ("a.doc", "document"),
        ("a.rtf", "document"),
        ("a.toml", "toml"),
        ("a.kt", "kotlin"),
    ] {
        assert_eq!(language(name), Some(expected), "{name}");
    }
    // Lockfiles, Kortex state and build-input text files are not documentation or configuration.
    for name in [
        "package-lock.json",
        "Cargo.lock",
        "index-owner.json",
        "requirements.txt",
        "CMakeLists.txt",
    ] {
        assert_eq!(language(name), None, "{name}");
    }
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    std::fs::write(
        root.join("design.docx"),
        docx(r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Design Notes</w:t></w:r></w:p><w:p><w:r><w:t>REQ-7: the scheduler MUST run.</w:t></w:r></w:p>"#),
    )
    .unwrap();
    std::fs::write(
        root.join("broken.pdf"),
        b"%PDF-1.4 not really a pdf \x00\x01\x02",
    )
    .unwrap();
    std::fs::write(
        root.join("page.html"),
        "<html><body><h1>Web</h1><script>alert(1)</script><p>Text</p></body></html>",
    )
    .unwrap();
    std::fs::write(root.join("notes.rtf"), r"{\rtf1\ansi Hello\par World}").unwrap();
    let first = discover(&root, &Config::default()).unwrap();
    let second = discover(&root, &Config::default()).unwrap();
    let by = |inv: &kortex_repo::Inventory, path: &str| {
        inv.files
            .iter()
            .find(|f| f.path == path)
            .map(|f| (f.source.clone(), f.content_hash.clone()))
    };
    let (docx_text, hash1) = by(&first, "design.docx").expect("docx indexed");
    assert!(docx_text.contains("# Design Notes"), "{docx_text}");
    assert!(docx_text.contains("REQ-7"));
    assert_eq!(
        by(&second, "design.docx").unwrap().1,
        hash1,
        "extraction must be deterministic"
    );
    let (html, _) = by(&first, "page.html").unwrap();
    assert!(html.contains("# Web") && !html.contains("alert"), "{html}");
    assert!(by(&first, "notes.rtf").unwrap().0.contains("Hello"));
    // A corrupt document is a per-file diagnostic, never a fatal inventory error.
    assert!(by(&first, "broken.pdf").is_none());
    assert!(
        first
            .diagnostics
            .iter()
            .any(|d| d.starts_with("broken.pdf:")),
        "{:?}",
        first.diagnostics
    );
}
