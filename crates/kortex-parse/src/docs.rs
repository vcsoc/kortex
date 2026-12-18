//! Documentation structure: sections, normative requirements and explicit code/path/link references.
//!
//! Input is text. Markdown, reStructuredText, AsciiDoc and plain text are read directly; PDF, DOCX,
//! ODT, PPTX, XLSX, RTF, EPUB and HTML arrive as the normalized pseudo-Markdown produced by
//! `kortex-docs` (ATX headings, `- ` items, `[text](url)` links, form feeds between pages).
//! Nothing here follows links, opens referenced files or evaluates embedded content.
use super::{Sink, span as node_span};
use kortex_core::{Reference, Result, Span, Symbol, hash, id};
use serde_json::json;

pub(super) fn supports(lang: &str) -> bool {
    matches!(
        lang,
        "markdown" | "rst" | "asciidoc" | "text" | "html" | "document"
    )
}

const MAX_SECTIONS: usize = 5000;
const MAX_REQUIREMENTS: usize = 3000;
const MAX_REFERENCES: usize = 30000;
const MAX_LINE: usize = 4000;

const SOURCE_EXTENSIONS: &[&str] = &[
    "rs", "py", "pyi", "ts", "tsx", "js", "jsx", "mjs", "cjs", "go", "kt", "kts", "swift", "scala",
    "lua", "sh", "bash", "zsh", "dart", "zig", "sql", "json", "yaml", "yml", "toml", "java", "cs",
    "c", "h", "cc", "cpp", "cxx", "hpp", "hh", "rb", "php", "gd", "godot", "tscn", "tres", "md",
    "rst", "adoc", "txt", "html", "xml", "proto", "graphql", "gradle", "lock", "cfg", "ini", "mk",
    "cmake", "vue", "svelte",
];
const NOT_SYMBOLS: &[&str] = &[
    "true",
    "false",
    "null",
    "none",
    "nil",
    "undefined",
    "void",
    "self",
    "this",
    "int",
    "str",
    "string",
    "bool",
    "boolean",
    "float",
    "double",
    "char",
    "byte",
    "any",
    "object",
    "list",
    "dict",
    "map",
    "set",
    "array",
    "fn",
    "let",
    "const",
    "var",
    "def",
    "class",
    "struct",
    "enum",
    "type",
    "use",
    "import",
    "from",
    "return",
    "if",
    "else",
    "for",
    "while",
    "match",
    "new",
    "get",
    "post",
    "put",
    "delete",
    "json",
    "yaml",
    "toml",
    "sql",
    "http",
    "https",
    "api",
    "cli",
    "url",
    "uri",
    "id",
    "ok",
    "err",
    "todo",
    "e.g",
    "i.e",
];

#[derive(Clone)]
struct Heading {
    level: usize,
    title: String,
    start: usize,
    start_line: usize,
    /// Byte offset one past the last line of the heading construct.
    body_start: usize,
    name_start: usize,
    name_end: usize,
    end: usize,
    page: usize,
}
struct LineInfo<'a> {
    text: &'a str,
    start: usize,
    number: usize,
}

fn lines(source: &str) -> Vec<LineInfo<'_>> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, raw) in source.split_inclusive('\n').enumerate() {
        out.push(LineInfo {
            text: raw.trim_end_matches(['\n', '\r']),
            start,
            number: i + 1,
        });
        start += raw.len();
    }
    out
}
fn clean_title(t: &str) -> String {
    // Remove inline markup and link targets: "[text](target)" becomes "text".
    let chars: Vec<char> = t.trim().trim_end_matches('#').trim().chars().collect();
    let mut result = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == ']' && chars.get(i + 1) == Some(&'(') {
            let mut depth = 1;
            i += 2;
            while i < chars.len() && depth > 0 {
                match chars[i] {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        if !matches!(c, '`' | '*' | '[' | ']') {
            result.push(c);
        }
        i += 1;
    }
    result.trim().to_owned()
}
fn slug(title: &str) -> String {
    let mut s = String::new();
    for c in title.to_lowercase().chars() {
        if c.is_alphanumeric() || c == '_' || c == '-' {
            s.push(c);
        } else if c.is_whitespace() {
            s.push('-');
        }
    }
    s
}
fn fence_marker(line: &str) -> Option<&str> {
    let t = line.trim_start();
    if t.starts_with("```") {
        Some("```")
    } else if t.starts_with("~~~") {
        Some("~~~")
    } else {
        None
    }
}
fn adornment(line: &str) -> Option<char> {
    let t = line.trim_end();
    let c = t.chars().next()?;
    (t.chars().count() >= 3
        && t.chars().all(|x| x == c)
        && matches!(
            c,
            '=' | '-' | '~' | '^' | '"' | '#' | '*' | '+' | '`' | ':' | '.' | '\'' | '_'
        ))
    .then_some(c)
}
fn numbered_heading(line: &str) -> Option<(usize, &str)> {
    // "1 Scope", "2.3 Interfaces", "4.1.2. Title": short, capitalised, no sentence punctuation.
    let t = line.trim();
    if t.len() > 90 || t.len() < 4 {
        return None;
    }
    let (num, rest) = t.split_once(char::is_whitespace)?;
    let num = num.trim_end_matches('.');
    if num.is_empty()
        || !num
            .split('.')
            .all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let rest = rest.trim();
    let first = rest.chars().next()?;
    if !first.is_uppercase()
        || rest.ends_with(['.', ',', ';', ':'])
        || rest.split_whitespace().count() > 12
    {
        return None;
    }
    Some((num.split('.').count(), rest))
}

fn detect_headings(source: &str, ls: &[LineInfo<'_>], lang: &str, format: &str) -> Vec<Heading> {
    let mut headings: Vec<Heading> = Vec::new();
    let mut fence: Option<&str> = None;
    let mut page = 1;
    let mut rst_styles: Vec<(char, bool)> = Vec::new();
    let mut front_matter = lang == "markdown" && ls.first().is_some_and(|l| l.text.trim() == "---");
    let mut i = 0;
    let loose = matches!(lang, "text" | "document") && format != "docx" && format != "odt";
    while i < ls.len() {
        let l = &ls[i];
        if l.text.contains('\u{c}') {
            page += l.text.matches('\u{c}').count();
        }
        if front_matter {
            if i > 0 && matches!(l.text.trim(), "---" | "...") {
                front_matter = false;
            }
            i += 1;
            continue;
        }
        if let Some(marker) = fence {
            if l.text.trim_start().starts_with(marker) {
                fence = None;
            }
            i += 1;
            continue;
        }
        if lang != "rst"
            && let Some(marker) = fence_marker(l.text)
        {
            fence = Some(marker);
            i += 1;
            continue;
        }
        if lang == "asciidoc" && l.text.trim() == "----" {
            // Listing block until the closing delimiter.
            i += 1;
            while i < ls.len() && ls[i].text.trim() != "----" {
                i += 1;
            }
            i += 1;
            continue;
        }
        let mut found: Option<(usize, String, usize, usize, usize)> = None; // level,title,name_start,name_end,lines consumed
        let t = l.text;
        let indent = t.len() - t.trim_start().len();
        if lang == "asciidoc" {
            let hashes = t.chars().take_while(|c| *c == '=').count();
            if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
                let title = t[hashes..].trim();
                found = Some((
                    hashes,
                    title.to_owned(),
                    l.start + hashes + 1,
                    l.start + t.len(),
                    1,
                ));
            }
        } else if lang == "rst" {
            let next = ls.get(i + 1).map(|n| n.text);
            let prev_over = adornment(t).filter(|_| {
                ls.get(i + 1)
                    .is_some_and(|n| !n.text.trim().is_empty() && adornment(n.text).is_none())
                    && ls
                        .get(i + 2)
                        .is_some_and(|n| adornment(n.text) == adornment(t))
            });
            if let Some(c) = prev_over {
                let title = ls[i + 1].text.trim();
                let level = rst_level(&mut rst_styles, c, true);
                found = Some((
                    level,
                    title.to_owned(),
                    ls[i + 1].start,
                    ls[i + 1].start + ls[i + 1].text.len(),
                    3,
                ));
            } else if !t.trim().is_empty()
                && indent == 0
                && adornment(t).is_none()
                && let Some(c) = next.and_then(adornment)
                && next.is_some_and(|n| {
                    n.trim_end().chars().count() >= t.trim_end().chars().count().min(3)
                })
                && t.trim_end().chars().count() <= next.map_or(0, |n| n.trim_end().chars().count())
            {
                let level = rst_level(&mut rst_styles, c, false);
                found = Some((level, t.trim().to_owned(), l.start, l.start + t.len(), 2));
            }
        } else {
            // Markdown/ATX is also what the binary-format extractors emit.
            let hashes = t.chars().take_while(|c| *c == '#').count();
            if indent < 4 && (1..=6).contains(&hashes) && t[hashes..].starts_with([' ', '\t']) {
                let title = t[hashes..].trim();
                if !title.is_empty() {
                    found = Some((
                        hashes,
                        title.to_owned(),
                        l.start + hashes + 1,
                        l.start + t.len(),
                        1,
                    ));
                }
            } else if !t.trim().is_empty()
                && indent < 4
                && !t.trim_start().starts_with(['-', '*', '+', '>', '|', '#'])
                && ls.get(i + 1).is_some_and(|n| {
                    let n = n.text.trim_end();
                    n.len() >= 3 && (n.chars().all(|c| c == '=') || n.chars().all(|c| c == '-'))
                })
                && (i == 0 || ls[i - 1].text.trim().is_empty())
            {
                let level = if ls[i + 1].text.trim_start().starts_with('=') {
                    1
                } else {
                    2
                };
                found = Some((level, t.trim().to_owned(), l.start, l.start + t.len(), 2));
            } else if loose
                && let Some((level, title)) = numbered_heading(t)
                && (i == 0 || ls[i - 1].text.trim().is_empty())
                && ls.get(i + 1).is_none_or(|n| n.text.trim().is_empty())
            {
                let off = t.len() - t.trim_start().len() + (t.trim().len() - title.len());
                found = Some((
                    level.min(6),
                    title.to_owned(),
                    l.start + off,
                    l.start + t.len(),
                    1,
                ));
            }
        }
        if let Some((level, title, name_start, name_end, consumed)) = found {
            let cleaned = clean_title(&title);
            if !cleaned.is_empty() {
                let body_start = ls.get(i + consumed).map_or(source.len(), |n| n.start);
                headings.push(Heading {
                    level,
                    title: cleaned,
                    start: l.start,
                    start_line: l.number,
                    body_start,
                    name_start,
                    name_end,
                    end: source.len(),
                    page,
                });
            }
            i += consumed;
            continue;
        }
        i += 1;
    }
    // Section end: next heading of the same or shallower level.
    for k in 0..headings.len() {
        let level = headings[k].level;
        let end = headings[k + 1..]
            .iter()
            .find(|h| h.level <= level)
            .map_or(source.len(), |h| h.start);
        headings[k].end = end;
    }
    headings
}
fn rst_level(styles: &mut Vec<(char, bool)>, c: char, over: bool) -> usize {
    if let Some(i) = styles.iter().position(|s| *s == (c, over)) {
        i + 1
    } else {
        styles.push((c, over));
        styles.len()
    }
}

fn span_of(source: &str, start: usize, end: usize) -> Span {
    let line_of = |at: usize| source[..at].bytes().filter(|b| *b == b'\n').count() + 1;
    let col_of = |at: usize| at - source[..at].rfind('\n').map_or(0, |p| p + 1) + 1;
    Span {
        start_byte: start,
        end_byte: end,
        start_line: line_of(start),
        start_col: col_of(start),
        end_line: line_of(end),
        end_col: col_of(end),
    }
}
fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
fn requirement_id(text: &str) -> Option<(usize, usize)> {
    // [A-Z][A-Z0-9]{1,9}(-[A-Z0-9]{1,10})*-\d{1,5}
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_uppercase()
            && (i == 0
                || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'-' || b[i - 1] == b'_'))
        {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_uppercase() || b[j].is_ascii_digit()) {
                j += 1;
            }
            if (2..=10).contains(&(j - i)) {
                // one or more -SEGMENT parts, last segment numeric
                let mut k = j;
                let mut last_numeric = false;
                let mut parts = 0;
                while k < b.len() && b[k] == b'-' {
                    let s = k + 1;
                    let mut e = s;
                    while e < b.len() && (b[e].is_ascii_uppercase() || b[e].is_ascii_digit()) {
                        e += 1;
                    }
                    if e == s || e - s > 10 {
                        break;
                    }
                    last_numeric = b[s..e].iter().all(u8::is_ascii_digit) && e - s <= 5;
                    parts += 1;
                    k = e;
                }
                if parts >= 1
                    && last_numeric
                    && !b
                        .get(k)
                        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    return Some((i, k));
                }
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    None
}
fn normative(text: &str) -> Option<&'static str> {
    for (needle, level) in [
        ("MUST NOT", "must"),
        ("SHALL NOT", "must"),
        ("MUST", "must"),
        ("SHALL", "must"),
        ("REQUIRED", "must"),
        ("SHOULD NOT", "should"),
        ("SHOULD", "should"),
        ("RECOMMENDED", "should"),
    ] {
        let mut from = 0;
        while let Some(p) = text[from..].find(needle) {
            let at = from + p;
            let before = text[..at].chars().next_back();
            let after = text[at + needle.len()..].chars().next();
            if !before.is_some_and(word_char) && !after.is_some_and(word_char) {
                return Some(level);
            }
            from = at + needle.len();
        }
    }
    None
}
/// Definition position: the identifier leads the unit (after bullets, bold, brackets, table pipes).
fn leading_requirement_id(text: &str) -> Option<String> {
    let (s, e) = requirement_id(text)?;
    let lead = &text[..s];
    lead.chars()
        .all(|c| {
            c.is_whitespace()
                || matches!(c, '-' | '*' | '+' | '|' | '[' | '(' | '_' | '#' | '>' | '`')
                || c.is_ascii_digit()
                || c == '.'
        })
        .then(|| text[s..e].to_owned())
}

fn symbol_like(c: &str) -> Option<(Option<String>, String)> {
    let c = c.trim();
    let c = c.strip_suffix("()").unwrap_or(c);
    // Drop call arguments: foo(a, b)
    let c = match c.find('(') {
        Some(p) if c.ends_with(')') => &c[..p],
        Some(_) => return None,
        None => c,
    };
    let c = c
        .trim_start_matches(['&', '*', '@', '$'])
        .trim_end_matches(['!', ';']);
    if c.is_empty() || c.len() > 160 {
        return None;
    }
    let first = c.chars().next()?;
    if !(first.is_alphabetic() || first == '_') {
        return None;
    }
    // Digests and similar identifiers are data, not declarations.
    if c.len() >= 16 && c.chars().all(|ch| ch.is_ascii_hexdigit()) {
        return None;
    }
    if !c.chars().all(|ch| {
        ch.is_alphanumeric() || matches!(ch, '_' | ':' | '.' | '#' | '$' | '-' | '/' | '<' | '>')
    }) {
        return None;
    }
    // Generic arguments and path-ish fragments are not symbol references.
    if c.contains(['<', '>', '/', '-']) {
        return None;
    }
    let canonical = c
        .replace("::", "\u{0}")
        .replace(['.', '#'], "::")
        .replace('\u{0}', "::");
    let canonical = canonical.trim_matches(':').to_owned();
    if canonical.is_empty() || canonical.contains(":::") {
        return None;
    }
    if NOT_SYMBOLS.contains(&canonical.to_lowercase().as_str()) {
        return None;
    }
    // A bare file name (`Cargo.toml`, `lib.rs`) is a path, not a symbol.
    if let Some((stem, ext)) = c.rsplit_once('.')
        && !stem.is_empty()
        && SOURCE_EXTENSIONS.contains(&ext.to_lowercase().as_str())
    {
        return None;
    }
    match canonical.rsplit_once("::") {
        Some((q, n)) if !n.is_empty() => Some((Some(q.to_owned()), n.to_owned())),
        _ => Some((None, canonical)),
    }
}
/// `(path, line, strong)`: strong paths have a known extension, an explicit `./`/`../` or a trailing
/// slash. Extension-less multi-segment guesses (`crates/foo`) are weak and only kept when they resolve.
fn path_like(c: &str) -> Option<(String, Option<String>, bool)> {
    let c = c.trim().trim_matches(['(', ')', ',', ';', '"', '\'']);
    if c.is_empty()
        || c.len() > 260
        || c.contains("://")
        || c.contains(char::is_whitespace)
        || c.starts_with(['-', '#'])
    {
        return None;
    }
    let (path, line) = match c.split_once('#') {
        Some((p, frag)) => (p, frag.strip_prefix('L').map(str::to_owned)),
        None => (c, None),
    };
    let (path, line) = match path.rsplit_once(':') {
        Some((p, l)) if !l.is_empty() && l.chars().all(|c| c.is_ascii_digit() || c == '-') => {
            (p, Some(l.to_owned()))
        }
        _ => (path, line),
    };
    let path = path.trim_end_matches('/');
    if path.is_empty()
        || path.contains(['*', '<', '>', '{', '}', '$', '|', '=', '?'])
        || path.starts_with(".git/")
        || path.starts_with('/')
        || path.contains('%')
    {
        return None;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    let known_ext = name.rsplit_once('.').is_some_and(|(stem, ext)| {
        !stem.is_empty() && SOURCE_EXTENSIONS.contains(&ext.to_lowercase().as_str())
    });
    let dir_like = path.contains('/') && !path.starts_with('/') && !name.is_empty();
    // Build output and dependency directories exist only after a build or install.
    let generated = matches!(
        path.split('/').next().unwrap_or(""),
        "target"
            | "dist"
            | "build"
            | "out"
            | "node_modules"
            | "vendor"
            | "coverage"
            | "tmp"
            | "venv"
            | ".venv"
            | "__pycache__"
    );
    if known_ext
        || (dir_like && c.ends_with('/'))
        || (path.starts_with("./") || path.starts_with("../"))
    {
        Some((path.to_owned(), line, !generated))
    } else if dir_like
        && path.split('/').all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        })
        && path.matches('/').count() >= 2
    {
        // Multi-segment repository-relative paths such as `crates/kortex-parse`.
        Some((path.to_owned(), line, false))
    } else {
        None
    }
}

struct Out<'a> {
    source: &'a str,
    repo: &'a str,
    references: usize,
    sections: usize,
    requirements: usize,
    limited: bool,
}
#[allow(clippy::too_many_arguments)]
fn push_ref(
    out: &mut Out<'_>,
    file: &mut Sink,
    seen: &mut std::collections::HashSet<(String, String, String, String)>,
    owner: &str,
    kind: &str,
    name: &str,
    qualifier: Option<String>,
    start: usize,
    end: usize,
) -> Result<()> {
    if out.references >= MAX_REFERENCES {
        out.limited = true;
        return Ok(());
    }
    let key = (
        owner.to_owned(),
        kind.to_owned(),
        qualifier.clone().unwrap_or_default(),
        name.to_owned(),
    );
    if !seen.insert(key) {
        return Ok(());
    }
    out.references += 1;
    file.reference(Reference {
        source_id: owner.into(),
        name: name.into(),
        qualifier,
        span: span_of(out.source, start, end),
        kind: kind.into(),
    })
}

/// Scan one line for references. `owner_kind` is `SPECIFIES` inside a requirement.
#[allow(clippy::too_many_arguments)]
fn scan_line(
    out: &mut Out<'_>,
    file: &mut Sink,
    seen: &mut std::collections::HashSet<(String, String, String, String)>,
    text: &str,
    base: usize,
    owner: &str,
    requirement: bool,
    lang: &str,
) -> Result<()> {
    if text.len() > MAX_LINE {
        return Ok(());
    }
    let doc_kind = if requirement {
        "SPECIFIES"
    } else {
        "DOCUMENTS"
    };
    let mention_kind = "MENTIONS";
    let bytes = text.as_bytes();
    let mut masked = vec![false; text.len()];
    // 1. Inline code spans: `x`, ``x``.
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let mut ticks = 1;
            while i + ticks < bytes.len() && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            let content_start = i + ticks;
            let closer = "`".repeat(ticks);
            if let Some(rel) = text[content_start..].find(&closer) {
                let content_end = content_start + rel;
                let content = &text[content_start..content_end];
                for m in &mut masked[i..content_end + ticks] {
                    *m = true;
                }
                let (cs, ce) = (base + content_start, base + content_end);
                emit_code(out, file, seen, content, cs, ce, owner, doc_kind)?;
                i = content_end + ticks;
                continue;
            }
            i += ticks;
        } else {
            i += 1;
        }
    }
    // 2. Markdown/AsciiDoc/RST links and reference definitions.
    let mut i = 0;
    while i < bytes.len() {
        if masked[i] {
            i += 1;
            continue;
        }
        if bytes[i] == b']' && bytes.get(i + 1) == Some(&b'(') && !masked[i + 1] {
            let start = i + 2;
            if let Some(rel) = text[start..].find(')') {
                let raw = text[start..start + rel].trim();
                let target = raw
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_matches(['<', '>']);
                emit_link(
                    out,
                    file,
                    seen,
                    target,
                    base + start,
                    base + start + rel,
                    owner,
                    lang,
                )?;
                for m in &mut masked[start..start + rel] {
                    *m = true;
                }
                i = start + rel;
                continue;
            }
        }
        i += 1;
    }
    for prefix in ["link:", "xref:"] {
        let mut from = 0;
        while let Some(p) = text[from..].find(prefix) {
            let at = from + p + prefix.len();
            if let Some(end) = text[at..].find('[') {
                let target = &text[at..at + end];
                if !target.contains(char::is_whitespace) {
                    emit_link(
                        out,
                        file,
                        seen,
                        target,
                        base + at,
                        base + at + end,
                        owner,
                        lang,
                    )?;
                    for m in &mut masked[at..at + end] {
                        *m = true;
                    }
                }
            }
            from = at;
        }
    }
    if lang == "rst" {
        // Sphinx roles: :py:func:`name`, :class:`Name`, :doc:`path`.
        let mut from = 0;
        while let Some(p) = text[from..].find(":`") {
            let role_start = text[..from + p]
                .rfind(|c: char| c.is_whitespace() || c == '(')
                .map_or(0, |x| x + 1);
            let role = text[role_start..from + p].trim_matches(':');
            let content_start = from + p + 2;
            let Some(end) = text[content_start..].find('`') else {
                break;
            };
            let mut content = &text[content_start..content_start + end];
            content = content.strip_prefix('~').unwrap_or(content);
            content = content
                .rsplit_once('<')
                .map_or(content, |(_, t)| t.trim_end_matches('>'));
            let kind = role.rsplit(':').next().unwrap_or(role);
            if matches!(
                kind,
                "func"
                    | "class"
                    | "meth"
                    | "attr"
                    | "mod"
                    | "data"
                    | "const"
                    | "exc"
                    | "obj"
                    | "type"
            ) {
                emit_code(
                    out,
                    file,
                    seen,
                    content,
                    base + content_start,
                    base + content_start + end,
                    owner,
                    doc_kind,
                )?;
            } else if matches!(kind, "doc" | "download") {
                emit_link(
                    out,
                    file,
                    seen,
                    content,
                    base + content_start,
                    base + content_start + end,
                    owner,
                    lang,
                )?;
            }
            for m in &mut masked[from + p..content_start + end + 1] {
                *m = true;
            }
            from = content_start + end + 1;
        }
    }
    // 3. Bare paths and prose identifiers in the unmasked remainder.
    let mut token_start: Option<usize> = None;
    let mut tokens: Vec<(usize, usize)> = vec![];
    for (idx, c) in text.char_indices() {
        let boundary = c.is_whitespace()
            || matches!(
                c,
                '<' | '>' | '"' | '\'' | '|' | '[' | ']' | '{' | '}' | ',' | ';' | '='
            );
        if boundary || masked[idx] {
            if let Some(s) = token_start.take() {
                tokens.push((s, idx));
            }
        } else if token_start.is_none() {
            token_start = Some(idx);
        }
    }
    if let Some(s) = token_start {
        tokens.push((s, text.len()));
    }
    for (s, e) in tokens {
        let raw = &text[s..e];
        let tok = raw.trim_matches(|c: char| {
            matches!(c, '.' | ':' | '(' | ')' | '*' | '!' | '?' | '“' | '”')
        });
        let trimmed = if raw.ends_with("()") {
            raw.trim_matches(|c: char| matches!(c, '.' | ':' | '*' | '!' | '?'))
        } else {
            tok
        };
        if trimmed.is_empty() || trimmed.contains("://") {
            continue;
        }
        let offset = s + raw.find(trimmed).unwrap_or(0);
        if trimmed.contains('/') {
            if let Some((path, line, strong)) = path_like(trimmed)
                && (path.contains('/') || path.starts_with('.'))
            {
                push_ref(
                    out,
                    file,
                    seen,
                    owner,
                    if strong { doc_kind } else { mention_kind },
                    &path,
                    line.map(|l| format!("L{l}")),
                    base + offset,
                    base + offset + trimmed.len(),
                )?;
            }
            continue;
        }
        if let Some((path, line, strong)) = path_like(trimmed)
            && trimmed.contains('.')
            && !trimmed.contains("::")
            && trimmed.matches('.').count() == 1
            && trimmed.chars().next().is_some_and(char::is_alphanumeric)
        {
            push_ref(
                out,
                file,
                seen,
                owner,
                if strong { doc_kind } else { mention_kind },
                &path,
                line.map(|l| format!("L{l}")),
                base + offset,
                base + offset + trimmed.len(),
            )?;
            continue;
        }
        if let Some((s_id, e_id)) = requirement_id(trimmed)
            && s_id == 0
            && e_id == trimmed.len()
        {
            push_ref(
                out,
                file,
                seen,
                owner,
                mention_kind,
                trimmed,
                Some("requirement".into()),
                base + offset,
                base + offset + trimmed.len(),
            )?;
            continue;
        }
        let call = trimmed.ends_with("()");
        let core = trimmed.trim_end_matches("()");
        let has_scope = core.contains("::");
        let snake = core.contains('_')
            && core.chars().any(|c| c.is_ascii_lowercase())
            && core
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == ':')
            && !core.starts_with('_')
            && core.len() >= 4;
        let screaming = core.contains('_')
            && core
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            && core.len() >= 5;
        let camel = {
            let humps = core
                .chars()
                .zip(core.chars().skip(1))
                .filter(|(a, b)| a.is_ascii_lowercase() && b.is_ascii_uppercase())
                .count();
            core.chars().next().is_some_and(char::is_alphabetic)
                && humps >= 1
                && core.chars().all(|c| c.is_alphanumeric() || c == ':')
                && core.len() >= 5
        };
        let pascal = core.chars().next().is_some_and(char::is_uppercase)
            && core.chars().filter(|c| c.is_uppercase()).count() >= 2
            && core.chars().any(char::is_lowercase)
            && core.chars().all(|c| c.is_alphanumeric() || c == ':')
            && core.len() >= 5;
        if (call || has_scope || snake || screaming || camel || pascal)
            && let Some((q, n)) = symbol_like(core)
        {
            push_ref(
                out,
                file,
                seen,
                owner,
                mention_kind,
                &n,
                q,
                base + offset,
                base + offset + core.len(),
            )?;
        }
    }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn emit_code(
    out: &mut Out<'_>,
    file: &mut Sink,
    seen: &mut std::collections::HashSet<(String, String, String, String)>,
    content: &str,
    start: usize,
    end: usize,
    owner: &str,
    kind: &str,
) -> Result<()> {
    let content = content.trim();
    if content.is_empty() {
        return Ok(());
    }
    if let Some((s, e)) = requirement_id(content)
        && s == 0
        && e == content.len()
    {
        return push_ref(
            out,
            file,
            seen,
            owner,
            kind,
            content,
            Some("requirement".into()),
            start,
            end,
        );
    }
    if let Some((path, line, strong)) = path_like(content) {
        return push_ref(
            out,
            file,
            seen,
            owner,
            if strong { kind } else { "MENTIONS" },
            &path,
            line.map(|l| format!("L{l}")),
            start,
            end,
        );
    }
    if let Some((q, n)) = symbol_like(content) {
        return push_ref(out, file, seen, owner, kind, &n, q, start, end);
    }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn emit_link(
    out: &mut Out<'_>,
    file: &mut Sink,
    seen: &mut std::collections::HashSet<(String, String, String, String)>,
    target: &str,
    start: usize,
    end: usize,
    owner: &str,
    lang: &str,
) -> Result<()> {
    let target = target.trim();
    if target.is_empty()
        || target.contains("://")
        || target.starts_with("mailto:")
        || target.starts_with("tel:")
        || target.starts_with("data:")
        || target.len() > 400
    {
        return Ok(());
    }
    let (path, fragment) = match target.split_once('#') {
        Some((p, f)) => (p, Some(f)),
        None => (target, None),
    };
    let path = path.split('?').next().unwrap_or(path);
    let _ = lang;
    let fragment = fragment.filter(|f| !f.is_empty()).map(str::to_owned);
    if path.is_empty() && fragment.is_none() {
        return Ok(());
    }
    push_ref(
        out,
        file,
        seen,
        owner,
        "LINKS_TO",
        path,
        fragment.map(|f| format!("#{f}")),
        start,
        end,
    )
}

pub(super) fn extract(source: &str, repo: &str, file: &mut Sink, file_id: &str) -> Result<()> {
    let lang = file.language.clone();
    let format = std::path::Path::new(&file.path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_lowercase)
        .unwrap_or_default();
    file.attribute(0, "provider", json!("kortex-docs-v1"))?;
    file.attribute(0, "format", json!(format))?;
    let ls = lines(source);
    let headings = detect_headings(source, &ls, &lang, &format);
    let pages = source.matches('\u{c}').count() + 1;
    if pages > 1 {
        file.attribute(0, "pages", json!(pages))?;
    }
    if let Some(h) = headings.first().filter(|h| h.level == 1) {
        file.attribute(0, "title", json!(h.title))?;
    }
    let mut out = Out {
        source,
        repo,
        references: 0,
        sections: 0,
        requirements: 0,
        limited: false,
    };
    // Section symbols, nested by level.
    let mut stack: Vec<(usize, String, String)> = Vec::new(); // level, id, qualified
    let mut section_ids: Vec<(usize, usize, String)> = Vec::new(); // start,end,id
    let mut qualified_of: std::collections::HashMap<String, String> = Default::default();
    let mut anchors: std::collections::HashMap<String, usize> = Default::default();
    for h in &headings {
        if out.sections >= MAX_SECTIONS {
            out.limited = true;
            break;
        }
        while stack.last().is_some_and(|(l, _, _)| *l >= h.level) {
            stack.pop();
        }
        let (owner, prefix) = stack
            .last()
            .map(|(_, i, q)| (i.clone(), q.clone()))
            .unwrap_or_else(|| (file_id.to_owned(), String::new()));
        let qualified = if prefix.is_empty() {
            h.title.clone()
        } else {
            format!("{prefix}::{}", h.title)
        };
        let ordinal = file
            .symbols
            .iter()
            .filter(|s| s.kind == "doc_section" && s.qualified_name == qualified)
            .count();
        let symbol_id = kortex_core::short_id(&[
            repo,
            &lang,
            &file.path,
            "doc_section",
            &qualified,
            &ordinal.to_string(),
        ]);
        let raw = &source[h.start..h.end.min(source.len())];
        let content_hash = hash(raw);
        let mut anchor = slug(&h.title);
        let n = anchors.entry(anchor.clone()).or_insert(0);
        if *n > 0 {
            anchor = format!("{anchor}-{n}");
        }
        *anchors.get_mut(&slug(&h.title)).unwrap() += 1;
        file.symbol(Symbol {
            symbol_revision_id: id(&[&symbol_id, &content_hash]),
            symbol_id: symbol_id.clone(),
            repo_id: repo.into(),
            kind: "doc_section".into(),
            language: lang.clone(),
            name: h.title.clone(),
            qualified_name: qualified.clone(),
            file_path: file.path.clone(),
            span: span_of(source, h.start, h.end.max(h.start)),
            signature: format!("{} {}", "#".repeat(h.level.min(6)), h.title).chars().take(512).collect(),
            visibility: "unknown".into(),
            attributes: json!({"level":h.level,"anchor":anchor,"page":h.page,"start_line":h.start_line,"name_start":h.name_start,"name_end":h.name_end,"source_snippet":raw.chars().take(512).collect::<String>()}),
            content_hash,
            doc_comment: None,
            owner_id: Some(owner),
        })?;
        out.sections += 1;
        stack.push((h.level, symbol_id.clone(), qualified.clone()));
        section_ids.push((h.start, h.end, symbol_id.clone()));
        qualified_of.insert(symbol_id, qualified);
    }
    // Content units: paragraphs, list items, table rows.
    let section_at = |at: usize| -> &str {
        section_ids
            .iter()
            .rev()
            .find(|(s, e, _)| *s <= at && at < *e)
            .map_or(file_id, |(_, _, id)| id.as_str())
    };
    let heading_lines: std::collections::HashSet<usize> = {
        let mut set = std::collections::HashSet::new();
        for h in &headings {
            let first = ls.iter().position(|l| l.start == h.start).unwrap_or(0);
            let last = ls
                .iter()
                .position(|l| l.start == h.body_start)
                .unwrap_or(first + 1);
            for k in first..last.max(first + 1) {
                set.insert(k);
            }
        }
        set
    };
    let mut seen = std::collections::HashSet::new();
    let mut fence: Option<&str> = None;
    let mut front_matter = lang == "markdown" && ls.first().is_some_and(|l| l.text.trim() == "---");
    let mut unit: Vec<usize> = Vec::new();
    let mut literal_block = false;
    let mut idx = 0usize;
    let flush = |unit: &mut Vec<usize>,
                 out: &mut Out<'_>,
                 file: &mut Sink,
                 seen: &mut std::collections::HashSet<(String, String, String, String)>|
     -> Result<()> {
        if unit.is_empty() {
            return Ok(());
        }
        let first = &ls[unit[0]];
        let joined: String = unit
            .iter()
            .map(|&k| ls[k].text.trim())
            .collect::<Vec<_>>()
            .join(" ");
        let owner_section = section_at(first.start).to_owned();
        let lead = leading_requirement_id(&joined);
        let level = normative(&joined);
        let is_requirement = (lead.is_some() || level.is_some())
            && out.requirements < MAX_REQUIREMENTS
            && joined.len() >= 12;
        let mut owner = owner_section.clone();
        if is_requirement {
            let end = ls[*unit.last().unwrap()].start + ls[*unit.last().unwrap()].text.len();
            let name: String = lead.clone().unwrap_or_else(|| {
                joined
                    .chars()
                    .take(80)
                    .collect::<String>()
                    .trim()
                    .to_owned()
            });
            let section_q = qualified_of
                .get(&owner_section)
                .cloned()
                .unwrap_or_default();
            let qualified = if section_q.is_empty() {
                name.clone()
            } else {
                format!("{section_q}::{name}")
            };
            let ordinal = file
                .symbols
                .iter()
                .filter(|s| s.kind == "doc_requirement" && s.qualified_name == qualified)
                .count();
            let symbol_id = kortex_core::short_id(&[
                out.repo,
                &file.language,
                &file.path,
                "doc_requirement",
                &qualified,
                &ordinal.to_string(),
            ]);
            let raw = &out.source[first.start..end];
            let content_hash = hash(raw);
            let text_attr: String = joined.chars().take(512).collect();
            file.symbol(Symbol {
                symbol_revision_id: id(&[&symbol_id, &content_hash]),
                symbol_id: symbol_id.clone(),
                repo_id: out.repo.into(),
                kind: "doc_requirement".into(),
                language: file.language.clone(),
                name: name.clone(),
                qualified_name: qualified,
                file_path: file.path.clone(),
                span: span_of(out.source, first.start, end),
                signature: text_attr.chars().take(256).collect(),
                visibility: "unknown".into(),
                attributes: json!({"requirement_id":lead,"normative":level.unwrap_or("defined"),"text":text_attr,"start_line":first.number}),
                content_hash,
                doc_comment: None,
                owner_id: Some(owner_section.clone()),
            })?;
            out.requirements += 1;
            owner = symbol_id;
        }
        for &k in unit.iter() {
            let l = &ls[k];
            scan_line(
                out,
                file,
                seen,
                l.text,
                l.start,
                &owner,
                is_requirement,
                &file.language.clone(),
            )?;
        }
        unit.clear();
        Ok(())
    };
    while idx < ls.len() {
        let l = &ls[idx];
        let t = l.text;
        if front_matter {
            if idx > 0 && matches!(t.trim(), "---" | "...") {
                front_matter = false;
            }
            idx += 1;
            continue;
        }
        if let Some(marker) = fence {
            if t.trim_start().starts_with(marker) {
                fence = None;
            }
            idx += 1;
            continue;
        }
        if heading_lines.contains(&idx) {
            flush(&mut unit, &mut out, file, &mut seen)?;
            literal_block = false;
            idx += 1;
            continue;
        }
        if lang != "rst"
            && let Some(marker) = fence_marker(t)
        {
            flush(&mut unit, &mut out, file, &mut seen)?;
            fence = Some(marker);
            idx += 1;
            continue;
        }
        if t.contains('\u{c}') {
            flush(&mut unit, &mut out, file, &mut seen)?;
        }
        if lang == "rst" {
            if literal_block {
                if t.trim().is_empty() || t.starts_with([' ', '\t']) {
                    idx += 1;
                    continue;
                }
                literal_block = false;
            }
            if t.trim_end().ends_with("::") {
                literal_block = true;
            }
        }
        if t.trim().is_empty() {
            flush(&mut unit, &mut out, file, &mut seen)?;
            idx += 1;
            continue;
        }
        let trimmed = t.trim_start();
        let starts_item = ["- ", "* ", "+ ", "| "]
            .iter()
            .any(|p| trimmed.starts_with(p))
            || trimmed.starts_with("|")
            || trimmed.split_once(['.', ')']).is_some_and(|(n, rest)| {
                !n.is_empty()
                    && n.len() <= 3
                    && n.chars().all(|c| c.is_ascii_digit())
                    && rest.starts_with(' ')
            });
        if starts_item {
            flush(&mut unit, &mut out, file, &mut seen)?;
        }
        unit.push(idx);
        if trimmed.starts_with('|') {
            // Each table row is its own unit.
            flush(&mut unit, &mut out, file, &mut seen)?;
        }
        idx += 1;
    }
    flush(&mut unit, &mut out, file, &mut seen)?;
    if out.limited {
        file.diagnostic(format!(
            "{}: documentation structure limit reached; remaining sections/references omitted",
            file.path
        ))?;
    }
    let _ = node_span;
    Ok(())
}
