//! Documentation knowledge: what documents say about code (`docs`) and where documents and
//! code disagree (`drift`). Findings are evidence from indexed edges, never conclusions about
//! intent. Heuristic findings are labelled; unresolved text is not proof a document is wrong.
use crate::{Service, number};
use kortex_core::{Edge, Error, RequestControl, Result, Symbol};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const DOC_LANGUAGES: &[&str] = &["markdown", "rst", "asciidoc", "text", "html", "document"];
const DOC_EDGES: &[&str] = &[
    "DOCUMENTS",
    "SPECIFIES",
    "MENTIONS",
    "REFERENCES",
    "LINKS_TO",
];

fn is_doc(language: &str) -> bool {
    DOC_LANGUAGES.contains(&language)
}
fn is_documentable(s: &Symbol) -> bool {
    matches!(
        s.kind.as_str(),
        "function"
            | "method"
            | "constructor"
            | "class"
            | "struct"
            | "enum"
            | "trait"
            | "interface"
            | "type_alias"
            | "table"
            | "view"
    ) && !is_doc(&s.language)
        && !matches!(s.language.as_str(), "json" | "yaml" | "toml")
}
fn is_test_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.contains("/test")
        || lower.starts_with("test")
        || lower.contains("/spec/")
        || lower.contains("/fixtures/")
        || lower.contains("/examples/")
        || lower.contains("/benches/")
        || lower.contains("_test.")
        || lower.contains(".test.")
        || lower.contains("_spec.")
}
fn is_resolved(e: &Edge) -> bool {
    matches!(e.resolution.as_str(), "exact" | "inferred") && e.target_id.is_some()
}
/// One-pass symbol index; `Snapshot::symbol` scans linearly and is unsuitable inside edge loops.
fn symbol_index(snapshot: &kortex_core::Snapshot) -> HashMap<&str, &Symbol> {
    let mut map = HashMap::new();
    for s in snapshot.files.iter().flat_map(|f| &f.symbols) {
        map.entry(s.symbol_id.as_str()).or_insert(s);
    }
    map
}
fn brief(s: &Symbol) -> Value {
    json!({"symbol_id":s.symbol_id,"kind":s.kind,"name":s.name,"qualified_name":s.qualified_name,"path":s.file_path,"line":s.span.start_line,"language":s.language})
}
fn paginate(
    service: &Service,
    operation: &str,
    args: &Value,
    mut items: Vec<Value>,
) -> Result<(Vec<Value>, Option<String>, bool)> {
    let limit = number(args, "limit", 50)?;
    if !(1..=500).contains(&limit) {
        return Err(Error::new("QUERY_LIMIT", "limit must be 1..500", 2));
    }
    let offset = crate::contracts::cursor_offset(service, operation, args)?;
    let more = items.len() > offset.saturating_add(limit);
    let items: Vec<_> = items.drain(..).skip(offset).take(limit).collect();
    let cursor = more.then(|| crate::contracts::cursor(service, operation, args, offset + limit));
    Ok((items, cursor, more))
}

/// Documentation for one symbol, or an inventory of indexed documents.
pub(crate) fn documentation(
    service: &Service,
    args: &Value,
    control: &RequestControl,
) -> Result<(Value, Option<String>, bool)> {
    let snapshot = &service.snapshot;
    let symbols = symbol_index(snapshot);
    let prefix = args
        .get("path_prefix")
        .and_then(Value::as_str)
        .unwrap_or("");
    if let Some(selector) = args.get("symbol").and_then(Value::as_str) {
        let target = service.lookup_with_control(selector, control)?;
        let mut items = vec![];
        for e in &snapshot.edges {
            control.check()?;
            if e.target_id.as_deref() != Some(&target.symbol_id) {
                continue;
            }
            let Some(source) = symbols.get(e.source_id.as_str()).copied() else {
                continue;
            };
            let relationship = match e.kind.as_str() {
                "DOCUMENTS" | "SPECIFIES" | "MENTIONS" | "LINKS_TO" | "REFERENCES"
                    if is_doc(&source.language) =>
                {
                    e.kind.as_str()
                }
                "SATISFIES" | "VERIFIES" => e.kind.as_str(),
                _ => continue,
            };
            if !source.file_path.starts_with(prefix) && !target.file_path.starts_with(prefix) {
                continue;
            }
            // Requirements the symbol satisfies are reported with their own text.
            items.push(json!({
                "relationship": relationship,
                "resolution": e.resolution,
                "confidence": e.confidence,
                "source": brief(source),
                "document": if is_doc(&source.language) { Some(source.file_path.clone()) } else { None },
                "text": source.attributes["text"],
                "evidence": e.evidence,
            }));
        }
        // Edges this symbol has toward requirements.
        for e in &snapshot.edges {
            control.check()?;
            if e.source_id == target.symbol_id
                && matches!(e.kind.as_str(), "SATISFIES" | "VERIFIES")
                && is_resolved(e)
                && let Some(requirement) = e
                    .target_id
                    .as_deref()
                    .and_then(|id| symbols.get(id).copied())
            {
                items.push(json!({
                    "relationship": e.kind,
                    "resolution": e.resolution,
                    "confidence": e.confidence,
                    "requirement": brief(requirement),
                    "requirement_id": requirement.attributes["requirement_id"],
                    "text": requirement.attributes["text"],
                    "evidence": e.evidence,
                }));
            }
        }
        items.sort_by_key(|v| {
            (
                v["relationship"].as_str().unwrap_or("").to_owned(),
                v["evidence"].as_str().unwrap_or("").to_owned(),
            )
        });
        let documented = items
            .iter()
            .any(|v| matches!(v["relationship"].as_str(), Some("DOCUMENTS" | "SPECIFIES")));
        let (items, cursor, more) = paginate(service, "docs", args, items)?;
        return Ok((
            json!({"schema_version":"1.0","operation":"docs","mode":"symbol","symbol":target,"has_doc_comment":target.doc_comment.is_some(),"documented_by_documents":documented,"items":items,"partial":false,"truncated":more}),
            cursor,
            more,
        ));
    }
    // Inventory mode.
    let mut docs: BTreeMap<&str, Value> = BTreeMap::new();
    for file in &snapshot.files {
        control.check()?;
        if !is_doc(&file.language) || !file.path.starts_with(prefix) {
            continue;
        }
        let count = |kind: &str| file.symbols.iter().filter(|s| s.kind == kind).count();
        let header = file.symbols.first();
        docs.insert(
            &file.path,
            json!({
                "path": file.path,
                "language": file.language,
                "format": header.map(|s| s.attributes["format"].clone()),
                "title": header.map(|s| s.attributes["title"].clone()),
                "pages": header.map(|s| s.attributes["pages"].clone()),
                "sections": count("doc_section"),
                "requirements": count("doc_requirement"),
                "references": file.references.len(),
                "partial": !file.diagnostics.is_empty(),
                "unresolved": 0,
                "resolved": 0,
            }),
        );
    }
    let paths: HashMap<&str, &str> = snapshot
        .files
        .iter()
        .flat_map(|f| {
            f.symbols
                .iter()
                .map(move |s| (s.symbol_id.as_str(), f.path.as_str()))
        })
        .filter(|(_, p)| docs.contains_key(p))
        .collect();
    for e in &snapshot.edges {
        control.check()?;
        if !DOC_EDGES.contains(&e.kind.as_str()) {
            continue;
        }
        if let Some(path) = paths.get(e.source_id.as_str())
            && let Some(doc) = docs.get_mut(path)
        {
            let key = if is_resolved(e) {
                "resolved"
            } else {
                "unresolved"
            };
            doc[key] = json!(doc[key].as_u64().unwrap_or(0) + 1);
        }
    }
    let items: Vec<Value> = docs.into_values().collect();
    let totals = json!({
        "documents": items.len(),
        "sections": items.iter().map(|d| d["sections"].as_u64().unwrap_or(0)).sum::<u64>(),
        "requirements": items.iter().map(|d| d["requirements"].as_u64().unwrap_or(0)).sum::<u64>(),
    });
    let (items, cursor, more) = paginate(service, "docs", args, items)?;
    Ok((
        json!({"schema_version":"1.0","operation":"docs","mode":"inventory","totals":totals,"items":items,"partial":false,"truncated":more}),
        cursor,
        more,
    ))
}

struct Finding {
    kind: &'static str,
    severity: &'static str,
    heuristic: bool,
    subject: Value,
    message: String,
    evidence: String,
}
impl Finding {
    fn json(&self) -> Value {
        json!({"kind":self.kind,"severity":self.severity,"heuristic":self.heuristic,"subject":self.subject,"message":self.message,"evidence":self.evidence})
    }
}

/// Differences between documentation/configuration and indexed code.
pub(crate) fn drift(
    service: &Service,
    args: &Value,
    control: &RequestControl,
) -> Result<(Value, Option<String>, bool)> {
    let snapshot = &service.snapshot;
    let symbols = symbol_index(snapshot);
    let prefix = args
        .get("path_prefix")
        .and_then(Value::as_str)
        .unwrap_or("");
    let wanted: Option<HashSet<&str>> = args
        .get("kinds")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect());
    let want = |kind: &str| wanted.as_ref().is_none_or(|w| w.contains(kind));
    let mut findings: Vec<Finding> = vec![];
    let mut documented: HashSet<&str> = HashSet::new();
    let mut satisfied: HashSet<&str> = HashSet::new();
    let mut verified: HashSet<&str> = HashSet::new();
    let mut specifies_resolved: HashSet<&str> = HashSet::new();

    for e in &snapshot.edges {
        control.check()?;
        let Some(source) = symbols.get(e.source_id.as_str()).copied() else {
            continue;
        };
        match e.kind.as_str() {
            "SATISFIES" if is_resolved(e) => {
                if let Some(t) = e.target_id.as_deref() {
                    satisfied.insert(t);
                }
            }
            "VERIFIES" if is_resolved(e) => {
                if let Some(t) = e.target_id.as_deref() {
                    verified.insert(t);
                }
            }
            "DOCUMENTS" | "SPECIFIES" | "MENTIONS" if is_doc(&source.language) => {
                if is_resolved(e) {
                    if let Some(t) = e.target_id.as_deref() {
                        documented.insert(t);
                    }
                    if e.kind == "SPECIFIES" {
                        specifies_resolved.insert(e.source_id.as_str());
                    }
                } else if e.resolution == "ambiguous" {
                    for c in &e.candidates {
                        // Candidates are plausible documentation targets, not proof.
                        documented.insert(c.as_str());
                    }
                    if want("ambiguous_reference")
                        && source.file_path.starts_with(prefix)
                        && e.kind != "MENTIONS"
                    {
                        findings.push(Finding {
                            kind: "ambiguous_reference",
                            severity: "info",
                            heuristic: false,
                            subject: brief(source),
                            message: format!(
                                "documentation reference matches {} indexed symbols",
                                e.candidates.len()
                            ),
                            evidence: e.evidence.clone(),
                        });
                    }
                } else if e.resolution == "unresolved" && source.file_path.starts_with(prefix) {
                    let path = e.evidence.ends_with("(documented path)");
                    let qualified = e.evidence.ends_with("(qualified symbol reference)");
                    let (kind, severity, message) = if e.kind == "SPECIFIES" {
                        (
                            "requirement_target_missing",
                            "warning",
                            "a requirement cites code that is not in the index",
                        )
                    } else if path {
                        (
                            "stale_reference",
                            "warning",
                            "document names a path that is not in the index",
                        )
                    } else if qualified {
                        (
                            "stale_reference",
                            "warning",
                            "document names a qualified symbol that is not in the index",
                        )
                    } else {
                        (
                            "unmatched_code_span",
                            "info",
                            "inline code in a document matches no indexed symbol",
                        )
                    };
                    if want(kind) {
                        findings.push(Finding {
                            kind,
                            severity,
                            heuristic: kind == "unmatched_code_span",
                            subject: brief(source),
                            message: message.into(),
                            evidence: e.evidence.clone(),
                        });
                    }
                }
            }
            "LINKS_TO"
                if e.resolution == "unresolved"
                    && source.file_path.starts_with(prefix)
                    && want("broken_link") =>
            {
                findings.push(Finding {
                    kind: "broken_link",
                    severity: "warning",
                    heuristic: false,
                    subject: brief(source),
                    message: "link target is not an indexed file".into(),
                    evidence: e.evidence.clone(),
                });
            }
            "CONFIGURES"
                if e.resolution == "unresolved"
                    && source.file_path.starts_with(prefix)
                    && want("config_path_missing") =>
            {
                findings.push(Finding {
                    kind: "config_path_missing",
                    severity: "info",
                    heuristic: true,
                    subject: brief(source),
                    message: "configuration names a path that is not indexed (it may be generated, external or ignored)".into(),
                    evidence: e.evidence.clone(),
                });
            }
            _ => {}
        }
    }
    // Requirements.
    let mut requirements = 0usize;
    for s in snapshot.files.iter().flat_map(|f| &f.symbols) {
        control.check()?;
        if s.kind != "doc_requirement" || !s.file_path.starts_with(prefix) {
            continue;
        }
        requirements += 1;
        let implemented = specifies_resolved.contains(s.symbol_id.as_str())
            || satisfied.contains(s.symbol_id.as_str());
        if !implemented && want("unimplemented_requirement") {
            findings.push(Finding {
                kind: "unimplemented_requirement",
                severity: "warning",
                heuristic: false,
                subject: brief(s),
                message: "no resolved code reference and no code symbol citing this requirement"
                    .into(),
                evidence: s.attributes["text"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect(),
            });
        } else if implemented
            && !verified.contains(s.symbol_id.as_str())
            && want("unverified_requirement")
        {
            findings.push(Finding {
                kind: "unverified_requirement",
                severity: "info",
                heuristic: true,
                subject: brief(s),
                message: "no test cites this requirement identifier".into(),
                evidence: s.attributes["text"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .take(200)
                    .collect(),
            });
        }
    }
    // Public symbols nobody documents.
    let (mut population, mut by_docs, mut by_comment) = (0usize, 0usize, 0usize);
    let mut undocumented: BTreeSet<(String, usize, String)> = BTreeSet::new();
    let mut by_id: HashMap<String, &Symbol> = HashMap::new();
    for s in snapshot.files.iter().flat_map(|f| &f.symbols) {
        control.check()?;
        let exported = s.visibility == "public" || s.attributes["exported"] == true;
        if !is_documentable(s) || !exported || is_test_path(&s.file_path) {
            continue;
        }
        population += 1;
        let by_doc = documented.contains(s.symbol_id.as_str());
        let commented = s
            .doc_comment
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty());
        by_docs += usize::from(by_doc);
        by_comment += usize::from(commented);
        if !by_doc && !commented && s.file_path.starts_with(prefix) {
            undocumented.insert((s.file_path.clone(), s.span.start_line, s.symbol_id.clone()));
            by_id.insert(s.symbol_id.clone(), s);
        }
    }
    if want("undocumented_symbol") {
        for (_, _, id) in &undocumented {
            if let Some(s) = by_id.get(id) {
                findings.push(Finding {
                    kind: "undocumented_symbol",
                    severity: "info",
                    heuristic: true,
                    subject: brief(s),
                    message:
                        "public symbol has neither a doc comment nor a documentation reference"
                            .into(),
                    evidence: s.signature.chars().take(160).collect(),
                });
            }
        }
    }
    let rank = |s: &str| match s {
        "error" => 0,
        "warning" => 1,
        _ => 2,
    };
    findings.sort_by(|a, b| {
        (
            rank(a.severity),
            a.kind,
            a.subject["path"].as_str(),
            a.subject["line"].as_u64(),
        )
            .cmp(&(
                rank(b.severity),
                b.kind,
                b.subject["path"].as_str(),
                b.subject["line"].as_u64(),
            ))
            .then_with(|| a.evidence.cmp(&b.evidence))
    });
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for f in &findings {
        *counts.entry(f.kind).or_default() += 1;
    }
    let documents = snapshot
        .files
        .iter()
        .filter(|f| is_doc(&f.language))
        .count();
    let summary = json!({
        "documents": documents,
        "requirements": requirements,
        "public_symbols": population,
        "documented_by_documents": by_docs,
        "with_doc_comment": by_comment,
        "findings_by_kind": counts,
        "findings_total": findings.len(),
    });
    let items: Vec<Value> = findings.iter().map(Finding::json).collect();
    let (items, cursor, more) = paginate(service, "drift", args, items)?;
    Ok((
        json!({
            "schema_version":"1.0","operation":"drift","summary":summary,"items":items,
            "limitations":[
                "Findings compare indexed text with indexed code only; unresolved text is not proof a document is wrong.",
                "undocumented_symbol, unverified_requirement, unmatched_code_span and config_path_missing are heuristics.",
                "Edit-time staleness (code changed after the document) is not computed.",
            ],
            "partial": snapshot.files.iter().any(|f| is_doc(&f.language) && !f.diagnostics.is_empty()),
            "truncated": more,
        }),
        cursor,
        more,
    ))
}

/// Documents whose sections or requirements reference any of `ids`: what to review after a change.
/// Resolved references only; ambiguous ones are included when a candidate matches and are marked.
pub(crate) fn documents_for(
    service: &Service,
    ids: &HashSet<&str>,
    control: &RequestControl,
) -> Result<Vec<Value>> {
    const MAX: usize = 200;
    let snapshot = &service.snapshot;
    let symbols = symbol_index(snapshot);
    let mut found: BTreeMap<(String, String, String), Value> = BTreeMap::new();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    for e in &snapshot.edges {
        control.check()?;
        if !matches!(
            e.kind.as_str(),
            "DOCUMENTS" | "SPECIFIES" | "MENTIONS" | "REFERENCES" | "LINKS_TO"
        ) {
            continue;
        }
        let hit = if is_resolved(e) {
            e.target_id.as_deref().filter(|t| ids.contains(t))
        } else if e.resolution == "ambiguous" {
            e.candidates
                .iter()
                .map(String::as_str)
                .find(|c| ids.contains(c))
        } else {
            None
        };
        let Some(target_id) = hit else { continue };
        let Some(source) = symbols
            .get(e.source_id.as_str())
            .copied()
            .filter(|s| is_doc(&s.language))
        else {
            continue;
        };
        let key = (
            source.file_path.clone(),
            source.qualified_name.clone(),
            target_id.to_owned(),
        );
        found.entry(key).or_insert_with(|| {
            json!({
                "document": source.file_path,
                "section": source.qualified_name,
                "kind": source.kind,
                "line": source.span.start_line,
                "relationship": e.kind,
                "resolution": e.resolution,
                "target_id": target_id,
            })
        });
        if found.len() >= MAX {
            break;
        }
    }
    Ok(found.into_values().collect())
}
