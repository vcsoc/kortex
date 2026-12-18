//! Structure of JSON, YAML and TOML configuration. Scalar values are never stored; only
//! path-like strings become `CONFIGURES` references so secrets in configuration stay out of the graph.
use super::{Sink, text};
use kortex_core::{Reference, Result, Symbol, hash, id};
use serde_json::json;
use tree_sitter::Node;

pub(super) fn supports(lang: &str) -> bool {
    matches!(lang, "json" | "yaml" | "toml")
}
const MAX_KEYS: usize = 4000;
const MAX_DEPTH: usize = 12;

struct Walk<'a> {
    source: &'a str,
    repo: &'a str,
    keys: usize,
    limited: bool,
}

fn unquote(t: &str) -> String {
    let t = t.trim();
    for q in ['"', '\''] {
        if let Some(inner) = t.strip_prefix(q).and_then(|t| t.strip_suffix(q)) {
            return inner.to_owned();
        }
    }
    t.to_owned()
}
/// Strings that name a repository file or directory, never URLs, globs or prose.
pub(super) fn path_like(value: &str) -> bool {
    let v = value.trim();
    if v.is_empty()
        || v.len() > 260
        || v.contains("://")
        || v.contains(char::is_whitespace)
        || v.contains([
            '*', '{', '}', '$', '<', '>', '|', '?', '@', ',', '(', ')', '=', '"',
        ])
        || v.starts_with('-')
        || v.starts_with('#')
        || v.starts_with('~')
    {
        return false;
    }
    let tail = v.rsplit('/').next().unwrap_or(v);
    v.starts_with("./")
        || v.starts_with("../")
        || (v.contains('/') && !v.starts_with('/') && !v.ends_with('/')) && tail.contains('.')
        || (!v.contains('/')
            && tail.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty()
                    && (1..=6).contains(&ext.len())
                    && ext.chars().all(|c| c.is_ascii_alphanumeric())
                    && !ext.chars().all(|c| c.is_ascii_digit())
            }))
}

pub(super) fn extract(
    root: Node<'_>,
    source: &str,
    repo: &str,
    file: &mut Sink,
    owner: &str,
) -> Result<()> {
    file.attribute(
        0,
        "provider",
        json!(format!("tree-sitter-{}-v1", file.language)),
    )?;
    let mut w = Walk {
        source,
        repo,
        keys: 0,
        limited: false,
    };
    match file.language.as_str() {
        "json" => json_value(&mut w, file, root, owner, "", 0)?,
        "yaml" => yaml_node(&mut w, file, root, owner, "", 0)?,
        _ => toml_document(&mut w, file, root, owner)?,
    }
    if w.limited {
        file.diagnostic(format!(
            "{}: configuration key limit reached; remaining keys omitted",
            file.path
        ))?;
    }
    file.attribute(0, "config_keys", json!(w.keys))?;
    Ok(())
}
fn key_symbol(
    w: &mut Walk<'_>,
    file: &mut Sink,
    node: Node<'_>,
    name_node: Node<'_>,
    name: &str,
    owner: &str,
    prefix: &str,
) -> Result<Option<(String, String)>> {
    if w.keys >= MAX_KEYS {
        w.limited = true;
        return Ok(None);
    }
    w.keys += 1;
    let qualified = if prefix.is_empty() {
        name.to_owned()
    } else {
        format!("{prefix}::{name}")
    };
    let ordinal = file
        .symbols
        .iter()
        .filter(|s| s.qualified_name == qualified)
        .count()
        .to_string();
    let symbol_id = kortex_core::short_id(&[
        w.repo,
        &file.language,
        &file.path,
        "config_key",
        &qualified,
        &ordinal,
    ]);
    let raw = text(node, w.source);
    let content_hash = hash(raw);
    let value_kind = node
        .child_by_field_name("value")
        .or_else(|| node.named_child(node.named_child_count().saturating_sub(1)))
        .map(|v| v.kind())
        .unwrap_or("");
    file.symbol(Symbol {
        symbol_revision_id: id(&[&symbol_id, &content_hash]),
        symbol_id: symbol_id.clone(),
        repo_id: w.repo.into(),
        kind: "config_key".into(),
        language: file.language.clone(),
        name: name.into(),
        qualified_name: qualified.clone(),
        file_path: file.path.clone(),
        span: super::span(node),
        // Keys only: values may be credentials and are never copied into the graph.
        signature: name.chars().take(512).collect(),
        visibility: "unknown".into(),
        attributes: json!({"name_start": name_node.start_byte(), "name_end": name_node.end_byte(), "value_kind": value_kind}),
        content_hash,
        doc_comment: None,
        owner_id: Some(owner.into()),
    })?;
    Ok(Some((symbol_id, qualified)))
}
fn path_reference(file: &mut Sink, owner: &str, node: Node<'_>, value: &str) -> Result<()> {
    if path_like(value) {
        file.reference(Reference {
            source_id: owner.into(),
            name: value.trim().into(),
            qualifier: None,
            span: super::span(node),
            kind: "CONFIGURES".into(),
        })?;
    }
    Ok(())
}

fn json_value(
    w: &mut Walk<'_>,
    file: &mut Sink,
    n: Node<'_>,
    owner: &str,
    prefix: &str,
    depth: usize,
) -> Result<()> {
    file.checkpoint()?;
    if depth > MAX_DEPTH {
        w.limited = true;
        return Ok(());
    }
    match n.kind() {
        "document" | "object" => {
            let mut c = n.walk();
            for child in n.named_children(&mut c) {
                if child.kind() == "pair" {
                    if let (Some(key), Some(value)) = (
                        child.child_by_field_name("key"),
                        child.child_by_field_name("value"),
                    ) {
                        let name = unquote(text(key, w.source));
                        if let Some((id, q)) =
                            key_symbol(w, file, child, key, &name, owner, prefix)?
                        {
                            json_value(w, file, value, &id, &q, depth + 1)?;
                        }
                    }
                } else {
                    json_value(w, file, child, owner, prefix, depth + 1)?;
                }
            }
        }
        "array" => {
            let mut c = n.walk();
            for child in n.named_children(&mut c) {
                json_value(w, file, child, owner, prefix, depth + 1)?;
            }
        }
        "string" => path_reference(file, owner, n, &unquote(text(n, w.source)))?,
        _ => {}
    }
    Ok(())
}

fn yaml_scalar(n: Node<'_>, source: &str) -> Option<String> {
    let t = text(n, source);
    (!t.contains('\n')).then(|| unquote(t))
}
fn yaml_node(
    w: &mut Walk<'_>,
    file: &mut Sink,
    n: Node<'_>,
    owner: &str,
    prefix: &str,
    depth: usize,
) -> Result<()> {
    file.checkpoint()?;
    if depth > MAX_DEPTH * 2 {
        w.limited = true;
        return Ok(());
    }
    match n.kind() {
        "block_mapping_pair" | "flow_pair" => {
            if let Some(key) = n.child_by_field_name("key") {
                let name = yaml_scalar(key, w.source).unwrap_or_default();
                if name.is_empty() {
                    return Ok(());
                }
                match key_symbol(w, file, n, key, &name, owner, prefix)? {
                    Some((id, q)) => {
                        if let Some(value) = n.child_by_field_name("value") {
                            yaml_node(w, file, value, &id, &q, depth + 1)?;
                        }
                    }
                    None => return Ok(()),
                }
            }
        }
        "plain_scalar" | "double_quote_scalar" | "single_quote_scalar" => {
            if let Some(v) = yaml_scalar(n, w.source) {
                path_reference(file, owner, n, &v)?;
            }
        }
        _ => {
            let mut c = n.walk();
            for child in n.named_children(&mut c) {
                yaml_node(w, file, child, owner, prefix, depth + 1)?;
            }
        }
    }
    Ok(())
}

fn toml_key_text(n: Node<'_>, source: &str) -> String {
    let mut parts = Vec::new();
    let mut stack = vec![n];
    // Dotted keys keep their segments in order.
    while let Some(k) = stack.pop() {
        match k.kind() {
            "dotted_key" => {
                let mut c = k.walk();
                let children: Vec<_> = k.named_children(&mut c).collect();
                stack.extend(children.into_iter().rev());
            }
            _ => parts.push(unquote(text(k, source))),
        }
    }
    parts.join("::")
}
fn toml_value(
    w: &mut Walk<'_>,
    file: &mut Sink,
    n: Node<'_>,
    owner: &str,
    prefix: &str,
    depth: usize,
) -> Result<()> {
    file.checkpoint()?;
    if depth > MAX_DEPTH {
        w.limited = true;
        return Ok(());
    }
    match n.kind() {
        "string" => path_reference(file, owner, n, &unquote(text(n, w.source)))?,
        "inline_table" => {
            let mut c = n.walk();
            for p in n.named_children(&mut c) {
                if p.kind() == "pair" {
                    toml_pair(w, file, p, owner, prefix, depth + 1)?;
                }
            }
        }
        "array" => {
            let mut c = n.walk();
            for v in n.named_children(&mut c) {
                toml_value(w, file, v, owner, prefix, depth + 1)?;
            }
        }
        _ => {}
    }
    Ok(())
}
fn toml_pair(
    w: &mut Walk<'_>,
    file: &mut Sink,
    p: Node<'_>,
    owner: &str,
    prefix: &str,
    depth: usize,
) -> Result<()> {
    let mut c = p.walk();
    let mut children = p.named_children(&mut c);
    let (Some(key), Some(value)) = (children.next(), children.last()) else {
        return Ok(());
    };
    let name = toml_key_text(key, w.source);
    // A dotted key declares one symbol per segment chain; keep the full chain as the symbol name.
    if let Some((id, q)) = key_symbol(w, file, p, key, &name, owner, prefix)? {
        toml_value(w, file, value, &id, &q, depth + 1)?;
    }
    Ok(())
}
fn toml_document(w: &mut Walk<'_>, file: &mut Sink, root: Node<'_>, owner: &str) -> Result<()> {
    let mut table_owner = owner.to_owned();
    let mut table_prefix = String::new();
    let mut c = root.walk();
    for n in root.named_children(&mut c) {
        file.checkpoint()?;
        match n.kind() {
            "pair" => toml_pair(w, file, n, &table_owner, &table_prefix, 0)?,
            "table" | "table_array_element" => {
                let mut k = n.walk();
                let header = n
                    .named_children(&mut k)
                    .find(|k| matches!(k.kind(), "bare_key" | "dotted_key" | "quoted_key"));
                if let Some(header) = header {
                    let name = toml_key_text(header, w.source);
                    if let Some((id, q)) = key_symbol(w, file, n, header, &name, owner, "")? {
                        table_owner = id;
                        table_prefix = q;
                        let mut k = n.walk();
                        for p in n.named_children(&mut k).filter(|k| k.kind() == "pair") {
                            toml_pair(w, file, p, &table_owner, &table_prefix, 1)?;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}
