use super::*;
use std::io::{Cursor, Write};
use zip::write::SimpleFileOptions;

fn lim() -> Limits {
    Limits::default()
}

fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in files {
        w.start_file(*name, SimpleFileOptions::default()).unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn run(path: &str, bytes: &[u8]) -> String {
    extract(path, bytes, &lim()).unwrap()
}

fn err_code(path: &str, bytes: &[u8], l: &Limits) -> String {
    extract(path, bytes, l).unwrap_err().code.to_string()
}

const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

fn docx_fixture() -> Vec<u8> {
    let doc = format!(
        r#"<?xml version="1.0"?><!DOCTYPE w:document [<!ENTITY xxe SYSTEM "file:///etc/passwd">]>
<w:document {W}><w:body>
<w:p><w:pPr><w:pStyle w:val="Title"/></w:pPr><w:r><w:t>Doc Title</w:t></w:r></w:p>
<w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Sub &amp; Heading</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Plain </w:t></w:r><w:r><w:t>text &xxe; here.</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>first item</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>second item</w:t></w:r></w:p>
<w:p><w:r><w:t>See </w:t></w:r><w:hyperlink r:id="rId5"><w:r><w:t>the site</w:t></w:r></w:hyperlink><w:r><w:t>.</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc></w:tr>
<w:tr><w:tc><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>D</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
</w:body></w:document>"#
    );
    let rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/a b" TargetMode="External"/></Relationships>"#;
    zip_of(&[
        ("word/document.xml", &doc),
        ("word/_rels/document.xml.rels", rels),
    ])
}

fn odt_fixture() -> Vec<u8> {
    let content = r#"<?xml version="1.0"?><office:document-content xmlns:office="o" xmlns:text="t" xmlns:xlink="x" xmlns:table="tb">
<office:automatic-styles><text:p>STYLE-NOISE</text:p></office:automatic-styles>
<office:body><office:text>
<text:h text:outline-level="1">Top</text:h>
<text:h text:outline-level="3">Deep</text:h>
<text:p>Hello<text:s text:c="2"/>world <text:a xlink:href="https://example.org/x">link text</text:a>!</text:p>
<text:list><text:list-item><text:p>one</text:p></text:list-item><text:list-item><text:p>two</text:p></text:list-item></text:list>
<table:table><table:table-row><table:table-cell><text:p>x</text:p></table:table-cell><table:table-cell><text:p>y</text:p></table:table-cell></table:table-row></table:table>
<text:p>note<text:note><text:note-body><text:p>FOOTNOTE</text:p></text:note-body></text:note>end</text:p>
</office:text></office:body></office:document-content>"#;
    zip_of(&[
        ("mimetype", "application/vnd.oasis.opendocument.text"),
        ("content.xml", content),
    ])
}

#[test]
fn docx_structure() {
    let out = run("a.DOCX", &docx_fixture());
    assert_eq!(
        out,
        "# Doc Title\n\n## Sub & Heading\n\nPlain text &xxe; here.\n\n- first item\n- second item\n\nSee [the site](https://example.com/a%20b) .\n\nA | B\nC | D\n"
    );
    assert!(!out.contains("root:"));
}

#[test]
fn odt_structure() {
    let out = run("a.odt", &odt_fixture());
    assert_eq!(
        out,
        "# Top\n\n### Deep\n\nHello world [link text](https://example.org/x) !\n\n- one\n- two\n\nx | y\n\nnoteend\n"
    );
}

#[test]
fn odp_and_ods() {
    let odp = r#"<office:document-content xmlns:office="o" xmlns:text="t" xmlns:draw="d" xmlns:presentation="p"><office:body><office:presentation>
<draw:page draw:name="a"><draw:frame presentation:class="title"><draw:text-box><text:p>Intro</text:p></draw:text-box></draw:frame><draw:frame><draw:text-box><text:p>body text</text:p></draw:text-box></draw:frame></draw:page>
<draw:page draw:name="b"><draw:frame><draw:text-box><text:p>second</text:p></draw:text-box></draw:frame></draw:page>
</office:presentation></office:body></office:document-content>"#;
    let out = run("a.odp", &zip_of(&[("content.xml", odp)]));
    assert_eq!(
        out,
        "## Slide 1\n\n### Intro\n\nbody text\n\n## Slide 2\n\nsecond\n"
    );
    let ods = r#"<office:document-content xmlns:office="o" xmlns:text="t" xmlns:table="tb"><office:body><office:spreadsheet>
<table:table table:name="Data"><table:table-row><table:table-cell><text:p>h1</text:p></table:table-cell><table:table-cell table:number-columns-repeated="1000"/></table:table-row>
<table:table-row><table:table-cell><text:p>1</text:p></table:table-cell><table:table-cell><text:p>2</text:p></table:table-cell></table:table-row></table:table>
</office:spreadsheet></office:body></office:document-content>"#;
    let out = run("a.ods", &zip_of(&[("content.xml", ods)]));
    assert_eq!(out, "## Sheet Data\n\nh1\n1 | 2\n");
}

#[test]
fn pptx_slides_in_numeric_order() {
    let slide = |title: &str, body: &str| {
        format!(
            r#"<p:sld xmlns:p="p" xmlns:a="a"><p:cSld><p:spTree>
<p:sp><p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr><p:txBody><a:p><a:r><a:t>{title}</a:t></a:r></a:p></p:txBody></p:sp>
<p:sp><p:txBody><a:p><a:r><a:t>{body}</a:t></a:r></a:p></p:txBody></p:sp>
</p:spTree></p:cSld></p:sld>"#
        )
    };
    let s1 = slide("One", "first body");
    let s2 = slide("Two", "second body");
    let s10 = slide("Ten", "tenth body");
    let z = zip_of(&[
        ("ppt/slides/slide10.xml", &s10),
        ("ppt/slides/slide2.xml", &s2),
        ("ppt/slides/slide1.xml", &s1),
    ]);
    let out = run("d.pptx", &z);
    assert_eq!(
        out,
        "## Slide 1\n\n### One\n\nfirst body\n\n## Slide 2\n\n### Two\n\nsecond body\n\n## Slide 3\n\n### Ten\n\ntenth body\n"
    );
}

#[test]
fn xlsx_shared_strings_and_sparse_cells() {
    let wb = r#"<workbook xmlns="m" xmlns:r="r"><sheets><sheet name="Budget" sheetId="1" r:id="rId1"/></sheets></workbook>"#;
    let rels = r#"<Relationships><Relationship Id="rId1" Type="x/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#;
    let ss = r#"<sst><si><t>Name</t></si><si><r><t>Amo</t></r><r><t>unt</t></r></si></sst>"#;
    let sheet = r#"<worksheet><sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row>
<row r="2"><c r="A2" t="inlineStr"><is><t>bob</t></is></c><c r="B2"><v>12.5</v></c><c r="C2" t="b"><v>1</v></c></row>
<row r="3"/></sheetData></worksheet>"#;
    let z = zip_of(&[
        ("xl/workbook.xml", wb),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/sharedStrings.xml", ss),
        ("xl/worksheets/sheet1.xml", sheet),
    ]);
    assert_eq!(
        run("b.xlsx", &z),
        "## Sheet Budget\n\nName |  | Amount\nbob | 12.5 | TRUE\n"
    );
}

#[test]
fn epub_uses_spine_order() {
    let container = r#"<container><rootfiles><rootfile full-path="OEBPS/content.opf"/></rootfiles></container>"#;
    let opf = r#"<package><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="text/b%20c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="b"/><itemref idref="a"/></spine></package>"#;
    let a = "<html><body><h1>Chapter A</h1><p>alpha</p></body></html>";
    let b = "<html><body><h1>Chapter B</h1><p>beta</p></body></html>";
    let z = zip_of(&[
        ("META-INF/container.xml", container),
        ("OEBPS/content.opf", opf),
        ("OEBPS/a.xhtml", a),
        ("OEBPS/text/b c.xhtml", b),
    ]);
    assert_eq!(
        run("book.epub", &z),
        "# Chapter B\n\nbeta\n\n# Chapter A\n\nalpha\n"
    );
}

#[test]
fn epub_fallback_sorted() {
    let z = zip_of(&[("z.xhtml", "<p>zed</p>"), ("b.xhtml", "<p>bee</p>")]);
    assert_eq!(run("x.epub", &z), "bee\n\nzed\n");
}

#[test]
fn html_conversion() {
    let html = r#"<!DOCTYPE html><html><head><title>T</title><style>p{}</style><script>var x="<p>no</p>";</script></head>
<body><!-- hidden --><h1>Main &amp; Title</h1><h3 class=x>Third</h3>
<p>Some <code>inline()</code> and <a href="https://e.com/?a=1&amp;b=2">a link</a> &copy; &#169; &#x41;&bogus;</p>
<ul><li>one</li><li>two<ul><li>nested</li></ul></li></ul>
<pre>fn main() {
    println!("hi");
}
</pre>
<table><tr><th>H1</th><th>H2</th></tr><tr><td>a</td><td>b</td></tr></table>
<p>end</p></body></html>"#;
    let out = run("p.html", html.as_bytes());
    assert_eq!(
        out,
        "# Main & Title\n\n### Third\n\nSome `inline()` and [a link](https://e.com/?a=1&b=2) \u{a9} \u{a9} A&bogus;\n\n- one\n- two\n- nested\n\n```\nfn main() {\n    println!(\"hi\");\n}\n```\n\nH1 | H2\na | b\n\nend\n"
    );
    assert!(!out.contains("var x"));
}

#[test]
fn rtf_conversion() {
    let rtf = br"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0 Arial;}}{\colortbl;\red0\green0\blue0;}{\*\generator Hidden;}\pard Hello \b bold\b0  caf\'e9\par Second\tab line\u8364? and \u-10179?\u-8704? done\line next \bullet  x\par {\info{\title Secret}}End}";
    let out = run("a.rtf", rtf);
    assert_eq!(
        out,
        "Hello bold caf\u{e9}\n\nSecond\tline\u{20ac} and \u{1F600} done\nnext \u{2022} x\n\nEnd\n"
    );
    assert_eq!(err_code("a.rtf", b"plain text", &lim()), "DOCUMENT_FORMAT");
}

fn pdf_fixture(pages: &[&str], encrypt: bool) -> Vec<u8> {
    use lopdf::content::{Content, Operation};
    use lopdf::{Document, Object, Stream, dictionary};
    let mut doc = Document::with_version("1.5");
    let pages_id = doc.new_object_id();
    let font = doc
        .add_object(dictionary! {"Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier"});
    let res = doc.add_object(dictionary! {"Font" => dictionary! {"F1" => font}});
    let mut kids: Vec<Object> = Vec::new();
    for text in pages {
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec!["F1".into(), 24.into()]),
                Operation::new("Td", vec![50.into(), 700.into()]),
                Operation::new("Tj", vec![Object::string_literal(*text)]),
                Operation::new("ET", vec![]),
            ],
        };
        let cid = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let pid =
            doc.add_object(dictionary! {"Type" => "Page", "Parent" => pages_id, "Contents" => cid});
        kids.push(pid.into());
    }
    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => kids, "Count" => count, "Resources" => res,
            "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
        }),
    );
    let cat = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    doc.trailer.set("Root", cat);
    if encrypt {
        let enc = doc.add_object(dictionary! {
            "Filter" => "Standard", "V" => 1, "R" => 2, "P" => -4,
            "O" => Object::string_literal("0123456789012345678901234567890!"),
            "U" => Object::string_literal("0123456789012345678901234567890!"),
        });
        doc.trailer.set("Encrypt", enc);
    }
    let mut buf = Vec::new();
    doc.save_to(&mut buf).unwrap();
    buf
}

#[test]
fn pdf_pages_separated_by_form_feed() {
    let out = run(
        "a.pdf",
        &pdf_fixture(&["Page one text", "Page two text"], false),
    );
    assert_eq!(out, "Page one text\n\u{c}\nPage two text\n");
}

#[test]
fn pdf_page_limit_truncates() {
    let l = Limits {
        max_pages: 1,
        ..lim()
    };
    let out = extract("a.pdf", &pdf_fixture(&["one", "two"], false), &l).unwrap();
    assert!(out.starts_with("one\n") && !out.contains("two") && out.contains("truncated"));
}

#[test]
fn encrypted_pdf_is_rejected() {
    assert_eq!(
        err_code("a.pdf", &pdf_fixture(&["secret"], true), &lim()),
        "ENCRYPTED_DOCUMENT"
    );
}

fn doc_fixture(flags: u16) -> Vec<u8> {
    let t1: Vec<u8> = b"Hello caf\xe9\rField: \x13 PAGE \x14\x33\x15 end\r".to_vec();
    let t2: Vec<u16> = "Wide \u{4f60}\r".encode_utf16().collect();
    let (n1, n2) = (t1.len() as u32, t2.len() as u32);
    let mut word = vec![0u8; 4096];
    let put16 = |w: &mut Vec<u8>, o: usize, v: u16| w[o..o + 2].copy_from_slice(&v.to_le_bytes());
    let put32 = |w: &mut Vec<u8>, o: usize, v: u32| w[o..o + 4].copy_from_slice(&v.to_le_bytes());
    put16(&mut word, 0, 0xA5EC);
    put16(&mut word, 2, 0x00C1);
    put16(&mut word, 10, flags);
    put16(&mut word, 32, 14);
    put16(&mut word, 62, 22);
    put32(&mut word, 64 + 12, n1 + n2);
    put16(&mut word, 152, 93);
    put32(&mut word, 154 + 33 * 8, 0);
    put32(&mut word, 154 + 33 * 8 + 4, 33);
    word[1024..1024 + t1.len()].copy_from_slice(&t1);
    for (i, u) in t2.iter().enumerate() {
        put16(&mut word, 2048 + i * 2, *u);
    }
    let mut clx = vec![2u8];
    clx.extend_from_slice(&28u32.to_le_bytes());
    for cp in [0, n1, n1 + n2] {
        clx.extend_from_slice(&cp.to_le_bytes());
    }
    for fc in [(1024u32 * 2) | 0x4000_0000, 2048] {
        clx.extend_from_slice(&[0, 0]);
        clx.extend_from_slice(&fc.to_le_bytes());
        clx.extend_from_slice(&[0, 0]);
    }
    let mut cf = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    cf.create_stream("/WordDocument")
        .unwrap()
        .write_all(&word)
        .unwrap();
    let tname = if flags & 0x200 != 0 {
        "/1Table"
    } else {
        "/0Table"
    };
    cf.create_stream(tname).unwrap().write_all(&clx).unwrap();
    cf.flush().unwrap();
    cf.into_inner().into_inner()
}

#[test]
fn legacy_doc_piece_table() {
    for flags in [0x0200u16, 0] {
        let out = run("old.doc", &doc_fixture(flags));
        assert_eq!(
            out,
            format!(
                "{}\n\nHello caf\u{e9}\n\nField: 3 end\n\nWide \u{4f60}\n",
                doc::MARKER
            )
        );
    }
}

#[test]
fn legacy_doc_encrypted_and_fallback() {
    assert_eq!(
        err_code("old.doc", &doc_fixture(0x0300), &lim()),
        "ENCRYPTED_DOCUMENT"
    );
    // Break the magic so the piece table is skipped: scan fallback finds text.
    let mut cf = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
    let mut data = vec![0u8; 600];
    data.extend_from_slice(b"This is some recoverable text.");
    data.extend_from_slice(&[0u8; 50]);
    cf.create_stream("/WordDocument")
        .unwrap()
        .write_all(&data)
        .unwrap();
    cf.flush().unwrap();
    let out = run("x.doc", &cf.into_inner().into_inner());
    assert!(out.starts_with(doc::MARKER) && out.contains("This is some recoverable text."));
}

#[test]
fn extension_predicates() {
    for p in [
        "a.PDF", "x/y.Docx", "a.docm", "a.dotx", "a.ods", "a.xhtml", "a.rtf", "a.htm", "a.epub",
        "a.doc",
    ] {
        assert!(is_extractable(p), "{p}");
    }
    for p in ["a.txt", "docx", "a.md", "dir.docx/readme"] {
        assert!(!is_extractable(p), "{p}");
    }
    assert!(is_binary_format("a.pdf") && is_binary_format("A.XLSX") && is_binary_format("a.doc"));
    assert!(
        !is_binary_format("a.rtf") && !is_binary_format("a.html") && !is_binary_format("a.xhtml")
    );
}

#[test]
fn input_limit() {
    let l = Limits {
        max_input_bytes: 10,
        ..lim()
    };
    assert_eq!(err_code("a.html", &[b'a'; 11], &l), "RESOURCE_LIMIT");
}

#[test]
fn entry_limit() {
    let l = Limits {
        max_entries: 2,
        ..lim()
    };
    let z = zip_of(&[("a", "1"), ("b", "2"), ("c", "3")]);
    assert_eq!(err_code("a.docx", &z, &l), "RESOURCE_LIMIT");
}

#[test]
fn zip_bomb_is_refused_without_allocating() {
    let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
    w.start_file("word/document.xml", SimpleFileOptions::default())
        .unwrap();
    let chunk = vec![b' '; 1024 * 1024];
    for _ in 0..100 {
        w.write_all(&chunk).unwrap();
    }
    let z = w.finish().unwrap().into_inner();
    assert!(z.len() < 1024 * 1024, "fixture must be highly compressed");
    assert_eq!(err_code("bomb.docx", &z, &lim()), "RESOURCE_LIMIT");
    // The cap applies across entries too.
    let l = Limits {
        max_uncompressed_bytes: 1000,
        ..lim()
    };
    let body = "x".repeat(600);
    let z = zip_of(&[
        ("word/document.xml", &body),
        ("word/_rels/document.xml.rels", &body),
    ]);
    assert_eq!(err_code("a.docx", &z, &l), "RESOURCE_LIMIT");
}

#[test]
fn xml_depth_is_capped() {
    let deep = format!("{}{}", "<a>".repeat(300), "</a>".repeat(300));
    let z = zip_of(&[("content.xml", &deep)]);
    assert_eq!(err_code("d.odt", &z, &lim()), "RESOURCE_LIMIT");
}

#[test]
fn truncation_marker_and_bound() {
    let big = format!("<p>{}</p>", "word ".repeat(5000));
    let l = Limits {
        max_output_bytes: 1000,
        ..lim()
    };
    let out = extract("a.html", big.as_bytes(), &l).unwrap();
    assert!(out.len() <= 1000, "{}", out.len());
    assert!(out.ends_with("\n<!-- kortex: output truncated at limit -->\n"));
    // Multibyte content is cut on a char boundary.
    let multi = format!("<p>{}</p>", "\u{4f60}".repeat(2000));
    let out = extract("a.html", multi.as_bytes(), &l).unwrap();
    assert!(out.contains("truncated") && out.len() <= 1000);
}

#[test]
fn normalisation_rules() {
    let out = run(
        "a.html",
        b"<p>a\x00b\x07c  \r\n</p>\r\n\r\n\r\n\r\n<p>d</p>",
    );
    assert_eq!(out, "abc\n\nd\n");
    assert_eq!(run("a.html", b""), "\n");
}

#[test]
fn deterministic() {
    let fixtures: Vec<(&str, Vec<u8>)> = vec![
        ("a.docx", docx_fixture()),
        ("a.odt", odt_fixture()),
        ("a.pdf", pdf_fixture(&["x", "y"], false)),
        ("a.doc", doc_fixture(0x200)),
    ];
    for (p, b) in fixtures {
        assert_eq!(run(p, &b), run(p, &b), "{p}");
    }
}

#[test]
fn corrupt_inputs_never_panic() {
    let fixtures: Vec<(&str, Vec<u8>)> = vec![
        ("a.docx", docx_fixture()),
        ("a.odt", odt_fixture()),
        ("a.pdf", pdf_fixture(&["hello", "world"], false)),
        ("a.doc", doc_fixture(0x200)),
        ("a.rtf", br"{\rtf1 hi {\b bold}\par \u8364? \'e9}".to_vec()),
        (
            "a.html",
            b"<h1>x</h1><p>y<a href=\"z\">q</a><table><tr><td>1".to_vec(),
        ),
        (
            "a.epub",
            zip_of(&[
                (
                    "META-INF/container.xml",
                    "<c><rootfile full-path=\"o.opf\"/></c>",
                ),
                ("o.opf", "<package/>"),
                ("a.xhtml", "<p>x</p>"),
            ]),
        ),
    ];
    for (path, bytes) in &fixtures {
        // Truncations.
        let step = (bytes.len() / 60).max(1);
        for n in (0..bytes.len()).step_by(step) {
            let _ = extract(path, &bytes[..n], &lim());
        }
        // Byte flips with a deterministic xorshift.
        let mut s = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..150 {
            let mut b = bytes.clone();
            for _ in 0..4 {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                let i = (s as usize) % b.len();
                b[i] ^= (s >> 32) as u8 | 1;
            }
            let _ = extract(path, &b, &lim());
        }
    }
}

#[test]
fn unsupported_extension_errors() {
    assert_eq!(err_code("a.txt", b"x", &lim()), "DOCUMENT_FORMAT");
    assert_eq!(err_code("noext", b"x", &lim()), "DOCUMENT_FORMAT");
    assert_eq!(err_code("a.docx", b"not a zip", &lim()), "DOCUMENT_FORMAT");
}
