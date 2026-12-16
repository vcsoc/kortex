//! Table-driven extraction for Kotlin, Swift, Scala, Lua, Bash, Dart, Zig and SQL.
//!
//! Facts are syntactic: declarations, imports, direct calls, explicit inheritance and named
//! type/table uses. Nothing is executed, preprocessed or fetched, and no receiver types are guessed.
use super::extended::{add, canonical, import, reference};
use super::{Sink, span, text};
use kortex_core::Result;
use serde_json::json;
use tree_sitter::Node;

pub(super) fn supports(lang: &str) -> bool {
    matches!(
        lang,
        "kotlin" | "swift" | "scala" | "lua" | "bash" | "dart" | "zig" | "sql"
    )
}

/// One syntactic declaration. `kind: None` only opens a naming scope (Swift extensions).
struct Decl<'a> {
    kind: Option<&'static str>,
    name: Node<'a>,
    scope_name: Option<String>,
}
fn decl<'a>(n: Node<'a>, lang: &str, source: &str, in_type: bool) -> Option<Decl<'a>> {
    let named = |kind: &'static str, name: Node<'a>| {
        Some(Decl {
            kind: Some(kind),
            name,
            scope_name: None,
        })
    };
    let field = |n: Node<'a>, f: &str| n.child_by_field_name(f);
    let first = |n: Node<'a>, kinds: &[&str]| {
        let mut c = n.walk();
        n.named_children(&mut c).find(|k| kinds.contains(&k.kind()))
    };
    let anon = |n: Node<'a>, words: &[&str]| {
        let mut c = n.walk();
        n.children(&mut c)
            .find(|k| !k.is_named() && words.contains(&k.kind()))
            .map(|k| k.kind().to_owned())
    };
    let statics = |n: Node<'a>| {
        let head = &source[n.start_byte()..n.end_byte().min(n.start_byte() + 160)];
        let head = head.split(['(', '{', '=']).next().unwrap_or("");
        head.split_whitespace().any(|w| w == "static")
            || (lang == "swift" && head.split_whitespace().any(|w| w == "class"))
    };
    let member = |function: bool| match (function, in_type && !matches!(lang, "zig" | "lua")) {
        (true, true) if statics(n) => "function",
        (true, true) => "method",
        (true, false) => "function",
        (false, true) => "field",
        (false, false) => "variable",
    };
    match (lang, n.kind()) {
        ("kotlin", "class_declaration") => {
            let kind = if anon(n, &["interface"]).is_some() {
                "interface"
            } else if first(n, &["enum_class_body"]).is_some()
                || first(n, &["modifiers"]).is_some_and(|m| text(m, source).contains("enum"))
            {
                "enum"
            } else {
                "class"
            };
            named(
                kind,
                field(n, "name").or_else(|| first(n, &["identifier"]))?,
            )
        }
        ("kotlin", "object_declaration") => named(
            "class",
            field(n, "name").or_else(|| first(n, &["identifier"]))?,
        ),
        ("kotlin", "function_declaration") => named(
            member(true),
            field(n, "name").or_else(|| first(n, &["identifier"]))?,
        ),
        ("kotlin", "type_alias") => named(
            "type_alias",
            field(n, "type").or_else(|| first(n, &["identifier"]))?,
        ),
        ("kotlin", "property_declaration") => {
            let var = first(n, &["variable_declaration"])?;
            named(member(false), first(var, &["identifier"])?)
        }
        ("kotlin", "class_parameter" | "parameter") => {
            named("variable", first(n, &["identifier"])?)
        }
        ("swift", "class_declaration") => {
            let keyword = anon(n, &["struct", "class", "enum", "extension", "actor"])?;
            let name = field(n, "name")?;
            if keyword == "extension" {
                return Some(Decl {
                    kind: None,
                    name,
                    scope_name: Some(canonical(text(name, source))),
                });
            }
            named(
                match keyword.as_str() {
                    "struct" => "struct",
                    "enum" => "enum",
                    _ => "class",
                },
                name,
            )
        }
        ("swift", "protocol_declaration") => named("interface", field(n, "name")?),
        ("swift", "function_declaration" | "protocol_function_declaration") => {
            named(member(true), field(n, "name")?)
        }
        ("swift", "init_declaration") => {
            let mut c = n.walk();
            let init = n.children(&mut c).find(|k| k.kind() == "init")?;
            named("constructor", init)
        }
        ("swift", "typealias_declaration") => named("type_alias", field(n, "name")?),
        ("swift", "property_declaration") => {
            let pattern = field(n, "name")?;
            named(
                member(false),
                pattern
                    .child_by_field_name("bound_identifier")
                    .or_else(|| first(pattern, &["simple_identifier"]))?,
            )
        }
        ("swift", "parameter") => named("variable", field(n, "name")?),
        ("scala", "class_definition" | "object_definition") => named("class", field(n, "name")?),
        ("scala", "trait_definition") => named("interface", field(n, "name")?),
        ("scala", "enum_definition") => named("enum", field(n, "name")?),
        ("scala", "function_definition" | "function_declaration") => {
            named(member(true), field(n, "name")?)
        }
        ("scala", "val_definition" | "var_definition" | "val_declaration" | "var_declaration") => {
            let p = field(n, "pattern")?;
            (p.kind() == "identifier").then_some(())?;
            named(member(false), p)
        }
        ("scala", "type_definition") => named("type_alias", field(n, "name")?),
        ("scala", "class_parameter" | "parameter") => named("variable", field(n, "name")?),
        ("lua", "function_declaration") => {
            let name = field(n, "name")?;
            named("function", name)
        }
        ("lua", "variable_list")
            if n.parent()
                .is_some_and(|p| p.kind() == "assignment_statement")
                && n.parent()
                    .and_then(|p| p.parent())
                    .is_some_and(|p| p.kind() == "variable_declaration") =>
        {
            named("variable", first(n, &["identifier"])?)
        }
        ("lua", "identifier") if n.parent().is_some_and(|p| p.kind() == "parameters") => {
            named("variable", n)
        }
        ("bash", "function_definition") => named("function", field(n, "name")?),
        ("bash", "variable_assignment") => named("variable", field(n, "name")?),
        ("dart", "class_declaration") => named("class", field(n, "name")?),
        ("dart", "mixin_declaration") => named("interface", field(n, "name")?),
        ("dart", "enum_declaration") => named("enum", field(n, "name")?),
        ("dart", "extension_declaration") => named("class", field(n, "name")?),
        ("dart", "type_alias") => named("type_alias", first(n, &["type_identifier"])?),
        ("dart", "function_declaration" | "method_declaration") => {
            let signature = field(n, "signature")?;
            let function = if signature.kind() == "function_signature" {
                signature
            } else {
                first(signature, &["function_signature"])?
            };
            named(
                if n.kind() == "method_declaration" {
                    "method"
                } else {
                    member(true)
                },
                field(function, "name")?,
            )
        }
        ("dart", "function_signature") if n.parent().is_some_and(|p| p.kind() == "declaration") => {
            named("method", field(n, "name")?)
        }
        ("dart", "constructor_signature") => named("constructor", field(n, "name")?),
        ("dart", "initialized_identifier") => named(member(false), field(n, "name")?),
        ("dart", "formal_parameter") => {
            let inner = first(n, &["field_formal_parameter", "super_formal_parameter"]);
            named("variable", field(inner.unwrap_or(n), "name")?)
        }
        ("zig", "function_declaration") => named(member(true), field(n, "name")?),
        ("zig", "variable_declaration") => {
            let name = first(n, &["identifier"])?;
            let kind = match first(
                n,
                &[
                    "struct_declaration",
                    "enum_declaration",
                    "union_declaration",
                    "opaque_declaration",
                    "builtin_function",
                ],
            )
            .map(|k| k.kind())
            {
                Some("struct_declaration" | "opaque_declaration") => "struct",
                Some("enum_declaration") => "enum",
                Some("union_declaration") => "struct",
                Some("builtin_function") => return None,
                _ => "variable",
            };
            named(kind, name)
        }
        ("zig", "container_field") => named("field", field(n, "name")?),
        ("zig", "parameter") => named("variable", field(n, "name")?),
        ("sql", "create_table") => named("table", first(n, &["object_reference"])?),
        ("sql", "create_view" | "create_materialized_view") => {
            named("view", first(n, &["object_reference"])?)
        }
        ("sql", "create_function") => named("function", first(n, &["object_reference"])?),
        ("sql", "create_index") => named(
            "index",
            field(n, "column").or_else(|| first(n, &["identifier"]))?,
        ),
        ("sql", "column_definition") => named("column", field(n, "name")?),
        _ => None,
    }
}

fn leaf_name(n: Node<'_>, source: &str) -> String {
    let mut t = text(n, source).trim().to_owned();
    // Lua method/field access spells instance calls with ':'.
    t = t.replace(':', ".");
    t
}

pub(super) fn extract(
    root: Node<'_>,
    source: &str,
    repo: &str,
    file: &mut Sink,
    owner: &str,
) -> Result<()> {
    let mut namespace = String::new();
    let mut c = root.walk();
    for n in root.named_children(&mut c) {
        let package = match n.kind() {
            "package_header" | "package_clause" => Some(n),
            _ => None,
        };
        if let Some(n) = package {
            let mut k = n.walk();
            if let Some(name) = n.named_children(&mut k).find(|k| {
                matches!(
                    k.kind(),
                    "qualified_identifier" | "package_identifier" | "identifier"
                )
            }) {
                namespace = canonical(text(name, source));
            }
        }
    }
    file.attribute(0, "namespace", json!(namespace))?;
    file.attribute(
        0,
        "provider",
        json!(format!("tree-sitter-{}-v1", file.language)),
    )?;
    if file.language == "sql" {
        file.diagnostic(format!(
            "{}: SQL dialect-specific syntax and dynamic SQL are not evaluated; objects are static declarations",
            file.path
        ))?;
    }
    if file.language == "bash" {
        file.diagnostic(format!(
            "{}: shell expansion, PATH lookup and sourced-file evaluation are not executed; only literal source/command names are linked",
            file.path
        ))?;
    }
    visit(root, source, repo, file, owner, &namespace, 0, false)
}

const PRIMITIVES: &[&str] = &[
    "Int",
    "Long",
    "Short",
    "Byte",
    "Char",
    "Float",
    "Double",
    "Boolean",
    "Bool",
    "String",
    "Unit",
    "Any",
    "Nothing",
    "Void",
    "Never",
    "Number",
    "Object",
    "int",
    "double",
    "bool",
    "num",
    "dynamic",
    "void",
    "String?",
    "Array",
    "List",
    "Map",
    "Set",
    "Option",
    "Seq",
    "Self",
    "Optional",
    "UInt",
    "Int8",
    "Int16",
    "Int32",
    "Int64",
    "Character",
    "Date",
    "Data",
    "Error",
    "Future",
    "Iterable",
];
const SHELL_BUILTINS: &[&str] = &[
    "echo", "cd", "ls", "cat", "grep", "sed", "awk", "test", "[", "[[", "export", "set", "unset",
    "exit", "return", "printf", "read", "shift", "trap", "eval", "exec", "local", "declare",
    "readonly", "true", "false", "mkdir", "rm", "cp", "mv", "ln", "chmod", "chown", "find",
    "xargs", "sort", "uniq", "head", "tail", "wc", "tr", "cut", "tee", "touch", "pwd", "env",
    "sleep", "kill", "wait", "which", "command", "type", "alias", "git", "curl", "wget", "tar",
    "make", "cargo", "npm", "node", "python", "python3", "pip", "docker", "sudo", "ssh", "scp",
    "if", "then", "else", "fi", "for", "do", "done", "while", "case", "esac", "in", "unzip",
    "gzip", "basename", "dirname", "date", "diff", "mktemp", "realpath", "source", ".", ":",
];

#[allow(clippy::too_many_arguments)]
fn visit(
    n: Node<'_>,
    source: &str,
    repo: &str,
    file: &mut Sink,
    owner: &str,
    prefix: &str,
    depth: usize,
    in_type: bool,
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
    let lang = file.language.clone();
    let mut current = owner.to_owned();
    let mut qualified = prefix.to_owned();
    let mut inside_type = in_type;
    let mut opened_type = false;
    let mut name_span: Option<(usize, usize)> = None;
    if let Some(d) = decl(n, &lang, source, in_type) {
        match d.kind {
            Some(kind) => {
                // Parameters are added only once.
                if !file.symbols.iter().any(|s| {
                    s.attributes["name_start"].as_u64() == Some(d.name.start_byte() as u64)
                }) {
                    current = add(n, d.name, kind, source, repo, file, owner, prefix, false)?;
                    qualified = file.symbols.last().unwrap().qualified_name.clone();
                    name_span = Some((d.name.start_byte(), d.name.end_byte()));
                    opened_type =
                        matches!(kind, "class" | "struct" | "enum" | "interface" | "trait");
                    if kind == "variable" && n.kind().contains("parameter") {
                        // add() records parameters through the node kind; nothing else to do.
                    }
                }
            }
            None => {
                if let Some(scope) = d.scope_name {
                    qualified = if prefix.is_empty() {
                        scope
                    } else {
                        format!("{prefix}::{scope}")
                    };
                    opened_type = true;
                }
            }
        }
    }
    let object_scope = matches!(
        (lang.as_str(), n.kind()),
        ("kotlin", "object_declaration" | "companion_object") | ("scala", "object_definition")
    );
    if object_scope {
        // Object/companion members are reached through the type name, like static members.
        inside_type = false;
    } else if opened_type {
        inside_type = true;
    } else if matches!(
        n.kind(),
        "function_declaration"
            | "function_definition"
            | "method_declaration"
            | "init_declaration"
            | "function_body"
            | "block"
    ) && lang != "lua"
    {
        // Declarations inside bodies are locals, not members.
        inside_type = false;
    }
    // Reference/import extraction.
    match (lang.as_str(), n.kind()) {
        ("kotlin", "import") => {
            let name = {
                let mut c = n.walk();
                n.named_children(&mut c)
                    .find(|k| k.kind() == "qualified_identifier" || k.kind() == "identifier")
            };
            if let Some(name) = name {
                let module = canonical(text(name, source));
                let alias = {
                    let mut c = n.walk();
                    n.named_children(&mut c)
                        .filter(|k| k.kind() == "identifier" && *k != name)
                        .last()
                        .map(|k| text(k, source).to_owned())
                };
                let wildcard = text(n, source).trim_end().ends_with('*');
                let local = alias.unwrap_or_else(|| {
                    if wildcard {
                        String::new()
                    } else {
                        module.rsplit("::").next().unwrap_or("").to_owned()
                    }
                });
                import(file, n, owner, local, module, "*")?;
            }
            return Ok(());
        }
        ("scala", "import_declaration") => {
            let mut c = n.walk();
            let parts: Vec<_> = n
                .children_by_field_name("path", &mut c)
                .map(|k| text(k, source).to_owned())
                .collect();
            let module = parts.join("::");
            let mut k = n.walk();
            let selectors = n
                .named_children(&mut k)
                .find(|k| k.kind() == "namespace_selectors" || k.kind() == "namespace_wildcard");
            if let Some(sel) = selectors.filter(|s| s.kind() == "namespace_selectors") {
                let mut s = sel.walk();
                for item in sel.named_children(&mut s) {
                    let (imported, local) = match item.kind() {
                        "arrow_renamed_identifier" => (
                            item.child_by_field_name("name"),
                            item.child_by_field_name("alias"),
                        ),
                        _ => (Some(item), Some(item)),
                    };
                    if let (Some(imported), Some(local)) = (imported, local) {
                        import(
                            file,
                            n,
                            owner,
                            text(local, source).to_owned(),
                            format!("{module}::{}", text(imported, source)),
                            "*",
                        )?;
                    }
                }
            } else if selectors.is_some() || text(n, source).trim_end().ends_with(['_', '*']) {
                import(file, n, owner, String::new(), module, "*")?;
            } else if !module.is_empty() {
                let local = module.rsplit("::").next().unwrap_or("").to_owned();
                import(file, n, owner, local, module, "*")?;
            }
            return Ok(());
        }
        ("swift", "import_declaration") => {
            // Module imports are external frameworks; same-module symbols are globally visible.
            return Ok(());
        }
        ("lua", "function_call") => {
            if let Some(name) = n.child_by_field_name("name") {
                let callee = leaf_name(name, source);
                if callee == "require"
                    && let Some(arg) = n
                        .child_by_field_name("arguments")
                        .and_then(|a| a.named_child(0))
                        .filter(|a| a.kind() == "string")
                {
                    let module = super::unquote(text(arg, source));
                    import(file, n, owner, String::new(), module, "*")?;
                } else if matches!(callee.as_str(), "dofile" | "loadfile") {
                    // Literal path loaders only.
                    if let Some(arg) = n
                        .child_by_field_name("arguments")
                        .and_then(|a| a.named_child(0))
                        .filter(|a| a.kind() == "string")
                    {
                        import(
                            file,
                            n,
                            owner,
                            String::new(),
                            super::unquote(text(arg, source)),
                            "*",
                        )?;
                    }
                } else if !matches!(name.kind(), "bracket_index_expression") {
                    reference(file, n, &current, &callee, "CALLS")?;
                }
            }
        }
        ("bash", "command") => {
            if let Some(name) = n
                .child_by_field_name("name")
                .map(|k| text(k, source).to_owned())
            {
                if matches!(name.as_str(), "source" | ".") {
                    let arg = {
                        let mut c = n.walk();
                        n.children_by_field_name("argument", &mut c).next()
                    };
                    if let Some(arg) = arg.filter(|a| a.kind() == "word") {
                        import(file, n, owner, String::new(), text(arg, source).into(), "*")?;
                    } else {
                        file.diagnostic(format!(
                            "{}:{}: dynamic source path unresolved",
                            file.path,
                            n.start_position().row + 1
                        ))?;
                    }
                } else if name.starts_with("./") || name.starts_with("../") {
                    import(file, n, owner, String::new(), name, "*")?;
                } else if !SHELL_BUILTINS.contains(&name.as_str())
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
                {
                    reference(file, n, &current, &name, "CALLS")?;
                }
            }
        }
        ("dart", "import_specification") => {
            if let Some(uri) = n.child_by_field_name("uri") {
                let module = super::unquote(text(uri, source));
                let local = n
                    .child_by_field_name("alias")
                    .map(|k| text(k, source).to_owned())
                    .unwrap_or_default();
                import(file, n, owner, local, module, "*")?;
            }
            return Ok(());
        }
        ("zig", "variable_declaration") => {
            let mut c = n.walk();
            let builtin = n
                .named_children(&mut c)
                .find(|k| k.kind() == "builtin_function");
            if let Some(b) = builtin {
                let is_import = b
                    .named_child(0)
                    .is_some_and(|k| text(k, source) == "@import");
                let module = b
                    .named_child(1)
                    .and_then(|a| a.named_child(0))
                    .filter(|a| a.kind() == "string")
                    .map(|a| super::unquote(text(a, source)));
                let local = n
                    .named_child(0)
                    .map(|k| text(k, source).to_owned())
                    .unwrap_or_default();
                if let (true, Some(module)) = (is_import, module) {
                    import(file, n, owner, local, module, "*")?;
                }
                return Ok(());
            }
        }
        ("kotlin" | "swift", "call_expression") => {
            if let Some(callee) = n.named_child(0) {
                reference(file, n, &current, &leaf_name(callee, source), "CALLS")?;
            }
        }
        ("scala" | "dart" | "zig", "call_expression") => {
            if let Some(callee) = n.child_by_field_name("function") {
                reference(file, n, &current, &leaf_name(callee, source), "CALLS")?;
            }
        }
        _ => {}
    }
    // Inheritance and conformance clauses.
    let inherit = match (lang.as_str(), n.kind()) {
        ("kotlin", "delegation_specifier") => Some("INHERITS"),
        ("swift", "inheritance_specifier") => Some("INHERITS"),
        ("scala", "extends_clause") => Some("INHERITS"),
        ("dart", "superclass") => Some("INHERITS"),
        ("dart", "interfaces" | "mixins") => Some("IMPLEMENTS"),
        _ => None,
    };
    if let Some(kind) = inherit {
        let mut pending = vec![n];
        while let Some(t) = pending.pop() {
            file.checkpoint()?;
            if matches!(
                t.kind(),
                "user_type"
                    | "type_identifier"
                    | "scoped_type_identifier"
                    | "stable_type_identifier"
            ) {
                reference(file, t, &current, text(t, source), kind)?;
                continue;
            }
            if matches!(t.kind(), "value_arguments" | "arguments") {
                continue;
            }
            let mut k = t.walk();
            for child in t.named_children(&mut k) {
                pending.push(child);
            }
        }
        // Clause contents are fully handled; remaining children contain no declarations.
        return Ok(());
    }
    // Explicit named types; language primitives are never repository symbols.
    if matches!(
        (lang.as_str(), n.kind()),
        ("kotlin" | "swift", "user_type") | ("scala" | "dart", "type_identifier")
    ) && !in_import_like(n)
        && !PRIMITIVES.contains(&text(n, source).trim_end_matches('?'))
        && !file
            .symbols
            .iter()
            .any(|s| s.attributes["name_start"].as_u64() == Some(n.start_byte() as u64))
    {
        reference(file, n, &current, text(n, source), "USES_TYPE")?;
    }
    // SQL relations.
    if lang == "sql" && n.kind() == "object_reference" {
        let is_name = name_span == Some((n.start_byte(), n.end_byte()))
            || file
                .symbols
                .iter()
                .any(|s| s.attributes["name_start"].as_u64() == Some(n.start_byte() as u64));
        let parent = n.parent().map(|p| p.kind()).unwrap_or("");
        // Column qualifiers (`u.name`) are aliases, not relations.
        if !is_name && parent != "field" && parent != "term" {
            let kind = if parent == "relation" {
                "READS"
            } else if sql_write(n) {
                "WRITES"
            } else {
                "REFERENCES"
            };
            reference(file, n, &current, text(n, source), kind)?;
        }
    }
    if n.kind() == "type_parameter" || n.kind() == "type_parameters" {
        // Generic parameters shadow same-named types for resolution.
        if let Some(i) = file.symbols.iter().position(|s| s.symbol_id == current) {
            let mut c = n.walk();
            for p in n.named_children(&mut c) {
                if let Some(name) = p.child_by_field_name("name").or_else(|| p.named_child(0))
                    && p.kind().contains("type_parameter")
                {
                    file.append_attribute(i, "type_bindings", json!(text(name, source)))?;
                }
            }
        }
    }
    let _ = span;
    let mut c = n.walk();
    for child in n.named_children(&mut c) {
        visit(
            child,
            source,
            repo,
            file,
            &current,
            &qualified,
            depth + 1,
            inside_type,
        )?;
    }
    Ok(())
}
fn in_import_like(n: Node<'_>) -> bool {
    let mut p = n.parent();
    while let Some(a) = p {
        if matches!(
            a.kind(),
            "import" | "import_declaration" | "package_header" | "package_clause"
        ) {
            return true;
        }
        p = a.parent();
    }
    false
}
fn sql_write(n: Node<'_>) -> bool {
    let mut p = n.parent();
    while let Some(a) = p {
        match a.kind() {
            "insert" | "update" | "delete" | "truncate" | "merge" => return true,
            "statement" | "program" => return false,
            _ => {}
        }
        p = a.parent();
    }
    false
}
