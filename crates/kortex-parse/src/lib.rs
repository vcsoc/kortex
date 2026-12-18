//! Real Tree-sitter providers. Facts are immutable; resolution is a separate pass.
use kortex_core::{
    Error, Import, ParsedFile, Reference, RequestControl, Result, Span, Symbol, hash, id,
};
use serde_json as kortex_json;
use std::{
    borrow::Cow,
    time::{Duration, Instant},
};
use tree_sitter::{Language, Node, ParseOptions, Parser};
mod bounds;
mod broad;
mod config;
mod docs;
#[cfg(test)]
mod emission_tests;
mod extended;
mod godot;
#[cfg(test)]
mod grammar_repair_tests;
mod output;
mod p0;
mod semantic;
pub use bounds::{ParseLimits, parsed_file_bytes};
use output::Sink;
pub use output::{OutputLimits, check_output_limits};

pub trait LanguageProvider: Send + Sync {
    fn id(&self) -> &'static str;
    fn extensions(&self) -> &'static [&'static str];
    fn parse(&self, repo: &str, path: &str, source: &str) -> Result<ParsedFile>;
}
pub struct Provider {
    pub language: &'static str,
}
impl LanguageProvider for Provider {
    fn id(&self) -> &'static str {
        self.language
    }
    fn extensions(&self) -> &'static [&'static str] {
        match self.language {
            "rust" => &["rs"],
            "python" => &["py", "pyi"],
            "typescript" => &["ts", "tsx"],
            "javascript" => &["js", "jsx", "mjs", "cjs"],
            "go" => &["go"],
            "gdscript" => &["gd"],
            "godot" => &["tscn", "tres", "godot"],
            "java" => &["java"],
            "csharp" => &["cs"],
            "c" => &["c", "h"],
            "cpp" => &["cc", "cpp", "cxx", "hpp", "hh", "hxx"],
            "ruby" => &["rb", "rake", "gemspec"],
            "php" => &["php", "phtml"],
            "kotlin" => &["kt", "kts"],
            "swift" => &["swift"],
            "scala" => &["scala", "sc"],
            "lua" => &["lua"],
            "bash" => &["sh", "bash", "zsh"],
            "dart" => &["dart"],
            "zig" => &["zig"],
            "sql" => &["sql"],
            "json" => &["json"],
            "yaml" => &["yaml", "yml"],
            "toml" => &["toml"],
            "markdown" => &["md", "markdown", "mdx", "mkd"],
            "rst" => &["rst"],
            "asciidoc" => &["adoc", "asciidoc", "asc"],
            "text" => &["txt", "text"],
            "html" => &["html", "htm", "xhtml"],
            "document" => &[
                "pdf", "doc", "docx", "docm", "dotx", "odt", "ott", "odp", "ods", "pptx", "xlsx",
                "rtf", "epub",
            ],
            _ => &[],
        }
    }
    fn parse(&self, repo: &str, path: &str, source: &str) -> Result<ParsedFile> {
        parse(repo, path, self.language, source)
    }
}
pub fn span(n: Node<'_>) -> Span {
    let a = n.start_position();
    let b = n.end_position();
    Span {
        start_byte: n.start_byte(),
        end_byte: n.end_byte(),
        start_line: a.row + 1,
        start_col: a.column + 1,
        end_line: b.row + 1,
        end_col: b.column + 1,
    }
}
fn text<'a>(n: Node<'_>, s: &'a str) -> &'a str {
    &s[n.byte_range()]
}
fn grammar(lang: &str, path: &str) -> Result<Language> {
    Ok(match lang {
        "rust" => tree_sitter_rust::LANGUAGE.into(),
        "python" => tree_sitter_python::LANGUAGE.into(),
        "typescript" if path.ends_with(".tsx") => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        "gdscript" => tree_sitter_gdscript::LANGUAGE.into(),
        "java" => tree_sitter_java::LANGUAGE.into(),
        "csharp" => tree_sitter_c_sharp::LANGUAGE.into(),
        "c" => tree_sitter_c::LANGUAGE.into(),
        "cpp" => tree_sitter_cpp::LANGUAGE.into(),
        "ruby" => tree_sitter_ruby::LANGUAGE.into(),
        "php" => tree_sitter_php::LANGUAGE_PHP.into(),
        "kotlin" => tree_sitter_kotlin_ng::LANGUAGE.into(),
        "swift" => tree_sitter_swift::LANGUAGE.into(),
        "scala" => tree_sitter_scala::LANGUAGE.into(),
        "lua" => tree_sitter_lua::LANGUAGE.into(),
        "bash" => tree_sitter_bash::LANGUAGE.into(),
        "dart" => tree_sitter_dart::LANGUAGE.into(),
        "zig" => tree_sitter_zig::LANGUAGE.into(),
        "sql" => tree_sitter_sequel::LANGUAGE.into(),
        "json" => tree_sitter_json::LANGUAGE.into(),
        "yaml" => tree_sitter_yaml::LANGUAGE.into(),
        "toml" => tree_sitter_toml_ng::LANGUAGE.into(),
        _ => return Err(Error::new("UNSUPPORTED_LANGUAGE", lang, 7)),
    })
}
/// Trusted compatibility API. Production indexing uses `parse_bounded`.
pub fn parse(repo: &str, path: &str, lang: &str, source: &str) -> Result<ParsedFile> {
    parse_impl(repo, path, lang, source, None, None, None)
}
/// Admit AST shape before extraction. This is not a per-emission allocation bound;
/// the indexer separately admits aggregate facts before retaining worker results.
pub fn parse_bounded(
    repo: &str,
    path: &str,
    lang: &str,
    source: &str,
    limits: &ParseLimits,
) -> Result<ParsedFile> {
    parse_impl(repo, path, lang, source, Some(limits), None, None)
}
/// Admit both AST structure and incremental output, including post-emission metadata.
/// Resource refusal aborts the entire parse; this API never returns truncated facts.
pub fn parse_bounded_with_output_limits(
    repo: &str,
    path: &str,
    lang: &str,
    source: &str,
    limits: &ParseLimits,
    output_limits: &OutputLimits,
) -> Result<ParsedFile> {
    parse_impl(
        repo,
        path,
        lang,
        source,
        Some(limits),
        Some(output_limits),
        None,
    )
}
/// The same admission contract with cooperative native parsing/AST/emission cancellation.
pub fn parse_bounded_with_output_limits_and_control(
    repo: &str,
    path: &str,
    lang: &str,
    source: &str,
    limits: &ParseLimits,
    output_limits: &OutputLimits,
    control: &RequestControl,
) -> Result<ParsedFile> {
    parse_impl(
        repo,
        path,
        lang,
        source,
        Some(limits),
        Some(output_limits),
        Some(control),
    )
}
fn parse_impl(
    repo: &str,
    path: &str,
    lang: &str,
    source: &str,
    limits: Option<&ParseLimits>,
    output_limits: Option<&OutputLimits>,
    control: Option<&RequestControl>,
) -> Result<ParsedFile> {
    if let Some(control) = control {
        control.check()?;
    }
    if lang == "godot" {
        return godot::resource(repo, path, source, limits, output_limits, control);
    }
    if docs::supports(lang) {
        let mut file = file_node(None, repo, path, lang, source, output_limits, control)?;
        let file_id = file.symbols[0].symbol_id.clone();
        if limits.is_some_and(|l| source.len() > l.max_ast_nodes.saturating_mul(512)) {
            return Err(Error::new(
                "RESOURCE_LIMIT",
                "documentation text exceeds the parse admission limit",
                9,
            ));
        }
        docs::extract(source, repo, &mut file, &file_id)?;
        file.checkpoint()?;
        return Ok(file.finish());
    }
    let mut parser = Parser::new();
    parser
        .set_language(&grammar(lang, path)?)
        .map_err(|e| Error::new("GRAMMAR_ERROR", e.to_string(), 7))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut cancel = |_: &tree_sitter::ParseState| {
        Instant::now() > deadline || control.is_some_and(|c| c.check().is_err())
    };
    let bytes = source.as_bytes();
    let mut tree = parser
        .parse_with_options(
            &mut |offset, _| &bytes[offset..],
            None,
            Some(ParseOptions::new().progress_callback(&mut cancel)),
        )
        .ok_or_else(|| {
            control
                .and_then(|c| c.check().err())
                .unwrap_or_else(|| Error::new("PARSE_TIMEOUT", "parser exceeded five seconds", 9))
        })?;
    // The TypeScript grammar cannot read two ordinary things: an `import("module")` type inside type
    // arguments (`original<typeof import('./api')>()`, common in test mocks) and a variable called
    // `unique` (`i < unique.length`), and then misreads the rest of the statement. Parse a copy with
    // those spellings changed to others of the same length, so every position still matches the real
    // source (names are read from the real text); keep it only when it removes every syntax error.
    if matches!(lang, "typescript" | "javascript")
        && tree.root_node().has_error()
        && let Some(blanked) = repair_for_grammar(source, path.ends_with("x"))
    {
        let blanked_bytes = blanked.as_bytes();
        if let Some(retry) = parser.parse_with_options(
            &mut |offset, _| &blanked_bytes[offset..],
            None,
            Some(ParseOptions::new().progress_callback(&mut cancel)),
        ) && !retry.root_node().has_error()
        {
            tree = retry;
        }
    }
    if let Some(control) = control {
        control.check()?;
    }
    if let Some(limits) = limits {
        bounds::admit_with_control(tree.root_node(), limits, control)?;
    }
    let mut file = file_node(
        Some(tree.root_node()),
        repo,
        path,
        lang,
        source,
        output_limits,
        control,
    )?;
    let file_id = kortex_core::short_id(&[repo, lang, path, "file"]);
    if lang == "gdscript" {
        godot::script(tree.root_node(), source, &mut file, &file_id, "", 0)?;
    } else if config::supports(lang) {
        config::extract(tree.root_node(), source, repo, &mut file, &file_id)?;
    } else if extended::supports(lang) {
        extended::extract(tree.root_node(), source, repo, &mut file, &file_id)?;
    } else {
        walk(tree.root_node(), source, repo, &mut file, &file_id, "", 0)?;
        p0::finish(tree.root_node(), source, &mut file)?;
    }
    if limits.is_some()
        && file.diagnostics.iter().any(|d| {
            matches!(
                d.as_str(),
                "AST depth limit reached" | "binding expansion limit reached"
            )
        })
    {
        return Err(Error::new(
            "RESOURCE_LIMIT",
            "per-file extraction limit reached",
            9,
        ));
    }
    file.checkpoint()?;
    Ok(file.finish())
}
/// A copy of `source` with the spellings the TypeScript grammar cannot read changed to readable ones
/// of the same byte length: `import("module")` types in type arguments become `any`, and the
/// identifier `unique` (not the `unique symbol` type) becomes `uniquf`. `None` when nothing changed.
fn repair_for_grammar(source: &str, jsx: bool) -> Option<String> {
    let mut text = blank_import_types(source);
    let current = text.as_deref().unwrap_or(source);
    let bytes = current.as_bytes();
    let mut out: Option<Vec<u8>> = None;
    let mut from = 0;
    while let Some(at) = current[from..].find("unique") {
        let start = from + at;
        let end = start + 6;
        from = end;
        let word = |b: Option<&u8>| {
            b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$')
        };
        if (start > 0 && word(bytes.get(start - 1))) || word(bytes.get(end)) {
            continue;
        }
        if current[end..].trim_start().starts_with("symbol") {
            continue;
        }
        out.get_or_insert_with(|| bytes.to_vec())[end - 1] = b'f';
    }
    if let Some(out) = out {
        text = String::from_utf8(out).ok();
    }
    // JSX text containing a bare ampersand (`<h3>Tom & Jerry</h3>`) is valid JSX but the grammar reads
    // the `&` as an operator. Only a space-ampersand-space followed by a closing tag on the same line
    // is changed, so an expression such as `a & b` is left alone.
    if jsx {
        let current = text.as_deref().unwrap_or(source);
        let mut out: Option<Vec<u8>> = None;
        let mut from = 0;
        while let Some(at) = current[from..].find(" & ") {
            let amp = from + at + 1;
            from = amp + 1;
            let line_end = current[amp..].find('\n').map_or(current.len(), |n| amp + n);
            if current[amp..line_end].contains("</") {
                out.get_or_insert_with(|| current.as_bytes().to_vec())[amp] = b'a';
            }
        }
        if let Some(out) = out {
            text = String::from_utf8(out).ok();
        }
    }
    text
}

/// A copy of `source` in which every `import("module")` type written as a type argument is replaced
/// by `any` and spaces of the same byte length; `None` when there is nothing to replace.
fn blank_import_types(source: &str) -> Option<String> {
    let bytes = source.as_bytes();
    let mut out = bytes.to_vec();
    let mut changed = false;
    let mut from = 0;
    while let Some(at) = source[from..].find("import(") {
        let import = from + at;
        from = import + 7;
        // Optional `typeof ` before it, then the argument must follow `<` or `,` (a type argument).
        let mut start = import;
        let before = source[..import].trim_end();
        if let Some(rest) = before.strip_suffix("typeof")
            && !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$')
        {
            start = rest.len();
        }
        let lead = source[..start].trim_end();
        if !(lead.ends_with('<') || lead.ends_with(',')) {
            continue;
        }
        // The quoted module, then `)`.
        let mut at = import + 7;
        while bytes.get(at).is_some_and(|b| b.is_ascii_whitespace()) {
            at += 1;
        }
        let Some(&quote) = bytes.get(at).filter(|b| matches!(**b, b'\'' | b'"')) else {
            continue;
        };
        at += 1;
        while bytes.get(at).is_some_and(|b| *b != quote && *b != b'\n') {
            at += 1;
        }
        if bytes.get(at) != Some(&quote) {
            continue;
        }
        at += 1;
        while bytes.get(at).is_some_and(|b| b.is_ascii_whitespace()) {
            at += 1;
        }
        if bytes.get(at) != Some(&b')') {
            continue;
        }
        at += 1;
        // Optional member path: `.Name.Other`.
        while bytes.get(at) == Some(&b'.') {
            let mut end = at + 1;
            while bytes
                .get(end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'$')
            {
                end += 1;
            }
            if end == at + 1 {
                break;
            }
            at = end;
        }
        // Only a type argument position: the next significant character closes or continues the list.
        let tail = source[at..].trim_start();
        if !(tail.starts_with('>') || tail.starts_with(',')) {
            continue;
        }
        out[start..at].fill(b' ');
        out[start..start + 3].copy_from_slice(b"any");
        changed = true;
        from = at;
    }
    if changed {
        String::from_utf8(out).ok()
    } else {
        None
    }
}

/// Tree-sitter reports invisible zero-width tokens the grammar inserted (for example Kotlin's
/// automatic statement separators) as MISSING. They carry no source text, so facts stay complete.
fn syntax_error(root: Node<'_>, lang: &str) -> bool {
    if !root.has_error() {
        return false;
    }
    if lang != "kotlin" {
        return true;
    }
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.is_error() || (n.is_missing() && !n.kind().starts_with('_')) {
            return true;
        }
        let mut c = n.walk();
        stack.extend(n.children(&mut c).filter(|c| c.has_error()));
    }
    false
}
fn file_node<'a>(
    root: impl Into<Option<Node<'a>>>,
    repo: &str,
    path: &str,
    lang: &str,
    source: &str,
    limits: Option<&OutputLimits>,
    control: Option<&RequestControl>,
) -> Result<Sink> {
    let root = root.into();
    let mut file = Sink::new(
        ParsedFile {
            path: path.into(),
            language: lang.into(),
            content_hash: hash(source),
            size_bytes: source.len(),
            symbols: vec![],
            references: vec![],
            imports: vec![],
            import_scopes: vec![],
            import_spans: vec![],
            diagnostics: vec![],
        },
        limits,
        control,
    )?;
    if root.is_some_and(|n| syntax_error(n, lang)) {
        if lang == "sql" {
            // The grammar is generic SQL: PostgreSQL's `DO $$` blocks, policies and `USING x::type`
            // clauses are not read, while the tables, columns and indexes around them still are.
            file.diagnostic(format!(
                "{path}: SQL dialect syntax not fully read; tables, columns and indexes are still extracted"
            ))?;
        } else {
            file.diagnostic(format!("{path}: syntax errors; facts may be partial"))?;
        }
    }
    let file_id = kortex_core::short_id(&[repo, lang, path, "file"]);
    file.symbol(Symbol {
        symbol_id: file_id.clone(),
        symbol_revision_id: id(&[&file_id, &file.content_hash]),
        repo_id: repo.into(),
        kind: "file".into(),
        language: lang.into(),
        name: path.into(),
        qualified_name: path.into(),
        file_path: path.into(),
        span: root.map(span).unwrap_or_else(|| godot::whole(source)),
        signature: String::new(),
        visibility: "unknown".into(),
        attributes: kortex_json::json!({}),
        content_hash: file.content_hash.clone(),
        doc_comment: None,
        owner_id: None,
    })?;
    Ok(file)
}

fn declaration(n: Node<'_>) -> Option<&'static str> {
    Some(match n.kind() {
        "function_item"
        | "function_definition"
        | "function_declaration"
        | "generator_function_declaration" => "function",
        "method_definition"
        | "method_declaration"
        | "function_signature_item"
        | "method_signature"
        | "method_elem" => "method",
        "class_definition" | "class_declaration" => "class",
        "struct_item" => "struct",
        "enum_item" => "enum",
        "trait_item" => "trait",
        "interface_declaration" => "interface",
        "type_spec" => match n.child_by_field_name("type").map(|t| t.kind()) {
            Some("struct_type") => "struct",
            Some("interface_type") => "interface",
            _ => "type_alias",
        },
        "type_alias_declaration" | "type_item" => "type_alias",
        "mod_item" => "module",
        "const_item" | "static_item" => "constant",
        "assignment_expression"
            if n.child_by_field_name("right")
                .is_some_and(|v| matches!(v.kind(), "arrow_function" | "function_expression")) =>
        {
            "function"
        }
        "variable_declarator"
            if n.child_by_field_name("value")
                .is_some_and(|v| matches!(v.kind(), "arrow_function" | "function_expression")) =>
        {
            "function"
        }
        _ => return None,
    })
}
fn walk(
    n: Node<'_>,
    source: &str,
    repo: &str,
    file: &mut Sink,
    owner: &str,
    prefix: &str,
    depth: usize,
) -> Result<()> {
    file.checkpoint()?;
    if depth > 256 {
        if !file
            .diagnostics
            .iter()
            .any(|d| d == "AST depth limit reached")
        {
            file.extraction_limit("AST depth limit reached")?;
        }
        return Ok(());
    }
    let mut current = owner.to_owned();
    // Most AST nodes do not change qualification; retain the ancestor's borrow.
    let mut qualified = Cow::Borrowed(prefix);
    // impl blocks are scopes, not declarations; retain the receiver in qualified names.
    if n.kind() == "impl_item"
        && let Some(t) = n.child_by_field_name("type")
    {
        qualified = Cow::Owned(join(prefix, text(t, source)));
    }
    if file.language == "go"
        && n.kind() == "method_declaration"
        && let Some(receiver) = n.child_by_field_name("receiver")
    {
        let mut c = receiver.walk();
        if let Some(ty) = receiver
            .named_children(&mut c)
            .find_map(|p| p.child_by_field_name("type"))
        {
            qualified = Cow::Owned(join(prefix, text(ty, source).trim_start_matches('*')));
        }
    }
    if let Some(kind) = declaration(n)
        && let Some(name_node) = n.child_by_field_name("name").or_else(|| {
            if n.kind() != "assignment_expression" {
                return None;
            }
            let left = n.child_by_field_name("left")?;
            if !text(left, source).starts_with("exports.")
                && !text(left, source).starts_with("module.exports")
            {
                return None;
            }
            n.child_by_field_name("right")
                .and_then(|v| v.child_by_field_name("name"))
                .or_else(|| left.child_by_field_name("property"))
        })
    {
        let name = text(name_node, source);
        qualified = Cow::Owned(join(&qualified, name));
        let signature_end = n
            .child_by_field_name("body")
            .map(|b| b.start_byte())
            .unwrap_or(n.end_byte());
        let signature = source[n.start_byte()..signature_end]
            .chars()
            .take(2048)
            .collect::<String>();
        let ordinal = file
            .symbols
            .iter()
            .filter(|s| s.qualified_name == qualified.as_ref() && s.kind == kind)
            .count()
            .to_string();
        let symbol_id =
            kortex_core::short_id(&[repo, &file.language, &file.path, kind, &qualified, &ordinal]);
        let prev = n.prev_named_sibling();
        let doc = prev
            .filter(|p| p.kind().contains("comment"))
            .map(|p| text(p, source).chars().take(4096).collect());
        let test =
            name.starts_with("test_") || prev.is_some_and(|p| text(p, source).contains("#[test]"));
        let declaration_scope = semantic::declaration_scope(n, &file.language);
        file.symbol(Symbol {
            symbol_revision_id: id(&[&symbol_id, &hash(text(n, source))]),
            symbol_id: symbol_id.clone(),
            repo_id: repo.into(),
            kind: if test { "test" } else { kind }.into(),
            language: file.language.clone(),
            name: name.into(),
            qualified_name: qualified.to_string(),
            file_path: file.path.clone(),
            span: span(n),
            signature,
            visibility: semantic::visibility(n, source, &file.language, name).into(),
            attributes: kortex_json::json!({"syntax_error":n.has_error(), "exported": exported(n, source).0, "default_export": exported(n, source).1, "source_snippet": text(n,source).chars().take(512).collect::<String>(), "name_start": name_node.start_byte(), "name_end": name_node.end_byte(), "scope_start": declaration_scope.start_byte(), "scope_end": declaration_scope.end_byte()}),
            content_hash: hash(text(n, source)),
            doc_comment: doc,
            owner_id: Some(owner.into()),
        })?;
        current = symbol_id;
    }
    semantic::members(n, source, file, &current)?;
    match n.kind() {
        "package_clause" => {
            if let Some(package) = n.named_child(0)
                && let Some(i) = file.symbols.iter().position(|s| s.kind == "file")
            {
                file.attribute(i, "package", kortex_json::json!(text(package, source)))?;
            }
        }
        "use_declaration" => {
            if let Some(arg) = n.child_by_field_name("argument") {
                rust_use(arg, source, "", file, &current, span(n))?;
            }
        }
        "import_from_statement" => {
            let module = n
                .child_by_field_name("module_name")
                .map(|a| text(a, source))
                .unwrap_or("");
            let mut c = n.walk();
            for a in n.named_children(&mut c) {
                if n.child_by_field_name("module_name") == Some(a) {
                    continue;
                }
                let (original, local) = aliased(a, source);
                if !original.is_empty() {
                    file.import(
                        Import {
                            local,
                            module: module.into(),
                            imported: original,
                        },
                        current.clone(),
                        span(n),
                    )?;
                }
            }
        }
        "import_statement" if file.language == "python" => {
            let mut c = n.walk();
            for a in n.named_children(&mut c) {
                let (module, alias) = aliased(a, source);
                file.import(
                    Import {
                        local: alias,
                        module,
                        imported: "*".into(),
                    },
                    current.clone(),
                    span(n),
                )?;
            }
        }
        "import_statement" => {
            let module = n
                .child_by_field_name("source")
                .map(|a| unquote(text(a, source)))
                .unwrap_or_default();
            js_imports(n, source, &module, file, &current, span(n))?;
        }
        "import_spec" => {
            if let Some(p) = n.child_by_field_name("path") {
                let module = unquote(text(p, source));
                let local = n
                    .child_by_field_name("name")
                    .map(|a| text(a, source).to_owned())
                    .unwrap_or_else(|| module.rsplit('/').next().unwrap_or("").into());
                file.import(
                    Import {
                        local,
                        module,
                        imported: "*".into(),
                    },
                    current.clone(),
                    span(n),
                )?;
            }
        }
        "call_expression" | "call" => {
            if let Some(callee) = n.child_by_field_name("function") {
                let full = text(callee, source);
                if !full.contains(['(', ')', '[', ']', ' ', '\n']) {
                    let (qualifier, name) = split_name(full);
                    if file.language == "rust" && callee.kind() == "field_expression" {
                        semantic::unknown_receiver(file, &current, n.start_byte())?;
                    }
                    file.reference(Reference {
                        source_id: current.clone(),
                        name: name.into(),
                        qualifier: qualifier.map(str::to_owned),
                        span: span(n),
                        kind: "CALLS".into(),
                    })?;
                } else {
                    file.diagnostic(format!(
                        "{}:{}: dynamic callee unsupported",
                        file.path,
                        n.start_position().row + 1
                    ))?;
                }
            }
        }
        // Track local bindings so a same-name parameter/local never becomes a fabricated call edge.
        "parameter_declaration" if file.language == "go" => {
            let mut c = n.walk();
            for name in n.children_by_field_name("name", &mut c) {
                record_binding(name, source, file, &current)?;
            }
        }
        // `x => ...` (no parentheses) declares its parameter directly on the arrow function.
        "arrow_function" => {
            if let Some(binding) = n
                .child_by_field_name("parameter")
                .filter(|b| b.kind() == "identifier")
            {
                record_binding(binding, source, file, &current)?;
            }
        }
        "catch_clause" => {
            if let Some(binding) = n.child_by_field_name("parameter") {
                record_binding(binding, source, file, &current)?;
            }
        }
        "for_expression" => {
            if let Some(binding) = n.child_by_field_name("pattern") {
                record_binding(binding, source, file, &current)?;
            }
        }
        "parameter"
        | "typed_parameter"
        | "default_parameter"
        | "required_parameter"
        | "optional_parameter"
        | "parameter_declaration"
        | "let_declaration"
        | "variable_declarator" => {
            if declaration(n).is_none() {
                let binding = n
                    .child_by_field_name("pattern")
                    .or_else(|| n.child_by_field_name("name"))
                    .or_else(|| n.named_child(0).filter(|n| n.kind() == "identifier"));
                if let Some(b) = binding {
                    record_binding(b, source, file, &current)?;
                }
            }
        }
        "parameters" | "formal_parameters" | "closure_parameters" | "lambda_parameters" => {
            let mut c = n.walk();
            for b in n.named_children(&mut c) {
                if b.kind() == "identifier" {
                    record_binding(b, source, file, &current)?;
                }
            }
        }
        "short_var_declaration" | "for_statement" => {
            if let Some(left) = n.child_by_field_name("left") {
                record_binding(left, source, file, &current)?;
            }
        }
        "var_spec" => {
            let mut c = n.walk();
            for child in n.named_children(&mut c) {
                if child.kind() == "identifier" {
                    record_binding(child, source, file, &current)?;
                }
            }
        }
        "assignment_expression" => semantic::mutation(n, source, file, &current)?,
        "assignment" if file.language == "python" => {
            if let Some(b) = n.child_by_field_name("left") {
                record_binding(b, source, file, &current)?;
            }
        }
        _ => {}
    }
    semantic::reference(n, source, file, &current)?;
    let mut c = n.walk();
    for child in n.named_children(&mut c) {
        walk(child, source, repo, file, &current, &qualified, depth + 1)?;
    }
    Ok(())
}
fn exported(n: Node<'_>, source: &str) -> (bool, bool) {
    let mut p = n.parent();
    for _ in 0..3 {
        let Some(a) = p else {
            break;
        };
        if a.kind() == "export_statement" {
            return (true, text(a, source).starts_with("export default"));
        }
        if !matches!(a.kind(), "lexical_declaration" | "variable_declaration") {
            break;
        }
        p = a.parent();
    }
    (false, false)
}
fn record_binding(n: Node<'_>, source: &str, file: &mut Sink, owner: &str) -> Result<()> {
    semantic::binding(n, source, file, owner)
}
fn join(a: &str, b: &str) -> String {
    if a.is_empty() {
        b.into()
    } else {
        format!("{a}::{b}")
    }
}
fn split_name(s: &str) -> (Option<&str>, &str) {
    if let Some((a, b)) = s.rsplit_once("::") {
        (Some(a), b)
    } else if let Some((a, b)) = s.rsplit_once('.') {
        (Some(a), b)
    } else {
        (None, s)
    }
}
fn unquote(s: &str) -> String {
    s.trim_matches(['\'', '"', '`']).into()
}
fn aliased(n: Node<'_>, s: &str) -> (String, String) {
    let original = n
        .child_by_field_name("name")
        .map(|a| text(a, s))
        .unwrap_or_else(|| text(n, s));
    let local = n
        .child_by_field_name("alias")
        .map(|a| text(a, s))
        .unwrap_or(original);
    (original.into(), local.into())
}
fn rust_use(
    n: Node<'_>,
    s: &str,
    prefix: &str,
    file: &mut Sink,
    owner: &str,
    site: Span,
) -> Result<()> {
    match n.kind() {
        "scoped_use_list" => {
            let path = n
                .child_by_field_name("path")
                .map(|p| text(p, s))
                .unwrap_or("");
            let p = join(prefix, path);
            if let Some(list) = n.child_by_field_name("list") {
                rust_use(list, s, &p, file, owner, site)?;
            }
        }
        "use_list" => {
            let mut c = n.walk();
            for child in n.named_children(&mut c) {
                rust_use(child, s, prefix, file, owner, site.clone())?;
            }
        }
        "use_as_clause" => {
            let path = n
                .child_by_field_name("path")
                .map(|p| text(p, s))
                .unwrap_or("");
            let alias = n
                .child_by_field_name("alias")
                .map(|p| text(p, s))
                .unwrap_or("");
            let full = join(prefix, path);
            let (module, name) = split_name(&full);
            file.import(
                Import {
                    local: alias.into(),
                    module: module.unwrap_or("").into(),
                    imported: name.into(),
                },
                owner.into(),
                site,
            )?;
        }
        _ => {
            let full = join(prefix, text(n, s));
            let (module, name) = split_name(&full);
            file.import(
                Import {
                    local: name.into(),
                    module: module.unwrap_or("").into(),
                    imported: name.into(),
                },
                owner.into(),
                site,
            )?;
        }
    }
    Ok(())
}
fn js_imports(
    n: Node<'_>,
    s: &str,
    module: &str,
    file: &mut Sink,
    owner: &str,
    site: Span,
) -> Result<()> {
    match n.kind() {
        "import_specifier" => {
            let (original, local) = aliased(n, s);
            file.import(
                Import {
                    local,
                    module: module.into(),
                    imported: original,
                },
                owner.into(),
                site,
            )?;
            return Ok(());
        }
        "namespace_import" => {
            if let Some(a) = n.named_child(0) {
                file.import(
                    Import {
                        local: text(a, s).into(),
                        module: module.into(),
                        imported: "*".into(),
                    },
                    owner.into(),
                    site,
                )?;
            }
            return Ok(());
        }
        "import_clause" => {
            let mut c = n.walk();
            for a in n.named_children(&mut c) {
                if a.kind() == "identifier" {
                    file.import(
                        Import {
                            local: text(a, s).into(),
                            module: module.into(),
                            imported: "default".into(),
                        },
                        owner.into(),
                        site.clone(),
                    )?;
                } else {
                    js_imports(a, s, module, file, owner, site.clone())?;
                }
            }
            return Ok(());
        }
        _ => {}
    }
    let mut c = n.walk();
    for a in n.named_children(&mut c) {
        js_imports(a, s, module, file, owner, site.clone())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_grammars_extract_real_spans_and_calls() {
        for (path, lang, src) in [
            ("a.rs", "rust", "fn helper() {}\nfn entry() { helper(); }"),
            (
                "a.py",
                "python",
                "def helper():\n    pass\ndef entry():\n    helper()\n",
            ),
            (
                "a.ts",
                "typescript",
                "function helper(): void {}\nfunction entry() { helper(); }",
            ),
            (
                "a.js",
                "javascript",
                "function helper() {}\nfunction entry() { helper(); }",
            ),
            (
                "a.go",
                "go",
                "package app\nfunc helper() {}\nfunc entry() { helper() }",
            ),
        ] {
            let f = parse("r", path, lang, src).unwrap();
            assert!(f.diagnostics.is_empty(), "{lang}: {:?}", f.diagnostics);
            assert_eq!(
                f.symbols.iter().filter(|s| s.kind == "function").count(),
                2,
                "{lang}"
            );
            assert_eq!(f.references.len(), 1, "{lang}");
            assert_eq!(f.references[0].name, "helper");
            for s in f.symbols.iter().filter(|s| s.kind == "function") {
                assert!(src[s.span.start_byte..s.span.end_byte].contains(&s.name));
                assert!(s.span.start_line > 0);
            }
        }
    }
    #[test]
    fn imports_and_malformed_input() {
        for (lang, path, source) in [
            (
                "rust",
                "a.rs",
                "use crate::auth::check as verify; fn x() { verify(); }",
            ),
            (
                "python",
                "a.py",
                "from auth import check as verify\ndef x(): verify()",
            ),
            (
                "typescript",
                "a.ts",
                "import {check as verify} from './auth'; function x(){verify();}",
            ),
            (
                "go",
                "a.go",
                "package a\nimport auth \"app/auth\"\nfunc x(){auth.Check()}",
            ),
        ] {
            let f = parse("r", path, lang, source).unwrap();
            assert_eq!(f.imports.len(), 1, "{lang}: {:?}", f.imports);
            assert_eq!(f.import_spans.len(), f.imports.len());
            assert!(f.import_spans.iter().all(|s| s.start_line >= 1
                && s.start_col >= 1
                && !source[s.start_byte..s.end_byte].is_empty()));
        }
        let f = parse("r", "broken.rs", "rust", "fn broken( { ").unwrap();
        assert!(!f.diagnostics.is_empty());
        assert!(parse("r", "x", "unknown", "").is_err());
    }
}
