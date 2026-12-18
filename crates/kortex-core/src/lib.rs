//! Shared public domain model. Coordinates are 1-based UTF-8 byte columns.
mod control;
pub use control::RequestControl;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, thiserror::Error)]
#[error("{code}: {message}")]
pub struct Error {
    pub code: &'static str,
    pub message: String,
    pub exit: i32,
}
impl Error {
    pub fn new(code: &'static str, message: impl Into<String>, exit: i32) -> Self {
        Self {
            code,
            message: message.into(),
            exit,
        }
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::new("IO_ERROR", e.to_string(), 1)
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::new("INVALID_JSON", e.to_string(), 2)
    }
}
pub fn hash(value: impl AsRef<[u8]>) -> String {
    blake3::hash(value.as_ref()).to_hex().to_string()
}
pub fn id(parts: &[&str]) -> String {
    let mut h = blake3::Hasher::new();
    for p in parts {
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    h.finalize().to_hex().to_string()
}
/// A 128-bit identifier (32 hex characters) for symbols, files and relationships. Half the length of
/// [`id`], which matters because a large graph stores three of these in every one of millions of
/// relationships. Repository and generation identifiers keep the full 256-bit [`id`].
pub fn short_id(parts: &[&str]) -> String {
    let mut full = id(parts);
    full.truncate(32);
    full
}
/// Whether a per-file diagnostic means information was lost. A call whose target is computed at
/// run time ("dynamic callee unsupported") and a deliberately skipped build artefact are normal
/// facts about the code, not gaps in the index, so they do not make an answer "partial".
pub fn diagnostic_loses_data(diagnostic: &str) -> bool {
    !(diagnostic.ends_with(": dynamic callee unsupported")
        || diagnostic.contains(": SQL dialect syntax not fully read")
        || diagnostic.contains("dynamic SQL are not evaluated")
        || diagnostic.contains("sourced-file evaluation are not executed")
        || diagnostic.starts_with("generated file not indexed"))
}
pub fn public_path(path: &Path) -> String {
    #[cfg(not(windows))]
    {
        path.to_string_lossy().into_owned()
    }
    #[cfg(windows)]
    {
        let normalized = path.to_string_lossy().replace('\\', "/");
        if let Some(unc) = normalized.strip_prefix("//?/UNC/") {
            format!("//{unc}")
        } else {
            normalized
                .strip_prefix("//?/")
                .unwrap_or(&normalized)
                .to_owned()
        }
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Span {
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_line: usize,
    pub start_col: usize,
    pub end_line: usize,
    pub end_col: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Symbol {
    pub symbol_id: String,
    pub symbol_revision_id: String,
    pub repo_id: String,
    pub kind: String,
    pub language: String,
    pub name: String,
    pub qualified_name: String,
    pub file_path: String,
    pub span: Span,
    pub signature: String,
    pub visibility: String,
    pub attributes: serde_json::Value,
    pub content_hash: String,
    pub doc_comment: Option<String>,
    pub owner_id: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Reference {
    pub source_id: String,
    pub name: String,
    pub qualifier: Option<String>,
    pub span: Span,
    pub kind: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Import {
    pub local: String,
    pub module: String,
    pub imported: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParsedFile {
    pub path: String,
    pub language: String,
    pub content_hash: String,
    pub size_bytes: usize,
    pub symbols: Vec<Symbol>,
    pub references: Vec<Reference>,
    pub imports: Vec<Import>,
    #[serde(default)]
    pub import_scopes: Vec<String>,
    #[serde(default)]
    pub import_spans: Vec<Span>,
    pub diagnostics: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Edge {
    pub id: String,
    pub repo_id: String,
    pub source_id: String,
    pub target_id: Option<String>,
    pub kind: String,
    pub source_span: Span,
    pub resolution: String,
    pub confidence: f64,
    pub resolver: String,
    pub evidence: String,
    pub candidates: Vec<String>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub repo_id: String,
    pub root: String,
    pub generation_id: String,
    pub git_head: Option<String>,
    pub config_hash: String,
    pub grammar_hash: String,
    #[serde(default)]
    pub resolution_hash: String,
    pub files: Vec<ParsedFile>,
    pub edges: Vec<Edge>,
    pub diagnostics: Vec<String>,
    /// Function-local bindings (parameters and variables declared inside a function), by file path,
    /// each with its position in the file's symbol list. They are needed to resolve calls and
    /// references while indexing, but they are not part of the graph: the graph keeps declarations
    /// and module-level variables only, which on a large repository is the difference between 330k
    /// and 900k symbols. They are kept here so a later incremental index can restore them and get
    /// exactly the same resolution as a full one.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub locals: std::collections::BTreeMap<String, Vec<(usize, Symbol)>>,
    /// Lookup tables derived from this snapshot on first use. Not part of the data: never
    /// serialised, copied or compared.
    #[serde(skip)]
    pub memo: Memo,
}

const FUNCTION_LIKE: &[&str] = &[
    "function",
    "method",
    "constructor",
    "lambda",
    "closure",
    "arrow_function",
    "generator",
];

impl Snapshot {
    /// Move function-local bindings (parameters, and variables declared inside a function) out of
    /// the graph into [`Snapshot::locals`], and drop every relationship that touches one. Call this
    /// after resolution. Returns how many bindings and relationships were removed.
    pub fn split_locals(&mut self) -> (usize, usize) {
        let mut local_ids = std::collections::HashSet::new();
        // Each binding's enclosing symbol, to re-attach what a binding itself reaches out to.
        let mut owners: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        for file in &mut self.files {
            let kinds: std::collections::HashMap<&str, &str> = file
                .symbols
                .iter()
                .map(|s| (s.symbol_id.as_str(), s.kind.as_str()))
                .collect();
            let is_local = |s: &Symbol| {
                s.kind == "variable"
                    && (s.attributes["parameter"] == true
                        || s.owner_id
                            .as_deref()
                            .and_then(|o| kinds.get(o))
                            .is_some_and(|k| FUNCTION_LIKE.contains(k)))
            };
            let flags: Vec<bool> = file.symbols.iter().map(is_local).collect();
            if !flags.iter().any(|f| *f) {
                continue;
            }
            let mut kept = Vec::with_capacity(file.symbols.len());
            let mut moved = Vec::new();
            for (index, (symbol, local)) in std::mem::take(&mut file.symbols)
                .into_iter()
                .zip(flags)
                .enumerate()
            {
                if local {
                    local_ids.insert(symbol.symbol_id.clone());
                    if let Some(owner) = &symbol.owner_id {
                        owners.insert(symbol.symbol_id.clone(), owner.clone());
                    }
                    moved.push((index, symbol));
                } else {
                    kept.push(symbol);
                }
            }
            file.symbols = kept;
            self.locals.insert(file.path.clone(), moved);
        }
        let before = self.edges.len();
        let owner_of = |id: &str| -> Option<String> {
            let mut current = id.to_owned();
            for _ in 0..64 {
                let owner = owners.get(&current)?.clone();
                if !local_ids.contains(&owner) {
                    return Some(owner);
                }
                current = owner;
            }
            None
        };
        let mut kept = Vec::with_capacity(self.edges.len());
        let mut seen = std::collections::HashSet::new();
        for mut edge in std::mem::take(&mut self.edges) {
            if edge
                .target_id
                .as_ref()
                .is_some_and(|t| local_ids.contains(t))
            {
                continue; // a use of a local: not a relationship between declarations
            }
            if local_ids.contains(&edge.source_id) {
                // What a local's initialiser calls or references is attributed to its function.
                match owner_of(&edge.source_id) {
                    Some(owner) => {
                        edge.id = short_id(&[
                            &edge.repo_id,
                            &owner,
                            edge.target_id.as_deref().unwrap_or(""),
                            &edge.kind,
                            &edge.source_span.start_byte.to_string(),
                            &edge.evidence,
                        ]);
                        edge.source_id = owner;
                    }
                    None => continue,
                }
            }
            if seen.insert(edge.id.clone()) {
                kept.push(edge);
            }
        }
        self.edges = kept;
        (local_ids.len(), before.saturating_sub(self.edges.len()))
    }

    /// Put the bindings of every file back into its symbol list at their original positions, so
    /// resolution sees exactly what it saw after parsing. The inverse of [`Snapshot::split_locals`].
    pub fn restore_locals(&mut self) {
        let mut locals = std::mem::take(&mut self.locals);
        for file in &mut self.files {
            if let Some(moved) = locals.remove(&file.path) {
                for (index, symbol) in moved {
                    file.symbols.insert(index.min(file.symbols.len()), symbol);
                }
            }
        }
    }
}

/// Derived, lazily built lookup tables for one loaded snapshot (symbol-id index, graph
/// adjacency). They exist so that repeated questions about a large snapshot cost a hash lookup
/// instead of a scan of millions of records.
#[derive(Default)]
pub struct Memo {
    inner: std::sync::Mutex<MemoInner>,
}
#[derive(Default)]
struct MemoInner {
    symbols: Option<std::sync::Arc<SymbolIndex>>,
    cached: Vec<(String, std::sync::Arc<dyn std::any::Any + Send + Sync>)>,
}
struct SymbolIndex {
    files: usize,
    symbols: usize,
    map: std::collections::HashMap<String, (u32, u32)>,
}
impl Clone for Memo {
    fn clone(&self) -> Self {
        Self::default() // a copy may be edited, so it starts without derived data
    }
}
impl std::fmt::Debug for Memo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Memo")
    }
}
impl Memo {
    /// Return the cached value for `key`, building it with `build` the first time. Callers put
    /// everything the value depends on (for example the edge count) into the key. A failed build
    /// caches nothing.
    pub fn try_cached<T: std::any::Any + Send + Sync, E>(
        &self,
        key: &str,
        build: impl FnOnce() -> std::result::Result<T, E>,
    ) -> std::result::Result<std::sync::Arc<T>, E> {
        {
            let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((_, v)) = inner.cached.iter().find(|(k, _)| k == key)
                && let Ok(v) = v.clone().downcast::<T>()
            {
                return Ok(v);
            }
        }
        let built = std::sync::Arc::new(build()?); // built outside the lock: it can be slow
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if inner.cached.len() >= 6 {
            inner.cached.remove(0);
        }
        inner.cached.push((key.to_owned(), built.clone()));
        Ok(built)
    }
}
impl Memo {
    /// As [`Memo::try_cached`] for builds that cannot fail.
    pub fn cached<T: std::any::Any + Send + Sync>(
        &self,
        key: &str,
        build: impl FnOnce() -> T,
    ) -> std::sync::Arc<T> {
        match self.try_cached::<T, std::convert::Infallible>(key, || Ok(build())) {
            Ok(v) => v,
            Err(never) => match never {},
        }
    }
}
impl Snapshot {
    pub fn symbols(&self) -> impl Iterator<Item = &Symbol> {
        self.files.iter().flat_map(|f| &f.symbols)
    }
    fn symbol_total(&self) -> usize {
        self.files.iter().map(|f| f.symbols.len()).sum()
    }
    /// The symbol with this id (first in file order if ids repeat). Hash lookup after the first
    /// call; falls back to a scan if the snapshot was edited after the table was built.
    pub fn symbol(&self, id: &str) -> Option<&Symbol> {
        let index = {
            let mut inner = self.memo.inner.lock().unwrap_or_else(|p| p.into_inner());
            match &inner.symbols {
                Some(index) if index.files == self.files.len() => index.clone(),
                _ => {
                    let mut map = std::collections::HashMap::new();
                    let mut total = 0usize;
                    for (f, file) in self.files.iter().enumerate() {
                        for (s, symbol) in file.symbols.iter().enumerate() {
                            total += 1;
                            map.entry(symbol.symbol_id.clone())
                                .or_insert((f as u32, s as u32));
                        }
                    }
                    let index = std::sync::Arc::new(SymbolIndex {
                        files: self.files.len(),
                        symbols: total,
                        map,
                    });
                    inner.symbols = Some(index.clone());
                    index
                }
            }
        };
        if let Some(&(f, s)) = index.map.get(id) {
            if let Some(symbol) = self
                .files
                .get(f as usize)
                .and_then(|file| file.symbols.get(s as usize))
                && symbol.symbol_id == id
            {
                return Some(symbol);
            }
        } else if index.symbols == self.symbol_total() {
            return None; // not present, and nothing was added since the table was built
        }
        self.symbols().find(|s| s.symbol_id == id)
    }
}
/// Print how long a step took when `KORTEX_TRACE` is set (performance debugging; otherwise free).
pub fn trace(label: &str, started: std::time::Instant) {
    if std::env::var_os("KORTEX_TRACE").is_some() {
        eprintln!("trace: {label}: {:.2}s", started.elapsed().as_secs_f64());
    }
}
/// Print a one-line note when `KORTEX_TRACE` is set.
pub fn trace_note(note: &str) {
    if std::env::var_os("KORTEX_TRACE").is_some() {
        eprintln!("trace: {note}");
    }
}
pub const PARSER_VERSION: &str = "tree-sitter-0.25-kortex-17";
/// Diagnostic prefix for a discovered file excluded from the index by resource limits.
/// Such files keep path and content hash (exact freshness) but carry no facts.
pub const SKIPPED_DIAGNOSTIC: &str = "resource budget: file not indexed";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_path_encoding() {
        #[cfg(not(windows))]
        assert_eq!(
            public_path(Path::new("literal\\name.py")),
            "literal\\name.py"
        );
        #[cfg(windows)]
        {
            assert_eq!(
                public_path(Path::new(r"\\?\C:\source\main.rs")),
                "C:/source/main.rs"
            );
            assert_eq!(
                public_path(Path::new(r"\\?\UNC\host\share\main.rs")),
                "//host/share/main.rs"
            );
        }
    }
    #[test]
    fn identity_is_delimited() {
        assert_ne!(id(&["ab", "c"]), id(&["a", "bc"]));
        assert_eq!(id(&["x"]), id(&["x"]));
    }
}

#[cfg(test)]
mod memo_tests {
    use super::*;
    fn symbol(id: &str) -> Symbol {
        serde_json::from_value(serde_json::json!({
            "symbol_id": id, "symbol_revision_id": "", "repo_id": "", "kind": "function", "language": "python",
            "name": id, "qualified_name": id, "file_path": "a.py",
            "span": {"start_byte":0,"end_byte":0,"start_line":1,"start_col":0,"end_line":1,"end_col":0},
            "signature": "", "visibility": "", "attributes": null, "content_hash": "", "doc_comment": null, "owner_id": null
        }))
        .unwrap()
    }
    fn file(symbols: Vec<Symbol>) -> ParsedFile {
        ParsedFile {
            path: "a.py".into(),
            language: "python".into(),
            content_hash: String::new(),
            size_bytes: 0,
            symbols,
            references: vec![],
            imports: vec![],
            import_scopes: vec![],
            import_spans: vec![],
            diagnostics: vec![],
        }
    }
    #[test]
    fn symbol_lookup_is_indexed_and_follows_later_edits() {
        let mut snapshot = Snapshot {
            files: vec![file(vec![symbol("one"), symbol("two")])],
            ..Default::default()
        };
        assert_eq!(
            snapshot.symbol("two").map(|s| s.symbol_id.as_str()),
            Some("two")
        );
        assert!(snapshot.symbol("three").is_none());
        // Edited after the table was built: a new symbol must still be found, a removed one must not.
        snapshot.files[0].symbols.push(symbol("three"));
        assert!(snapshot.symbol("three").is_some());
        snapshot.files[0].symbols.remove(0);
        assert!(snapshot.symbol("one").is_none());
        assert!(snapshot.symbol("two").is_some());
        // A clone starts without derived data and stays correct.
        assert!(snapshot.clone().symbol("two").is_some());
    }
    #[test]
    fn failed_cache_builds_are_not_kept() {
        let memo = Memo::default();
        assert!(
            memo.try_cached::<u32, &str>("k", || Err("deadline"))
                .is_err()
        );
        assert_eq!(*memo.try_cached::<u32, &str>("k", || Ok(7)).unwrap(), 7);
        assert_eq!(
            *memo.cached("k", || 9u32),
            7,
            "the first successful build wins"
        );
    }
}
