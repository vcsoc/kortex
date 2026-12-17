//! Explicit, repository-confined resolution inputs. No filesystem or build execution here.
use kortex_core::{Result, Snapshot};
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct ResolutionContext {
    pub go_module: Option<String>,
    /// Repository-relative target patterns, preserving declared fallback/ambiguity sets.
    pub ts_paths: Vec<(String, Vec<String>)>,
    pub ts_base_url: Option<String>,
    /// One entry per tsconfig/jsconfig, applied to files beneath its directory (nearest wins).
    pub ts_scopes: Vec<TsScope>,
    /// Workspace packages (`package.json` names) that live inside the repository.
    pub packages: Vec<WorkspacePackage>,
}
#[derive(Debug, Clone, Default)]
pub struct TsScope {
    /// Repository-relative directory of the tsconfig ("" for the root).
    pub dir: String,
    pub base_url: Option<String>,
    /// `paths` patterns with repository-relative targets.
    pub paths: Vec<(String, Vec<String>)>,
}
#[derive(Debug, Clone, Default)]
pub struct WorkspacePackage {
    pub name: String,
    pub dir: String,
    /// Repository-relative entry candidates without extension (extensions/index are probed).
    pub entries: Vec<String>,
}
impl ResolutionContext {
    /// Add one `tsconfig.json`/`jsconfig.json` located in `dir`, following `extends` through
    /// `read` (repository-relative path to contents). Child options override the parent's, and
    /// `paths` resolve against `baseUrl` when set, else against the config that declares them.
    pub fn add_tsconfig(
        &mut self,
        dir: &str,
        source: &str,
        read: &dyn Fn(&str) -> Option<String>,
    ) -> Result<()> {
        // (paths, directory of the declaring config, baseUrl, directory of its declaring config)
        let mut paths: Option<(serde_json::Value, String)> = None;
        let mut base: Option<(String, String)> = None;
        let (mut current_dir, mut current) = (dir.to_owned(), source.to_owned());
        for _ in 0..6 {
            let json: serde_json::Value = serde_json::from_str(&jsonc(&current))?;
            let options = &json["compilerOptions"];
            if paths.is_none() && options["paths"].is_object() {
                paths = Some((options["paths"].clone(), current_dir.clone()));
            }
            if base.is_none()
                && let Some(b) = options["baseUrl"].as_str()
            {
                base = Some((b.to_owned(), current_dir.clone()));
            }
            let Some(extends) = json["extends"].as_str() else {
                break;
            };
            // Package-style extends (`@tsconfig/node20`) are not repository files.
            if !extends.starts_with('.') {
                break;
            }
            let mut target = super::normalized(&Path::new(&current_dir).join(extends));
            let Some(mut path) = target.take() else { break };
            if !path.ends_with(".json") {
                path.push_str(".json");
            }
            let Some(next) = read(&path) else { break };
            current_dir = Path::new(&path)
                .parent()
                .map(super::normalized_str)
                .unwrap_or_default();
            current = next;
        }
        let base_dir = match &base {
            Some((b, from)) => super::normalized(&Path::new(from).join(b)),
            None => None,
        };
        let mut scope = TsScope {
            dir: dir.to_owned(),
            base_url: base_dir.clone(),
            paths: vec![],
        };
        if let Some((paths, declared_in)) = paths {
            let root = base_dir.clone().unwrap_or(declared_in);
            for (pattern, targets) in paths.as_object().into_iter().flatten().take(1024) {
                if pattern.matches('*').count() > 1 {
                    continue;
                }
                let targets = targets
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(64)
                    .filter_map(|v| {
                        let value = v.as_str()?;
                        (value.matches('*').count() <= 1)
                            .then(|| super::normalized(&Path::new(&root).join(value)))
                            .flatten()
                    })
                    .collect();
                scope.paths.push((pattern.clone(), targets));
            }
        }
        if scope.base_url.is_some() || !scope.paths.is_empty() {
            self.ts_scopes.push(scope);
        }
        Ok(())
    }
    /// Register a workspace package from its `package.json` in `dir`.
    pub fn add_package_json(&mut self, dir: &str, source: &str) {
        let Ok(json) = serde_json::from_str::<serde_json::Value>(source) else {
            return;
        };
        let Some(name) = json["name"].as_str().filter(|n| !n.is_empty()) else {
            return;
        };
        let join = |p: &str| super::normalized(&Path::new(dir).join(p.trim_start_matches("./")));
        // Declared entries first (build output maps back to sources), then conventional ones.
        let mut entries: Vec<String> = vec![];
        for key in ["source", "module", "types", "typings", "main"] {
            if let Some(v) = json[key].as_str() {
                let v = v.trim_start_matches("./");
                let mapped = ["dist/", "build/", "lib/", "out/"]
                    .iter()
                    .find_map(|d| v.strip_prefix(d))
                    .map(|rest| format!("src/{rest}"));
                for candidate in mapped.into_iter().chain([v.to_owned()]) {
                    let stem = candidate
                        .trim_end_matches(".d.ts")
                        .trim_end_matches(".js")
                        .trim_end_matches(".ts")
                        .trim_end_matches(".tsx")
                        .trim_end_matches(".mjs")
                        .trim_end_matches(".cjs")
                        .to_owned();
                    entries.extend(join(&stem));
                }
            }
        }
        for conventional in ["src/index", "index", "src/main", "lib/index"] {
            entries.extend(join(conventional));
        }
        entries.dedup();
        self.packages.push(WorkspacePackage {
            name: name.to_owned(),
            dir: dir.to_owned(),
            entries,
        });
    }
    /// Repository-relative candidates (no extension) for a bare import made from `file`.
    pub(super) fn alias_targets(
        &self,
        file: &str,
        module: &str,
        exists: &dyn Fn(&str) -> bool,
    ) -> Vec<String> {
        let ancestor = |dir: &str| dir.is_empty() || file.starts_with(&format!("{dir}/"));
        if let Some(scope) = self
            .ts_scopes
            .iter()
            .filter(|s| ancestor(&s.dir))
            .max_by_key(|s| s.dir.len())
        {
            let best = scope
                .paths
                .iter()
                .filter_map(|(pattern, targets)| {
                    if let Some((prefix, suffix)) = pattern.split_once('*') {
                        let value = module.strip_prefix(prefix)?.strip_suffix(suffix)?;
                        Some((
                            prefix.len(),
                            targets
                                .iter()
                                .map(|t| t.replace('*', value))
                                .collect::<Vec<_>>(),
                        ))
                    } else if pattern == module {
                        Some((usize::MAX, targets.clone()))
                    } else {
                        None
                    }
                })
                .max_by_key(|(rank, _)| *rank);
            if let Some((_, mapped)) = best {
                let present: Vec<_> = mapped.iter().filter(|t| exists(t)).cloned().collect();
                return if present.is_empty() { mapped } else { present };
            }
            if let Some(base) = &scope.base_url {
                let joined = format!("{base}/{module}");
                let joined = joined.trim_start_matches('/').to_owned();
                if exists(&joined) {
                    return vec![joined];
                }
            }
        }
        // Workspace packages: exact name or `name/subpath`.
        for package in &self.packages {
            let sub = if module == package.name {
                None
            } else if let Some(rest) = module.strip_prefix(&format!("{}/", package.name)) {
                Some(rest)
            } else {
                continue;
            };
            let candidates: Vec<String> = match sub {
                None => package.entries.clone(),
                Some(rest) => ["src", ""]
                    .iter()
                    .filter_map(|d| super::normalized(&Path::new(&package.dir).join(d).join(rest)))
                    .collect(),
            };
            let present: Vec<_> = candidates.iter().filter(|t| exists(t)).cloned().collect();
            if !present.is_empty() {
                return present;
            }
        }
        // Legacy single-config mappings.
        let legacy = self
            .ts_paths
            .iter()
            .filter_map(|(pattern, targets)| {
                if let Some((prefix, suffix)) = pattern.split_once('*') {
                    let value = module.strip_prefix(prefix)?.strip_suffix(suffix)?;
                    Some((
                        prefix.len(),
                        targets
                            .iter()
                            .map(|t| t.replace('*', value))
                            .collect::<Vec<_>>(),
                    ))
                } else if pattern == module {
                    Some((usize::MAX, targets.clone()))
                } else {
                    None
                }
            })
            .max_by_key(|(rank, _)| *rank);
        if let Some((_, mapped)) = legacy {
            return mapped;
        }
        if let Some(base) = &self.ts_base_url {
            let joined = format!("{base}/{module}");
            if exists(&joined) {
                return vec![joined];
            }
        }
        vec![]
    }
    pub fn with_tsconfig(mut self, source: &str) -> Result<Self> {
        let json: serde_json::Value = serde_json::from_str(&jsonc(source))?;
        if !json["extends"].is_null() {
            return Err(kortex_core::Error::new(
                "UNSUPPORTED_RESOLUTION_CONFIG",
                "tsconfig inheritance is not resolved; refusing to guess inherited baseUrl/path semantics",
                7,
            ));
        }
        let options = &json["compilerOptions"];
        let base = options["baseUrl"].as_str().unwrap_or(".");
        let Some(base) = super::normalized(Path::new(base)) else {
            return Ok(self);
        };
        self.ts_base_url = options["baseUrl"].as_str().map(|_| base.clone());
        if let Some(paths) = options["paths"].as_object() {
            for (pattern, targets) in paths.iter().take(1024) {
                if pattern.matches('*').count() > 1 {
                    continue;
                }
                let targets = targets
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(64)
                    .filter_map(|v| {
                        let value = v.as_str()?;
                        if value.matches('*').count() > 1 {
                            return None;
                        }
                        super::normalized(&Path::new(&base).join(value))
                    })
                    .collect();
                self.ts_paths.push((pattern.clone(), targets));
            }
        }
        Ok(self)
    }
}
/// Trusted compatibility oracle; no aggregate resource policy is enforced.
pub fn resolve_with_context(
    snapshot: &Snapshot,
    context: &ResolutionContext,
) -> Vec<kortex_core::Edge> {
    resolve_context_impl(snapshot, context, None)
        .expect("unbounded resolution has no admission failures")
}
pub fn resolve_bounded_with_context(
    snapshot: &Snapshot,
    context: &ResolutionContext,
    limits: &super::ResolutionLimits,
) -> Result<Vec<kortex_core::Edge>> {
    resolve_context_impl(snapshot, context, Some(limits))
}
fn resolve_context_impl(
    snapshot: &Snapshot,
    context: &ResolutionContext,
    limits: Option<&super::ResolutionLimits>,
) -> Result<Vec<kortex_core::Edge>> {
    let mut budget = super::bounds::Budget::new(limits);
    let known: std::collections::HashSet<&str> =
        snapshot.files.iter().map(|f| f.path.as_str()).collect();
    // A mapped target exists when the file itself, an extension variant or a directory index is indexed.
    let exists = |t: &str| {
        known.contains(t)
            || ["ts", "tsx", "js", "jsx", "mjs", "cjs", "d.ts"]
                .iter()
                .any(|e| {
                    known.contains(format!("{t}.{e}").as_str())
                        || known.contains(format!("{t}/index.{e}").as_str())
                })
    };
    // No transformed semantic input means the original immutable facts are sufficient.
    // This avoids cloning the entire graph for Python/Rust/Go/P1 and plain relative JS imports.
    if (context.ts_paths.is_empty()
        && context.ts_base_url.is_none()
        && context.ts_scopes.is_empty()
        && context.packages.is_empty())
        || !snapshot
            .files
            .iter()
            .any(|f| matches!(f.language.as_str(), "javascript" | "typescript"))
    {
        return super::resolve_impl(snapshot, context.go_module.as_deref(), &mut budget);
    }
    let mut fact_bytes = 0usize;
    if let Some(limits) = limits {
        for file in &snapshot.files {
            let mut size = super::bounds::Counter::default();
            serde_json::to_writer(&mut size, file)?;
            fact_bytes = super::bounds::reserve(
                "alias workspace JSON bytes",
                fact_bytes,
                size.0,
                limits.max_fact_bytes,
            )?;
        }
    }
    // Resolution reads only repo_id and immutable parse facts, never previous resolved edges.
    let mut facts = Snapshot {
        repo_id: snapshot.repo_id.clone(),
        files: snapshot.files.clone(),
        ..Default::default()
    };
    let mut import_count = snapshot
        .files
        .iter()
        .filter(|f| !matches!(f.language.as_str(), "javascript" | "typescript"))
        .map(|f| f.imports.len())
        .sum::<usize>();
    for file in &mut facts.files {
        if !matches!(file.language.as_str(), "javascript" | "typescript") {
            continue;
        }
        let parent = Path::new(&file.path).parent().unwrap_or(Path::new(""));
        let up = "../".repeat(parent.components().count());
        let mut imports = vec![];
        let mut scopes = vec![];
        let mut spans = vec![];
        for (index, import) in file.imports.iter().enumerate() {
            let mut targets = vec![];
            if !import.module.starts_with('.') && !import.module.starts_with('/') {
                // Mapped to repository files where a tsconfig alias, baseUrl or workspace package
                // applies; otherwise the specifier is left bare (an external package).
                targets = context.alias_targets(&file.path, &import.module, &|t| exists(t));
            }
            if targets.is_empty() {
                targets.push(import.module.clone());
            }
            for target in targets {
                if let Some(limits) = limits {
                    import_count = super::bounds::reserve(
                        "transformed imports",
                        import_count,
                        1,
                        limits.max_imports,
                    )?;
                    let mut size = super::bounds::Counter::default();
                    // Substitute borrowed module JSON in the original import's exact size.
                    serde_json::to_writer(&mut size, import)?;
                    let mut old_module = super::bounds::Counter::default();
                    serde_json::to_writer(&mut old_module, &import.module)?;
                    size.0 -= old_module.0;
                    serde_json::to_writer(&mut size, &target)?;
                    serde_json::to_writer(
                        &mut size,
                        file.import_scopes
                            .get(index)
                            .map(String::as_str)
                            .unwrap_or(""),
                    )?;
                    serde_json::to_writer(
                        &mut size,
                        file.import_spans.get(index).unwrap_or(&Default::default()),
                    )?;
                    let prefix = if target != import.module {
                        2 + up.len()
                    } else {
                        0
                    };
                    let payload = super::bounds::reserve(
                        "alias workspace JSON bytes",
                        size.0,
                        prefix + 3, // conservatively reserve a comma in each output array
                        limits.max_fact_bytes,
                    )?;
                    fact_bytes = super::bounds::reserve(
                        "alias workspace JSON bytes",
                        fact_bytes,
                        payload,
                        limits.max_fact_bytes,
                    )?;
                }
                let mut mapped = import.clone();
                if target != import.module {
                    mapped.module = format!("./{up}{target}");
                }
                imports.push(mapped);
                scopes.push(file.import_scopes.get(index).cloned().unwrap_or_default());
                spans.push(file.import_spans.get(index).cloned().unwrap_or_default());
            }
        }
        file.imports = imports;
        file.import_scopes = scopes;
        file.import_spans = spans;
    }
    super::resolve_impl(&facts, context.go_module.as_deref(), &mut budget)
}
// JSONC comments/trailing commas are handled with a string-aware scanner, not regular expressions.
fn jsonc(source: &str) -> String {
    let mut bytes = source.as_bytes().to_vec();
    let mut i = 0;
    let mut quoted = false;
    while i < bytes.len() {
        if quoted {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                quoted = false;
            }
        } else if bytes[i] == b'"' {
            quoted = true;
        } else if bytes.get(i..i + 2) == Some(b"//") {
            while i < bytes.len() && bytes[i] != b'\n' {
                bytes[i] = b' ';
                i += 1;
            }
            continue;
        } else if bytes.get(i..i + 2) == Some(b"/*") {
            bytes[i] = b' ';
            bytes[i + 1] = b' ';
            i += 2;
            while i < bytes.len() {
                if bytes.get(i..i + 2) == Some(b"*/") {
                    bytes[i] = b' ';
                    bytes[i + 1] = b' ';
                    i += 2;
                    break;
                }
                if bytes[i] != b'\n' {
                    bytes[i] = b' ';
                }
                i += 1;
            }
            continue;
        }
        i += 1;
    }
    quoted = false;
    i = 0;
    while i < bytes.len() {
        if quoted {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                quoted = false;
            }
        } else if bytes[i] == b'"' {
            quoted = true;
        } else if bytes[i] == b',' {
            let next = bytes[i + 1..]
                .iter()
                .copied()
                .find(|b| !b.is_ascii_whitespace());
            if matches!(next, Some(b'}' | b']')) {
                bytes[i] = b' ';
            }
        }
        i += 1;
    }
    String::from_utf8(bytes).unwrap_or_default()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jsonc_aliases_preserve_strings_and_confine_targets() {
        let context=ResolutionContext::default().with_tsconfig(r#"{//λ
            "compilerOptions":{"baseUrl":"src","paths":{"@ok/*":["lib/*"],"@escape/*":["../../../outside/*"]},},
            "url":"https://example.invalid//not-a-comment",
        }"#).unwrap();
        assert!(
            context
                .ts_paths
                .iter()
                .any(|(p, t)| p == "@ok/*" && t == &["src/lib/*"])
        );
        assert!(
            context
                .ts_paths
                .iter()
                .find(|(p, _)| p == "@escape/*")
                .unwrap()
                .1
                .is_empty()
        );
        assert!(
            ResolutionContext::default()
                .with_tsconfig("{broken")
                .is_err()
        );
        assert!(
            ResolutionContext::default()
                .with_tsconfig(
                    r#"{"extends":"./base.json","compilerOptions":{"paths":{"x":["wrong"]}}}"#
                )
                .is_err()
        );
    }
}
