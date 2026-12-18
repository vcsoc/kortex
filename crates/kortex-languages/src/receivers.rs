//! Explicit receiver facts only. Interface dispatch returns candidates, never a guessed exact call.
use super::{Lookup, in_scope, owners};
use kortex_core::{ParsedFile, Reference, Symbol};
use std::path::Path;
fn same_go_package(a: &ParsedFile, b: &ParsedFile) -> bool {
    Path::new(&a.path).parent() == Path::new(&b.path).parent()
        && a.symbols.first().map(|s| &s.attributes["package"])
            == b.symbols.first().map(|s| &s.attributes["package"])
}
fn type_targets<'a>(
    snapshot: &Lookup<'a>,
    file: &'a ParsedFile,
    ty: &str,
    go_module: Option<&str>,
) -> Vec<&'a Symbol> {
    let (qualifier, name) = super::split_type(ty);
    let mut result: Vec<_> = snapshot
        .local(file, name)
        .filter(|s| matches!(s.kind.as_str(), "struct" | "trait" | "interface"))
        .collect();
    if file.language == "go" && qualifier.is_none() {
        result.extend(
            snapshot
                .directory(Path::new(&file.path).parent().unwrap_or(Path::new("")))
                .filter(|f| f.path != file.path && same_go_package(f, file))
                .flat_map(|f| snapshot.local(f, name))
                .filter(|s| matches!(s.kind.as_str(), "struct" | "interface")),
        );
    }
    for import in &file.imports {
        if import.local == name || qualifier == Some(import.local.as_str()) {
            result.extend(super::module_candidates(
                snapshot,
                file,
                import,
                if import.imported == "*" {
                    name
                } else {
                    &import.imported
                },
                go_module,
            ));
        }
    }
    result
}
pub(super) fn candidates<'a>(
    snapshot: &Lookup<'a>,
    file: &'a ParsedFile,
    r: &Reference,
    go_module: Option<&str>,
) -> Option<(Vec<&'a Symbol>, bool)> {
    if !matches!(file.language.as_str(), "go" | "rust") || r.kind != "CALLS" {
        return None;
    }
    let q = r.qualifier.as_deref()?;
    let scopes = owners(snapshot, snapshot.symbol(&r.source_id));
    let ty = if q == "self" {
        scopes
            .iter()
            .find_map(|s| s.attributes["receiver_type"].as_str())?
    } else {
        let binding = snapshot
            .local(file, q)
            .filter(|s| {
                s.attributes["binding"] == true
                    && in_scope(s, r)
                    && scopes
                        .iter()
                        .any(|o| s.owner_id.as_deref() == Some(&o.symbol_id))
            })
            .max_by_key(|s| s.attributes["scope_start"].as_u64().unwrap_or(0))?;
        binding.attributes["declared_type"].as_str()?
    };
    let mut types = type_targets(snapshot, file, ty, go_module);
    for scope in &scopes {
        if let Some(bounds) = scope.attributes["trait_bounds"][ty].as_array() {
            for bound in bounds.iter().filter_map(|b| b.as_str()) {
                types.extend(type_targets(snapshot, file, bound, go_module));
            }
        }
    }
    let dynamic = types
        .iter()
        .any(|s| matches!(s.kind.as_str(), "trait" | "interface"));
    let mut result = vec![];
    for method in snapshot
        .named(&file.language, &r.name)
        .filter(|s| s.attributes["receiver_type"].is_string())
    {
        let Some(f) = snapshot.file(&method.file_path) else {
            continue;
        };
        {
            let receiver = method.attributes["receiver_type"].as_str().unwrap_or("");
            if dynamic {
                if file.language == "rust" {
                    if let Some(trait_name) = method.attributes["implements_trait"].as_str() {
                        let implemented = type_targets(snapshot, f, trait_name, go_module);
                        if types
                            .iter()
                            .any(|t| implemented.iter().any(|i| i.symbol_id == t.symbol_id))
                        {
                            result.push(method);
                        }
                    }
                } else {
                    // Reject method sets whose explicit signatures cannot implement the interface.
                    // Remaining structural candidates are still uncertain, including a singleton.
                    for interface in types.iter().filter(|s| s.kind == "interface") {
                        let required: Vec<_> = snapshot
                            .children(&interface.symbol_id)
                            .filter(|s| s.kind == "method")
                            .collect();
                        if !required.is_empty()
                            && required.iter().all(|required| {
                                snapshot
                                    .directory(Path::new(&f.path).parent().unwrap_or(Path::new("")))
                                    .filter(|g| same_go_package(g, f))
                                    .flat_map(|g| snapshot.local(g, &required.name))
                                    .any(|s| {
                                        s.attributes["receiver_type"].as_str() == Some(receiver)
                                            && s.attributes["method_shape"]
                                                == required.attributes["method_shape"]
                                    })
                            })
                        {
                            result.push(method);
                            break;
                        }
                    }
                }
            } else if types.iter().any(|t| {
                t.name == receiver
                    && snapshot.file(&t.file_path).is_some_and(|decl| {
                        if file.language == "go" {
                            same_go_package(decl, f)
                        } else {
                            decl.path == f.path
                        }
                    })
            }) {
                result.push(method);
            }
        }
    }
    Some((result, dynamic))
}

// ---- TypeScript / JavaScript typed receivers ---------------------------------------------------
pub(super) enum Typed<'a> {
    /// Methods of the receiver's declared class/interface (and bases).
    Methods(Vec<&'a Symbol>),
    /// The receiver's declared type lives outside the repository (package or language builtin).
    External(String),
}
enum TypeBase {
    Builtin(String),
    Named(Option<String>, String),
    Unknown,
}
/// Reduce a TypeScript type annotation to the one nominal type a method call can target.
fn ts_base_type(annotation: &str) -> TypeBase {
    let t = annotation.trim().trim_start_matches("readonly ").trim();
    // Split a union/intersection at top level, ignoring null-ish members.
    let (mut depth, mut start, mut parts) = (0i32, 0usize, vec![]);
    for (i, c) in t.char_indices() {
        match c {
            '<' | '(' | '[' | '{' => depth += 1,
            '>' | ')' | ']' | '}' => depth -= 1,
            '|' | '&' if depth == 0 => {
                parts.push(&t[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&t[start..]);
    let parts: Vec<_> = parts
        .into_iter()
        .map(str::trim)
        .filter(|p| !p.is_empty() && !matches!(*p, "null" | "undefined" | "void"))
        .collect();
    if parts.len() != 1 {
        return TypeBase::Unknown;
    }
    let t = parts[0];
    if t.ends_with("[]") {
        return TypeBase::Builtin("Array".into());
    }
    if t.starts_with(['{', '(', '\'', '"', '`'])
        || t.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        return TypeBase::Unknown;
    }
    let head = t.split('<').next().unwrap_or(t).trim();
    if super::external::is_ts_builtin_type(head) {
        return TypeBase::Builtin(head.to_owned());
    }
    match head.rsplit_once('.') {
        Some((q, n)) => TypeBase::Named(Some(q.to_owned()), n.to_owned()),
        None => TypeBase::Named(None, head.to_owned()),
    }
}
enum Found<'a> {
    Types(Vec<&'a Symbol>),
    External(String),
    Nothing,
}
fn ts_type_targets<'a>(
    snapshot: &Lookup<'a>,
    file: &'a ParsedFile,
    qualifier: Option<&str>,
    name: &str,
    go_module: Option<&str>,
) -> Found<'a> {
    let is_type = |s: &&Symbol| matches!(s.kind.as_str(), "class" | "interface");
    let local: Vec<_> = if qualifier.is_none() {
        snapshot.local(file, name).filter(is_type).collect()
    } else {
        vec![]
    };
    if !local.is_empty() {
        return Found::Types(local);
    }
    for import in &file.imports {
        if import.local != name && Some(import.local.as_str()) != qualifier {
            continue;
        }
        let imported = if import.imported == "*" {
            name
        } else {
            &import.imported
        };
        let found: Vec<_> = super::module_candidates(snapshot, file, import, imported, go_module)
            .into_iter()
            .filter(is_type)
            .collect();
        if !found.is_empty() {
            return Found::Types(found);
        }
        let module = import.module.as_str();
        if !module.starts_with('.')
            && !module.starts_with('/')
            && super::module_files(snapshot, file, module, go_module).is_empty()
        {
            return Found::External(format!("package {}", module.trim_start_matches("node:")));
        }
    }
    Found::Nothing
}
/// Methods named `method` declared on `class` or inherited from its bases (bounded depth).
fn ts_methods<'a>(
    snapshot: &Lookup<'a>,
    class: &'a Symbol,
    method: &str,
    go_module: Option<&str>,
    depth: usize,
    seen: &mut Vec<String>,
    out: &mut Vec<&'a Symbol>,
) {
    if depth > 4 || seen.contains(&class.symbol_id) {
        return;
    }
    seen.push(class.symbol_id.clone());
    out.extend(
        snapshot
            .children(&class.symbol_id)
            .filter(|s| matches!(s.kind.as_str(), "method" | "function") && s.name == method),
    );
    if !out.is_empty() {
        return;
    }
    let Some(file) = snapshot.file(&class.file_path) else {
        return;
    };
    for base in file.references.iter().filter(|r| {
        matches!(r.kind.as_str(), "INHERITS" | "IMPLEMENTS") && r.source_id == class.symbol_id
    }) {
        let (q, n) = (base.qualifier.as_deref(), base.name.as_str());
        if let Found::Types(types) = ts_type_targets(snapshot, file, q, n, go_module) {
            for t in types {
                ts_methods(snapshot, t, method, go_module, depth + 1, seen, out);
            }
        }
    }
}
pub(super) fn typed_ts<'a>(
    snapshot: &Lookup<'a>,
    file: &'a ParsedFile,
    r: &Reference,
    go_module: Option<&str>,
) -> Option<Typed<'a>> {
    if !matches!(
        file.language.as_str(),
        "typescript" | "javascript" | "python"
    ) || r.kind != "CALLS"
    {
        return None;
    }
    let python = file.language == "python";
    let q = r.qualifier.as_deref()?;
    if !q
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '.'))
    {
        return None;
    }
    let scopes = owners(snapshot, snapshot.symbol(&r.source_id));
    let declared: String = if let Some(field) = q.strip_prefix("this.") {
        if field.contains('.') {
            return None;
        }
        let class = scopes.iter().find(|s| s.kind == "class")?;
        snapshot
            .local(file, field)
            .filter_map(|s| {
                let ty = s.attributes["declared_type"]
                    .as_str()
                    .or_else(|| s.attributes["initializer_type"].as_str())?;
                let owner = s.owner_id.as_deref()?;
                let own_field =
                    matches!(s.kind.as_str(), "field" | "property") && owner == class.symbol_id;
                // `constructor(private readonly svc: Service)` declares a property and a parameter.
                let param_property = s.kind == "variable"
                    && s.attributes["parameter"] == true
                    && snapshot.symbol(owner).is_some_and(|m| {
                        m.name == "constructor" && m.owner_id.as_deref() == Some(&class.symbol_id)
                    });
                (own_field || param_property).then_some(ty.to_owned())
            })
            .next()?
    } else if q == "super" {
        let class = scopes.iter().find(|s| s.kind == "class")?;
        let (mut out, mut seen) = (vec![], vec![class.symbol_id.clone()]);
        for base in file.references.iter().filter(|b| {
            matches!(b.kind.as_str(), "INHERITS" | "IMPLEMENTS") && b.source_id == class.symbol_id
        }) {
            if let Found::Types(types) = ts_type_targets(
                snapshot,
                file,
                base.qualifier.as_deref(),
                &base.name,
                go_module,
            ) {
                for t in types {
                    ts_methods(snapshot, t, &r.name, go_module, 0, &mut seen, &mut out);
                }
            }
        }
        return (!out.is_empty()).then_some(Typed::Methods(out));
    } else if q == "this" || (python && matches!(q, "self" | "cls")) {
        // A method of the enclosing class (arrow functions keep the lexical `this`).
        let class = scopes.iter().find(|s| s.kind == "class")?;
        let (mut out, mut seen) = (vec![], vec![]);
        ts_methods(snapshot, class, &r.name, go_module, 0, &mut seen, &mut out);
        return (!out.is_empty()).then_some(Typed::Methods(out));
    } else if !q.contains('.') {
        let binding = snapshot
            .local(file, q)
            .filter(|s| {
                s.attributes["binding"] == true
                    && in_scope(s, r)
                    && scopes
                        .iter()
                        .any(|o| s.owner_id.as_deref() == Some(&o.symbol_id))
            })
            .max_by_key(|s| s.attributes["scope_start"].as_u64().unwrap_or(0))?;
        binding.attributes["declared_type"]
            .as_str()
            .or_else(|| binding.attributes["initializer_type"].as_str())?
            .to_owned()
    } else {
        return None;
    };
    let base = if python {
        // Python annotations were reduced to one class name when the facts were extracted.
        match declared.rsplit_once('.') {
            Some((q, n)) => TypeBase::Named(Some(q.to_owned()), n.to_owned()),
            None => TypeBase::Named(None, declared.clone()),
        }
    } else {
        ts_base_type(&declared)
    };
    match base {
        TypeBase::Unknown => None,
        TypeBase::Builtin(name) => Some(Typed::External(format!("builtin type {name}"))),
        TypeBase::Named(qualifier, name) => {
            match ts_type_targets(snapshot, file, qualifier.as_deref(), &name, go_module) {
                Found::External(why) => Some(Typed::External(why)),
                Found::Nothing => None,
                Found::Types(types) => {
                    let (mut out, mut seen) = (vec![], vec![]);
                    for t in types {
                        ts_methods(snapshot, t, &r.name, go_module, 0, &mut seen, &mut out);
                    }
                    (!out.is_empty()).then_some(Typed::Methods(out))
                }
            }
        }
    }
}
