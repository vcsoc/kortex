//! Resolve only against indexed files in the same Godot project.
use super::*;

fn project<'a>(db: &Lookup<'_>, path: &'a str) -> &'a Path {
    Path::new(path)
        .ancestors()
        .skip(1)
        .find(|p| {
            db.file(&kortex_core::public_path(&p.join("project.godot")))
                .is_some()
        })
        .unwrap_or(Path::new(""))
}
fn resource<'a>(db: &Lookup<'a>, file: &ParsedFile, name: &str) -> Option<&'a ParsedFile> {
    let root = project(db, &file.path);
    let path = if let Some(rel) = name.strip_prefix("res://") {
        root.join(normalized(Path::new(rel))?)
    } else {
        if name.contains(':') || Path::new(name).is_absolute() {
            return None;
        }
        Path::new(&file.path).parent()?.join(name)
    };
    let path = normalized(&path)?;
    (project(db, &path) == root)
        .then(|| db.file(&path))
        .flatten()
}
fn candidates<'a>(db: &Lookup<'a>, file: &'a ParsedFile, r: &Reference) -> Vec<&'a Symbol> {
    if r.kind == "IMPORTS" || (r.kind == "INHERITS" && r.name.ends_with(".gd")) {
        return resource(db, file, &r.name)
            .and_then(|f| f.symbols.first())
            .into_iter()
            .collect();
    }
    let root = project(db, &file.path);
    let classes = |name: &str| {
        db.named("gdscript", name)
            .filter(|s| s.attributes["global_class"] == true && project(db, &s.file_path) == root)
    };
    if matches!(r.kind.as_str(), "INHERITS" | "USES_TYPE") {
        return classes(&r.name).collect();
    }
    let mut files = Vec::new();
    match r.qualifier.as_deref() {
        None | Some("self") => files.push(file),
        Some(path) if file.language == "godot" => files.extend(resource(db, file, path)),
        Some(receiver) => {
            files.extend(classes(receiver).filter_map(|s| db.file(&s.file_path)));
            if let Some(config) = db.file(&kortex_core::public_path(&root.join("project.godot"))) {
                for alias in db.local(config, receiver).filter(|s| s.kind == "autoload") {
                    if let Some(path) = alias.attributes["resource"].as_str() {
                        files.extend(resource(db, config, path));
                    }
                }
            }
        }
    }
    files
        .into_iter()
        .flat_map(|target| {
            db.local(target, &r.name)
                .filter(move |s| top_level(target, s) && accepts(&r.kind, s))
        })
        .collect()
}

pub(super) fn resolve<'a>(
    db: &Lookup<'a>,
    file: &'a ParsedFile,
    budget: &mut bounds::Budget<'_>,
    edges: &mut Vec<Edge>,
) -> kortex_core::Result<()> {
    for r in &file.references {
        let mut ids: Vec<_> = candidates(db, file, r)
            .into_iter()
            .map(|s| s.symbol_id.as_str())
            .collect();
        ids.sort_unstable();
        ids.dedup();
        budget.memberships(ids.len())?;
        let (target, resolution, other) = match ids.as_slice() {
            [] => (None, "unresolved", &[][..]),
            [one] => (
                Some(*one),
                if r.kind == "IMPORTS" && file.diagnostics.is_empty() {
                    "exact"
                } else {
                    "inferred"
                },
                &[][..],
            ),
            many => (None, "ambiguous", many),
        };
        edges.push(budget.edge(
            db,
            &r.source_id,
            target,
            &r.kind,
            r.span.clone(),
            resolution,
            other,
            &format!(
                    "{}:{}: {}{}",
                    file.path,
                    r.span.start_line,
                    r.qualifier
                        .as_ref()
                        .map(|q| format!("{q}."))
                        .unwrap_or_default(),
                    r.name
                ),
        )?);
    }
    Ok(())
}
