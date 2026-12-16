//! Documentation and configuration links. Everything resolves only against indexed files and
//! symbols; targets are never opened, fetched or guessed from fuzzy similarity.
//!
//! Evidence tiers (carried by the edge resolution):
//! * `exact`      – a repository path, anchor, requirement ID or fully qualified name matched uniquely.
//! * `inferred`   – a simple name matched exactly one indexed symbol (textual evidence only).
//! * `ambiguous`  – several indexed symbols match; all are listed as candidates.
//! * `unresolved` – nothing matched. Kept for `DOCUMENTS`/`LINKS_TO`/`CONFIGURES` so drift can be reported.
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub(super) fn is_linking(language: &str) -> bool {
    matches!(
        language,
        "markdown" | "rst" | "asciidoc" | "text" | "html" | "document" | "json" | "yaml" | "toml"
    )
}
fn is_doc(language: &str) -> bool {
    matches!(
        language,
        "markdown" | "rst" | "asciidoc" | "text" | "html" | "document"
    )
}
fn is_code_symbol(s: &Symbol) -> bool {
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
            | "module"
            | "namespace"
            | "constant"
            | "table"
            | "view"
            | "test"
            | "signal"
            | "variable"
            | "field"
            | "property"
    ) && !is_doc(&s.language)
        && !matches!(s.language.as_str(), "json" | "yaml" | "toml")
}

/// Name tables over code symbols and requirement IDs, built once per resolution.
pub(super) struct Index<'a> {
    by_name: HashMap<&'a str, Vec<&'a Symbol>>,
    requirements: HashMap<&'a str, Vec<&'a Symbol>>,
    anchors: HashMap<(&'a str, &'a str), &'a Symbol>,
    manifests: &'static [&'static str],
    basenames: HashMap<&'a str, Vec<&'a ParsedFile>>,
    unindexed: BTreeSet<&'a str>,
}
impl<'a> Index<'a> {
    pub(super) fn new(snapshot: &'a Snapshot) -> Self {
        let mut by_name: HashMap<&str, Vec<&Symbol>> = HashMap::new();
        let mut requirements: HashMap<&str, Vec<&Symbol>> = HashMap::new();
        let mut anchors = HashMap::new();
        let mut basenames: HashMap<&str, Vec<&ParsedFile>> = HashMap::new();
        for f in &snapshot.files {
            basenames
                .entry(f.path.rsplit('/').next().unwrap_or(&f.path))
                .or_default()
                .push(f);
        }
        // Files that exist but have no supported grammar are not broken-link targets.
        let unindexed = snapshot
            .diagnostics
            .iter()
            .filter_map(|d| d.strip_suffix(": unsupported language"))
            .collect();
        for s in snapshot.files.iter().flat_map(|f| &f.symbols) {
            if is_code_symbol(s) {
                by_name.entry(s.name.as_str()).or_default().push(s);
            } else if s.kind == "doc_requirement"
                && let Some(id) = s.attributes["requirement_id"].as_str()
            {
                requirements.entry(id).or_default().push(s);
            } else if s.kind == "doc_section"
                && let Some(anchor) = s.attributes["anchor"].as_str()
            {
                anchors.entry((s.file_path.as_str(), anchor)).or_insert(s);
            }
        }
        Self {
            basenames,
            unindexed,
            by_name,
            requirements,
            anchors,
            manifests: &[
                "Cargo.toml",
                "package.json",
                "pyproject.toml",
                "go.mod",
                "pom.xml",
                "build.gradle",
                "build.gradle.kts",
                "Gemfile",
                "composer.json",
                "pubspec.yaml",
                "build.zig",
                "README.md",
            ],
        }
    }
    pub(super) fn has_requirements(&self) -> bool {
        !self.requirements.is_empty()
    }
}

fn file_symbol(f: &ParsedFile) -> Option<&Symbol> {
    f.symbols.iter().find(|s| s.kind == "file")
}
/// Resolve a repository path written in a document or configuration file.
fn locate<'a>(
    db: &Lookup<'a>,
    index: &Index<'_>,
    from: &ParsedFile,
    written: &str,
) -> Option<&'a ParsedFile> {
    let written = written.trim().trim_start_matches("./");
    let parent = Path::new(&from.path).parent().unwrap_or(Path::new(""));
    let mut tries: Vec<String> = vec![];
    if let Some(rest) = written.strip_prefix('/') {
        tries.extend(normalized(Path::new(rest)));
    } else {
        tries.extend(normalized(&parent.join(written)));
        tries.extend(normalized(Path::new(written)));
    }
    for path in tries {
        if let Some(f) = db.file(&path) {
            return Some(f);
        }
        // A directory resolves to its manifest or README, the file that describes it.
        let mut dir = db.directory(Path::new(&path)).peekable();
        if dir.peek().is_some() {
            let files: Vec<_> = dir.collect();
            for manifest in index.manifests {
                if let Some(f) = files
                    .iter()
                    .find(|f| f.path.rsplit('/').next() == Some(manifest))
                {
                    return Some(f);
                }
            }
        }
    }
    None
}
/// A path that names something that exists in the repository but has no indexed file node:
/// ungrammared files (`LICENSE`, images) and directories without a manifest.
fn exists_unindexed(db: &Lookup<'_>, index: &Index<'_>, from: &ParsedFile, written: &str) -> bool {
    let written = written.trim().trim_start_matches("./");
    let parent = Path::new(&from.path).parent().unwrap_or(Path::new(""));
    let mut tries: Vec<String> = vec![];
    if let Some(rest) = written.strip_prefix('/') {
        tries.extend(normalized(Path::new(rest)));
    } else {
        tries.extend(normalized(&parent.join(written)));
        tries.extend(normalized(Path::new(written)));
    }
    tries.iter().any(|p| {
        index.unindexed.contains(p.as_str()) || db.directory(Path::new(p)).next().is_some() || {
            let prefix = format!("{p}/");
            index.unindexed.iter().any(|u| u.starts_with(&prefix))
        }
    })
}
fn innermost(file: &ParsedFile, line: usize) -> Option<&Symbol> {
    file.symbols
        .iter()
        .filter(|s| s.kind != "file" && s.span.start_line <= line && line <= s.span.end_line)
        .min_by_key(|s| s.span.end_line - s.span.start_line)
}

fn qualified_suffix(candidate: &Symbol, qualifier: &str, name: &str) -> bool {
    let wanted = format!("{qualifier}::{name}");
    candidate.qualified_name == wanted
        || candidate.qualified_name.ends_with(&format!("::{wanted}"))
        // Receivers are often written with the type only: `Store::open` for module::Store::open.
        || candidate
            .qualified_name
            .rsplit("::")
            .nth(1)
            .is_some_and(|owner| qualifier.rsplit("::").next() == Some(owner))
            && candidate.name == name
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve<'a>(
    db: &Lookup<'a>,
    index: &Index<'a>,
    file: &'a ParsedFile,
    budget: &mut bounds::Budget<'_>,
    edges: &mut Vec<Edge>,
) -> kortex_core::Result<()> {
    for r in &file.references {
        let evidence = |detail: &str| {
            format!(
                "{}:{}: {}{} ({detail})",
                file.path,
                r.span.start_line,
                // Line qualifiers (`L42`) print as path:42; other qualifiers prefix the name.
                match r.qualifier.as_deref() {
                    Some(q)
                        if q.starts_with('L')
                            && q[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) =>
                        String::new(),
                    Some(q) => format!("{q} "),
                    None => String::new(),
                },
                match r.qualifier.as_deref() {
                    Some(q)
                        if q.starts_with('L')
                            && q[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) =>
                        format!("{}:{}", r.name, &q[1..]),
                    _ => r.name.clone(),
                }
            )
        };
        let mut candidates: Vec<&Symbol> = vec![];
        let from_requirement = db
            .symbol(&r.source_id)
            .is_some_and(|s| s.kind == "doc_requirement");
        let mut kind = r.kind.as_str();
        let mut exact = false;
        let detail;
        match r.kind.as_str() {
            "LINKS_TO" | "CONFIGURES" => {
                detail = if r.kind == "LINKS_TO" {
                    "document link"
                } else {
                    "configured path"
                };
                let fragment = r
                    .qualifier
                    .as_deref()
                    .filter(|q| q.starts_with('#'))
                    .map(|q| &q[1..]);
                let target = if r.name.is_empty() {
                    Some(file)
                } else {
                    locate(db, index, file, &r.name)
                };
                if target.is_none() && exists_unindexed(db, index, file, &r.name) {
                    continue;
                }
                if let Some(target) = target {
                    let anchored = fragment
                        .and_then(|f| index.anchors.get(&(target.path.as_str(), f)))
                        .copied();
                    match (fragment, anchored) {
                        (_, Some(section)) => {
                            candidates.push(section);
                            exact = true;
                        }
                        (Some(f), None) if f.starts_with('L') => {
                            // GitHub-style #L10 line anchors.
                            let line = f[1..]
                                .split('-')
                                .next()
                                .and_then(|n| n.parse::<usize>().ok());
                            if let Some(symbol) = line.and_then(|l| innermost(target, l)) {
                                candidates.push(symbol);
                                exact = true;
                            } else if let Some(s) = file_symbol(target) {
                                candidates.push(s);
                            }
                        }
                        (Some(_), None) => {
                            // File exists but the anchor does not: link target is partially broken.
                            if let Some(s) = file_symbol(target) {
                                candidates.push(s);
                            }
                        }
                        (None, None) => {
                            if let Some(s) = file_symbol(target) {
                                candidates.push(s);
                                exact = true;
                            }
                        }
                    }
                }
            }
            "DOCUMENTS" | "MENTIONS" | "SPECIFIES" => {
                if r.qualifier.as_deref() == Some("requirement") {
                    kind = "REFERENCES";
                    detail = "requirement identifier";
                    if let Some(found) = index.requirements.get(r.name.as_str()) {
                        // A requirement's own identifier is its definition, not a reference.
                        if found.iter().all(|s| s.symbol_id == r.source_id) {
                            continue;
                        }
                        candidates
                            .extend(found.iter().copied().filter(|s| s.symbol_id != r.source_id));
                        exact = true;
                    }
                } else if r.name.contains('/')
                    || r.name.starts_with('.')
                    || r.name.rsplit_once('.').is_some_and(|(stem, ext)| {
                        !stem.is_empty()
                            && ext.len() <= 6
                            && ext.chars().all(|c| c.is_ascii_alphanumeric())
                    })
                {
                    detail = if r.name.contains('/') {
                        "documented path"
                    } else {
                        "documented file name"
                    };
                    let mut target = locate(db, index, file, &r.name);
                    let mut by_name: Vec<&ParsedFile> = vec![];
                    if target.is_none() && !r.name.contains('/') {
                        // A bare file name resolves when exactly one indexed file carries it.
                        by_name = index
                            .basenames
                            .get(r.name.as_str())
                            .cloned()
                            .unwrap_or_default();
                        if by_name.len() == 1 {
                            target = by_name.pop();
                        }
                    }
                    if target.is_none() && by_name.len() > 1 {
                        candidates.extend(by_name.iter().filter_map(|f| file_symbol(f)));
                    } else if target.is_none() && exists_unindexed(db, index, file, &r.name) {
                        continue;
                    } else if let Some(target) = target {
                        let line = r
                            .qualifier
                            .as_deref()
                            .and_then(|q| q.strip_prefix('L'))
                            .and_then(|n| n.split('-').next())
                            .and_then(|n| n.parse::<usize>().ok());
                        if let Some(symbol) = line.and_then(|l| innermost(target, l)) {
                            candidates.push(symbol);
                        } else if let Some(s) = file_symbol(target) {
                            candidates.push(s);
                        }
                        exact = true;
                    }
                } else if let Some(all) = {
                    // Type/module paths (`Store::open`, `Config.validate`) are checkable; lowercase
                    // dotted names (`page.next_cursor`) are usually data fields or local variables.
                    detail = match r.qualifier.as_deref() {
                        Some(q)
                            if q.contains("::")
                                || q.chars().next().is_some_and(char::is_uppercase) =>
                        {
                            "qualified symbol reference"
                        }
                        Some(_) => "dotted name reference",
                        None => "symbol reference",
                    };
                    index.by_name.get(r.name.as_str())
                } {
                    match r.qualifier.as_deref() {
                        Some(q) => {
                            candidates.extend(
                                all.iter()
                                    .copied()
                                    .filter(|s| qualified_suffix(s, q, &r.name)),
                            );
                            exact = candidates.len() == 1;
                        }
                        None => {
                            // Prefer declarations at the top of a file or type over locals.
                            let stronger: Vec<_> = all
                                .iter()
                                .copied()
                                .filter(|s| {
                                    !matches!(s.kind.as_str(), "variable" | "field" | "property")
                                })
                                .collect();
                            candidates.extend(if stronger.is_empty() {
                                all.clone()
                            } else {
                                stronger
                            });
                        }
                    }
                }
            }
            _ => continue,
        }
        if from_requirement && matches!(kind, "DOCUMENTS" | "MENTIONS") {
            kind = "SPECIFIES";
        }
        let ids: BTreeSet<&str> = candidates.iter().map(|s| s.symbol_id.as_str()).collect();
        // Prose identifiers are weak evidence: keep only plausible matches, never unresolved noise.
        if r.kind == "MENTIONS" && (ids.is_empty() || ids.len() > 5) {
            continue;
        }
        if ids.len() > 25 {
            // Too many equally good candidates to be informative; record as unresolved ambiguity.
            budget.memberships(0)?;
            edges.push(budget.edge(
                db,
                &r.source_id,
                None,
                kind,
                r.span.clone(),
                "ambiguous",
                &[],
                &evidence("more than 25 candidates; omitted"),
            )?);
            continue;
        }
        budget.memberships(ids.len())?;
        let ids: Vec<&str> = ids.into_iter().collect();
        let (target, resolution, others): (Option<&str>, &str, &[&str]) = match ids.as_slice() {
            [] => (None, "unresolved", &[]),
            [one] => (Some(one), if exact { "exact" } else { "inferred" }, &[]),
            many => (None, "ambiguous", many),
        };
        edges.push(budget.edge(
            db,
            &r.source_id,
            target,
            kind,
            r.span.clone(),
            resolution,
            others,
            &evidence(detail),
        )?);
    }
    Ok(())
}

/// Requirement satisfaction and verification, from explicit IDs in names and comments only.
pub(super) fn requirement_links(
    db: &Lookup<'_>,
    index: &Index<'_>,
    snapshot: &Snapshot,
    budget: &mut bounds::Budget<'_>,
    edges: &mut Vec<Edge>,
) -> kortex_core::Result<()> {
    if !index.has_requirements() {
        return Ok(());
    }
    let normalise = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let ids: BTreeMap<String, (&str, &Vec<&Symbol>)> = index
        .requirements
        .iter()
        .map(|(id, v)| (normalise(id), (*id, v)))
        .filter(|(n, _)| n.len() >= 4 && n.chars().any(|c| c.is_ascii_digit()))
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    for s in snapshot.files.iter().flat_map(|f| &f.symbols) {
        if !is_code_symbol(s) {
            continue;
        }
        let is_test = s.kind == "test"
            || s.name.starts_with("test")
            || s.name.ends_with("Test")
            || s.name.ends_with("_test");
        let comment = s.doc_comment.as_deref().unwrap_or("");
        let name_key = normalise(&s.name);
        let comment_key = normalise(comment);
        for (key, (id, requirements)) in &ids {
            // Boundary: the character after the identifier must not extend its number.
            let after_digit = |hay: &str| {
                hay.match_indices(key.as_str()).any(|(at, _)| {
                    !hay[at + key.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_digit())
                })
            };
            let in_comment = !comment.is_empty()
                && comment.contains(*id)
                && comment.match_indices(*id).any(|(at, _)| {
                    !comment[at + id.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphanumeric())
                });
            let in_name = after_digit(&name_key);
            let _ = &comment_key;
            if !(in_comment || in_name) {
                continue;
            }
            for requirement in requirements.iter() {
                budget.memberships(1)?;
                edges.push(budget.edge(
                    db,
                    &s.symbol_id,
                    Some(&requirement.symbol_id),
                    if is_test { "VERIFIES" } else { "SATISFIES" },
                    s.span.clone(),
                    "inferred",
                    &[],
                    &format!(
                        "{}:{}: {} cites requirement {id} ({})",
                        s.file_path,
                        s.span.start_line,
                        s.qualified_name,
                        if in_comment { "comment" } else { "name" }
                    ),
                )?);
            }
        }
    }
    Ok(())
}
