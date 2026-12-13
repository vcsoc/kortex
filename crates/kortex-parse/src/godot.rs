//! Static Godot 4 facts. Never open resource paths or evaluate expressions.
use super::*;
use std::collections::HashMap;

pub(super) fn whole(source: &str) -> Span {
    Span {
        start_byte: 0,
        start_line: 1,
        start_col: 1,
        end_byte: source.len(),
        end_line: source.bytes().filter(|b| *b == b'\n').count() + 1,
        end_col: source.rsplit('\n').next().unwrap_or_default().len() + 1,
    }
}

fn declare(
    file: &mut Sink,
    owner: &str,
    kind: &str,
    name: &str,
    qualified: String,
    at: Span,
    raw: &str,
) -> Result<String> {
    let repo = &file.symbols[0].repo_id;
    let ordinal = file
        .symbols
        .iter()
        .filter(|s| s.kind == kind && s.qualified_name == qualified)
        .count();
    let key = id(&[
        repo,
        &file.language,
        &file.path,
        kind,
        &qualified,
        &ordinal.to_string(),
    ]);
    let content_hash = hash(raw);
    file.symbol(Symbol {
        symbol_id:key.clone(),
        symbol_revision_id:id(&[&key,&content_hash]),
        repo_id:repo.clone(),kind:kind.into(),language:file.language.clone(),
        name:name.into(),qualified_name:qualified,file_path:file.path.clone(),span:at,
        signature:raw.lines().next().unwrap_or_default().chars().take(512).collect(),
        visibility:"unknown".into(),
        attributes:kortex_json::json!({"source_snippet":raw.chars().take(512).collect::<String>()}),
        content_hash,doc_comment:None,owner_id:Some(owner.into()),
    })?;
    Ok(key)
}
fn reference(
    file: &mut Sink,
    owner: &str,
    kind: &str,
    name: &str,
    receiver: Option<&str>,
    at: Span,
) -> Result<()> {
    file.reference(Reference {
        source_id: owner.into(),
        name: name.into(),
        qualifier: receiver.map(str::to_owned),
        span: at,
        kind: kind.into(),
    })
}
fn literal(s: &str) -> Option<&str> {
    let quote = s.chars().next()?;
    if !matches!(quote, '\'' | '"') {
        return None;
    }
    s.strip_prefix(quote)?
        .strip_suffix(quote)
        .filter(|v| !v.contains([quote, '\\']))
}

pub(super) fn script(
    n: Node<'_>,
    s: &str,
    file: &mut Sink,
    owner: &str,
    prefix: &str,
    depth: usize,
) -> Result<()> {
    file.checkpoint()?;
    if depth > 192 {
        return file.extraction_limit("AST depth limit reached");
    }
    let kind = match n.kind() {
        "function_definition" => Some("function"),
        "constructor_definition" => Some("constructor"),
        "signal_statement" => Some("signal"),
        "class_name_statement" | "class_definition" => Some("class"),
        "enum_definition" => Some("enum"),
        "const_statement" => Some("constant"),
        "variable_statement" | "export_variable_statement" | "onready_variable_statement"
            if n.parent()
                .is_some_and(|p| matches!(p.kind(), "source" | "class_body")) =>
        {
            Some("variable")
        }
        _ => None,
    };
    let mut current = owner.to_owned();
    let mut scope = prefix.to_owned();
    if let Some(kind) = kind
        && let Some(name) = n
            .child_by_field_name("name")
            .map(|v| text(v, s))
            .or_else(|| (kind == "constructor").then_some("_init"))
    {
        scope = join(prefix, name);
        current = declare(file, owner, kind, name, scope.clone(), span(n), text(n, s))?;
        if n.kind() == "class_name_statement" {
            file.attribute(
                file.symbols.len() - 1,
                "global_class",
                kortex_json::json!(true),
            )?;
        }
    }
    match n.kind() {
        "extends_statement" => {
            if let Some(base) = n.named_child(0) {
                let raw = text(base, s);
                reference(
                    file,
                    owner,
                    "INHERITS",
                    literal(raw).unwrap_or(raw),
                    None,
                    span(base),
                )?;
            }
        }
        "type" if n.parent().is_some_and(|p| p.kind() != "extends_statement") => {
            reference(file, owner, "USES_TYPE", text(n, s), None, span(n))?
        }
        "call" | "attribute_call" => call(n, s, file, owner)?,
        _ => {}
    }
    for child in n.named_children(&mut n.walk()) {
        script(child, s, file, &current, &scope, depth + 1)?;
    }
    Ok(())
}
fn call(n: Node<'_>, s: &str, file: &mut Sink, owner: &str) -> Result<()> {
    let Some(target) = n.named_child(0) else {
        return Ok(());
    };
    let name = text(target, s);
    let arg = n
        .child_by_field_name("arguments")
        .and_then(|a| a.named_child(0));
    let receiver = if n.kind() == "attribute_call" {
        n.parent()
            .and_then(|p| {
                s[p.start_byte()..n.start_byte()]
                    .trim_end()
                    .strip_suffix('.')
            })
            .map(str::trim)
    } else {
        None
    };
    match (receiver, name) {
        (None, "load" | "preload") => {
            if let Some(a) = arg
                && let Some(path) = literal(text(a, s))
            {
                reference(file, owner, "IMPORTS", path, None, span(a))?;
            }
        }
        (None | Some("self"), "emit_signal" | "connect") => {
            if let Some(a) = arg
                && let Some(signal) = literal(text(a, s).trim_start_matches('&'))
            {
                reference(file, owner, "REFERENCES", signal, None, span(a))?;
            }
        }
        (Some(signal), "emit" | "connect" | "disconnect") => {
            let (object, signal) = signal
                .rsplit_once('.')
                .map_or((None, signal), |(o, n)| (Some(o), n));
            reference(file, owner, "REFERENCES", signal, object, span(n))?;
            if name != "emit"
                && let Some(a) = arg
                && a.kind() == "identifier"
            {
                reference(file, owner, "REFERENCES", text(a, s), None, span(a))?;
            }
        }
        _ => reference(file, owner, "CALLS", name, receiver, span(n))?,
    }
    Ok(())
}

// Read complete quoted attributes, not key-like fragments inside a node name.
fn attr<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = line.split_once(char::is_whitespace)?.1;
    while let Some((k, tail)) = rest.trim_start().split_once('=') {
        if let Some(tail) = tail.strip_prefix('"') {
            let (value, next) = tail.split_once('"')?;
            if value.contains('\\') {
                return None;
            }
            if k == key {
                return Some(value);
            }
            rest = next;
        } else {
            rest = tail.split_once(char::is_whitespace)?.1;
        }
    }
    None
}

pub(super) fn resource(
    repo: &str,
    path: &str,
    s: &str,
    limits: Option<&ParseLimits>,
    out: Option<&OutputLimits>,
    control: Option<&RequestControl>,
) -> Result<ParsedFile> {
    let mut file = file_node(None, repo, path, "godot", s, out, control)?;
    let root = file.symbols[0].symbol_id.clone();
    let mut external = HashMap::new();
    let mut scripts: HashMap<String, &str> = HashMap::new();
    let mut section = "";
    let mut node = String::new();
    let mut owner = root.clone();
    let mut offset = 0;
    for (i, raw) in s.split_inclusive('\n').enumerate() {
        file.checkpoint()?;
        if limits.is_some_and(|l| i >= l.max_ast_nodes) {
            return Err(Error::new(
                "RESOURCE_LIMIT",
                "Godot record limit reached",
                9,
            ));
        }
        let line = raw.trim();
        let indent = raw.len() - raw.trim_start().len();
        let at = Span {
            start_byte: offset + indent,
            end_byte: offset + indent + line.len(),
            start_line: i + 1,
            end_line: i + 1,
            start_col: indent + 1,
            end_col: indent + line.len() + 1,
        };
        offset += raw.len();
        if line.starts_with('[') {
            owner = root.clone();
            if !line.ends_with(']') {
                file.diagnostic(format!("{path}:{}: malformed Godot header", i + 1))?;
                section = "";
                continue;
            }
            section = line[1..line.len() - 1]
                .split_whitespace()
                .next()
                .unwrap_or_default();
            match section {
                "ext_resource" => {
                    if let Some(p) = attr(line, "path") {
                        if let Some(id) = attr(line, "id") {
                            external.insert(id, p);
                        }
                        reference(&mut file, &root, "IMPORTS", p, None, at)?;
                    }
                }
                "node" => {
                    if let Some(name) = attr(line, "name") {
                        node = match attr(line, "parent") {
                            None => ".".into(),
                            Some(".") => name.into(),
                            Some(parent) => format!("{parent}/{name}"),
                        };
                        owner = declare(
                            &mut file,
                            &root,
                            "node",
                            name,
                            if node == "." {
                                name.into()
                            } else {
                                format!("./{node}")
                            },
                            at,
                            line,
                        )?;
                    }
                }
                "sub_resource" => {
                    if let Some(id) = attr(line, "id") {
                        owner = declare(&mut file, &root, "resource", id, id.into(), at, line)?;
                    }
                }
                "connection" => {
                    for (endpoint, key) in [("from", "signal"), ("to", "method")] {
                        if let Some(script) = attr(line, endpoint).and_then(|v| scripts.get(v))
                            && let Some(name) = attr(line, key)
                        {
                            reference(
                                &mut file,
                                &root,
                                "REFERENCES",
                                name,
                                Some(script),
                                at.clone(),
                            )?;
                        }
                    }
                }
                _ => {}
            }
        } else if let Some((key, value)) = line.split_once('=')
            && !line.starts_with([';', '#'])
        {
            let value = value.trim();
            if let Some(id) = value
                .strip_prefix("ExtResource(")
                .and_then(|v| v.strip_suffix(')'))
                .and_then(|v| literal(v.trim()))
                && let Some(&p) = external.get(id)
            {
                if section == "node" && key.trim() == "script" {
                    scripts.insert(node.clone(), p);
                }
                reference(&mut file, &owner, "IMPORTS", p, None, at)?;
            } else if let Some(p) = literal(value)
                .map(|v| v.trim_start_matches('*'))
                .filter(|v| v.starts_with("res://"))
            {
                if section == "autoload" && path.ends_with("project.godot") {
                    let name = key.trim();
                    let alias = declare(
                        &mut file,
                        &root,
                        "autoload",
                        name,
                        name.into(),
                        at.clone(),
                        line,
                    )?;
                    file.attribute(file.symbols.len() - 1, "resource", kortex_json::json!(p))?;
                    reference(&mut file, &alias, "IMPORTS", p, None, at.clone())?;
                }
                reference(&mut file, &root, "IMPORTS", p, None, at)?;
            }
        }
    }
    file.checkpoint()?;
    Ok(file.finish())
}
