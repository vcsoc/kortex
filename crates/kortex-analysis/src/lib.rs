//! Shared application services used by CLI and MCP. No transport-specific semantics.
mod changes;
mod codegraph;
mod communities;
mod contracts;
mod docs;
mod execution;
mod flows;
mod intelligence;
#[cfg(test)]
mod intelligence_tests;
pub mod meaning;
#[cfg(test)]
mod meaning_tests;
mod read_service;
mod risk;
mod rules;
mod test_map;
pub use read_service::ReadService;

#[cfg(test)]
mod read_query_tests;
#[cfg(test)]
mod read_service_tests;
pub use contracts::{input_schema, response_schema};
#[cfg(test)]
mod changes_tests;
#[cfg(all(test, feature = "local-embeddings"))]
mod local_query_tests;
#[cfg(test)]
mod selection_tests;

use kortex_config::Config;
use kortex_core::{Error, RequestControl, Result, Snapshot, Symbol, hash};
use kortex_graph::{Direction, Limits};
use kortex_storage::{Store, registry::Registry};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

// Unsupported non-source files are routinely skipped; every other discovery
// diagnostic may indicate that source evidence is missing.
/// Status payload from recorded generation metadata: exact counts, bounded diagnostic samples.
/// `integrity` is `None` when the bounded quick check was deferred by its time budget.
pub(crate) fn status_data(
    meta: &kortex_storage::SnapshotMetadata,
    integrity: Option<String>,
) -> Value {
    let (integrity, check) = match integrity {
        Some(result) => (result, "quick"),
        None => (
            "deferred: run `kortex doctor` for a full check".to_owned(),
            "deferred",
        ),
    };
    let sample = kortex_storage::STATUS_DIAGNOSTIC_SAMPLE;
    let parser_count = meta.parser_diagnostic_count.unwrap_or_default();
    json!({"root":meta.root,"files":meta.file_count,"skipped_files":meta.skipped_files,"symbols":meta.symbol_count,"edges":meta.edge_count,"git_head":meta.git_head,"diagnostics":meta.diagnostics.iter().take(sample).collect::<Vec<_>>(),"diagnostic_count":meta.diagnostics.len(),"parser_diagnostics":meta.parser_diagnostics_sample,"parser_diagnostic_count":parser_count,"diagnostics_truncated":meta.diagnostics.len() > sample || parser_count > sample,"integrity":integrity,"integrity_check":check})
}
fn discovery_diagnostic_is_partial(diagnostic: &str) -> bool {
    !diagnostic.ends_with(": unsupported language")
}

/// Symbols by hash of their name and qualified name, so that resolving a name is a lookup instead of a
/// scan of every symbol (about a second on a 570,000-symbol graph, and done more than once per question).
struct NameIndex {
    entries: Vec<(u64, u32, u32)>,
}
impl NameIndex {
    fn key(text: &str) -> u64 {
        // FNV-1a: stable, no allocation. Collisions are harmless because every hit is compared again.
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for b in text.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }
    fn build(snapshot: &Snapshot) -> Self {
        let mut entries = Vec::new();
        for (f, file) in snapshot.files.iter().enumerate() {
            for (s, symbol) in file.symbols.iter().enumerate() {
                entries.push((Self::key(&symbol.name), f as u32, s as u32));
                if symbol.qualified_name != symbol.name {
                    entries.push((Self::key(&symbol.qualified_name), f as u32, s as u32));
                }
            }
        }
        entries.sort_unstable();
        Self { entries }
    }
    fn lookup(&self, text: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
        let key = Self::key(text);
        let start = self.entries.partition_point(|e| e.0 < key);
        self.entries[start..]
            .iter()
            .take_while(move |e| e.0 == key)
            .map(|e| (e.1 as usize, e.2 as usize))
    }
}

pub struct Service {
    pub root: PathBuf,
    pub config: Config,
    pub store: Store,
    pub snapshot: Snapshot,
}
pub fn select_repo(selector: Option<&str>) -> Result<PathBuf> {
    if let Some(s) = selector {
        let p = Path::new(s);
        if p.is_dir() {
            return kortex_repo::root(p);
        }
        for (id, root, _) in Registry::open()?.list()? {
            if id == s {
                return kortex_repo::root(Path::new(&root));
            }
        }
        return Err(Error::new("REPO_NOT_FOUND", s, 3));
    }
    let current = std::env::current_dir()?;
    for ancestor in current.ancestors() {
        if ancestor.join(".kortex/index.db").is_file() {
            return kortex_repo::root(ancestor);
        }
    }
    let repos = Registry::open()?.list()?;
    if repos.len() == 1 {
        return kortex_repo::root(Path::new(&repos[0].1));
    }
    Err(Error::new(
        if repos.is_empty() {
            "REPO_NOT_FOUND"
        } else {
            "AMBIGUOUS_REPO"
        },
        "select a repository explicitly with --repo or repo input",
        if repos.is_empty() { 3 } else { 4 },
    ))
}
pub fn list_repos() -> Result<Value> {
    collect_repos(None)
}
fn collect_repos(deadline: Option<Instant>) -> Result<Value> {
    let mut items = vec![];
    for (repo_id, root, generation_id) in Registry::open()?.list()? {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            return Err(Error::new(
                "QUERY_TIMEOUT",
                "registry freshness enumeration exceeded deadline",
                9,
            ));
        }
        let status = Service::open_registered(&repo_id, Path::new(&root), None)
            .and_then(|s| s.freshness())
            .unwrap_or_else(|_| "unavailable".into());
        items.push(json!({"repo_id":repo_id,"root":root,"generation_id":generation_id,"index_status":status}));
    }
    Ok(json!({"schema_version":"1.0","data":{"items":items},"partial":false,"truncated":false}))
}
/// Bounded registry API. The old `list_repos` remains an unpaged compatibility adapter.
pub fn list_repos_page(args: &Value) -> Result<Value> {
    contracts::validate_input("list_repos", args)?;
    let started = Instant::now();
    let deadline =
        started + std::time::Duration::from_millis(number(args, "timeout_ms", 10000)? as u64);
    let all = collect_repos(Some(deadline))?;
    let fingerprint = hash(serde_json::to_vec(&all["data"]["items"])?);
    let offset = match args.get("cursor").filter(|v| !v.is_null()) {
        None => 0,
        Some(value) => {
            let token = value
                .as_str()
                .ok_or_else(|| Error::new("INVALID_CURSOR", "expected cursor string", 2))?;
            let parts: Vec<_> = token.split('.').collect();
            if parts.len() != 3 || parts[0] != "kr1" || parts[1] != fingerprint {
                return Err(Error::new(
                    "INVALID_CURSOR",
                    "repository list changed; restart pagination",
                    2,
                ));
            }
            parts[2]
                .parse::<usize>()
                .map_err(|_| Error::new("INVALID_CURSOR", "invalid registry offset", 2))?
        }
    };
    if offset > 100_000 {
        return Err(Error::new(
            "INVALID_CURSOR",
            "registry offset exceeds policy",
            2,
        ));
    }
    let limit = number(args, "limit", 20)?;
    let items = all["data"]["items"].as_array().unwrap();
    let page: Vec<_> = items.iter().skip(offset).take(limit).cloned().collect();
    let more = items.len() > offset.saturating_add(page.len());
    let cursor = more.then(|| format!("kr1.{fingerprint}.{}", offset + page.len()));
    let result = json!({"schema_version":"1.0","request_id":hash(format!("registry-{}",SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos())),"repo_id":null,"generation_id":null,"index_status":"unavailable","data":{"schema_version":"1.0","operation":"list_repos","items":page},"page":{"next_cursor":cursor},"partial":false,"truncated":false,"warnings":[],"timing_ms":started.elapsed().as_millis()});
    if started.elapsed().as_millis() >= number(args, "timeout_ms", 10000)? as u128 {
        return Err(Error::new(
            "QUERY_TIMEOUT",
            "registry enumeration exceeded deadline",
            9,
        ));
    }
    if serde_json::to_vec(&result)?.len() > number(args, "max_response_bytes", 262144)? {
        return Err(Error::new(
            "RESPONSE_BUDGET",
            "registry page exceeds byte budget; reduce limit",
            7,
        ));
    }
    Ok(result)
}
/// Resolve configuration without opening index storage, including for corrupt-index repair.
/// Registered identities retain their recorded origin and cannot be redirected by configuration.
pub fn resolve_selection(
    selector: Option<&str>,
    config_path: Option<&Path>,
) -> Result<(PathBuf, Config)> {
    if let Some(selector) = selector {
        if Path::new(selector).is_dir() {
            return resolve_path_selection(Path::new(selector), config_path);
        }
        let row = Registry::open()?
            .list()?
            .into_iter()
            .find(|row| row.0 == selector)
            .ok_or_else(|| Error::new("REPO_NOT_FOUND", selector, 3))?;
        return resolve_registered_selection(&row.0, Path::new(&row.1), config_path);
    }
    let current = std::env::current_dir()?;
    for ancestor in current.ancestors() {
        if ancestor.join(".kortex/index.db").is_file() {
            // Prefer the registry selection of this exact index, not a guessed ancestor config.
            let root = ancestor.canonicalize()?;
            let repo_id = kortex_core::id(&["repository", &kortex_core::public_path(&root)]);
            if Registry::open()?.list()?.iter().any(|row| row.0 == repo_id) {
                return resolve_registered_selection(&repo_id, &root, config_path);
            }
            return resolve_path_selection(ancestor, config_path);
        }
    }
    let rows = Registry::open()?.list()?;
    if let [row] = rows.as_slice() {
        return resolve_registered_selection(&row.0, Path::new(&row.1), config_path);
    }
    Err(Error::new(
        if rows.is_empty() {
            "REPO_NOT_FOUND"
        } else {
            "AMBIGUOUS_REPO"
        },
        "select a repository explicitly with --repo or repo input",
        if rows.is_empty() { 3 } else { 4 },
    ))
}
/// Legacy entries use only their exact root, never ancestor configuration discovery.
fn resolve_registered_selection(
    repo_id: &str,
    authorized_root: &Path,
    config_path: Option<&Path>,
) -> Result<(PathBuf, Config)> {
    let registry = Registry::open()?;
    let row = registry
        .list()?
        .into_iter()
        .find(|row| row.0 == repo_id)
        .ok_or_else(|| Error::new("REPO_NOT_FOUND", repo_id, 3))?;
    let root = authorized_root.canonicalize()?;
    let registered_root = Path::new(&row.1).canonicalize()?;
    let expected_id = kortex_core::id(&["repository", &kortex_core::public_path(&root)]);
    if root != registered_root || repo_id != expected_id {
        return Err(Error::new(
            "REPO_FORBIDDEN",
            "authorized registry root/identity mismatch",
            8,
        ));
    }
    let selection = registry.selection(repo_id)?;
    if let Some(selection) = &selection
        && (!selection.effective_root.is_absolute()
            || selection.effective_root != root
            || !selection.invocation_root.is_absolute()
            || selection
                .explicit_config
                .as_ref()
                .is_some_and(|path| !path.is_absolute()))
    {
        return Err(Error::new(
            "REPO_FORBIDDEN",
            "invalid registered selection provenance",
            8,
        ));
    }
    let invocation = selection
        .as_ref()
        .map_or(root.as_path(), |s| s.invocation_root.as_path());
    let explicit = config_path.or_else(|| {
        selection
            .as_ref()
            .and_then(|s| s.explicit_config.as_deref())
    });
    let config = Config::load(invocation, explicit)?;
    if config.resolved_root(invocation)? != root {
        return Err(Error::new(
            "REPO_FORBIDDEN",
            "configuration changed the registered root; explicitly reindex the new selection",
            8,
        ));
    }
    Ok((root, config))
}
fn resolve_path_selection(root: &Path, config_path: Option<&Path>) -> Result<(PathBuf, Config)> {
    let invocation_root = kortex_repo::root(root)?;
    let config = Config::load(&invocation_root, config_path)?;
    let root = config.resolved_root(&invocation_root)?;
    Ok((root, config))
}
impl Service {
    /// Select through the same no-Store policy used by administrative callers.
    pub fn open_selected(selector: Option<&str>, config_path: Option<&Path>) -> Result<Self> {
        let (root, config) = resolve_selection(selector, config_path)?;
        let expected_id = kortex_core::id(&["repository", &kortex_core::public_path(&root)]);
        let service = Self::open_at_root(&root, config)?;
        if service.snapshot.repo_id != expected_id {
            return Err(Error::new(
                "REPO_FORBIDDEN",
                "selection/index identity mismatch",
                8,
            ));
        }
        Ok(service)
    }
    /// Reopen exactly an authorized registered identity. Configuration may not redirect it.
    pub fn open_registered(
        repo_id: &str,
        authorized_root: &Path,
        config_path: Option<&Path>,
    ) -> Result<Self> {
        let (root, config) = resolve_registered_selection(repo_id, authorized_root, config_path)?;
        let service = Self::open_at_root(&root, config)?;
        if service.snapshot.repo_id != repo_id {
            return Err(Error::new(
                "REPO_FORBIDDEN",
                "registry/index identity mismatch",
                8,
            ));
        }
        Ok(service)
    }
    pub fn open(root: &Path) -> Result<Self> {
        Self::open_with_config(root, None)
    }
    pub fn open_with_config(root: &Path, config_path: Option<&Path>) -> Result<Self> {
        let (root, config) = resolve_path_selection(root, config_path)?;
        Self::open_at_root(&root, config)
    }
    /// Use an already resolved root/config without reapplying relocation or Git expansion.
    pub fn open_at_root(root: &Path, config: Config) -> Result<Self> {
        let (root, store) = open_store_at_root(root, &config)?;
        execution::prefetch_freshness(
            &root,
            &config,
            &RequestControl::new(std::time::Duration::from_secs(60))?,
        );
        let snapshot = store.load_graph()?;
        if snapshot.root != kortex_core::public_path(&root) {
            return Err(Error::new(
                "INDEX_RELOCATED",
                "index belongs to another root; rebuild with index --full",
                6,
            ));
        }
        Ok(Self {
            root,
            config,
            store,
            snapshot,
        })
    }
    pub fn freshness(&self) -> Result<String> {
        let control = RequestControl::new(std::time::Duration::from_millis(
            self.config.analysis.query_timeout_ms,
        ))?;
        self.freshness_with_control(&control)
    }
    pub fn freshness_with_control(&self, control: &RequestControl) -> Result<String> {
        if !execution::freshness_header(
            &self.root,
            &self.config,
            execution::FreshnessHeader {
                resolution_hash: &self.snapshot.resolution_hash,
                config_hash: &self.snapshot.config_hash,
                grammar_hash: &self.snapshot.grammar_hash,
                git_head: &self.snapshot.git_head,
            },
            control,
        )? {
            return Ok("stale".into());
        }
        execution::freshness_files(
            &self.root,
            &self.config,
            self.snapshot
                .files
                .iter()
                .map(|f| (f.path.as_str(), f.content_hash.as_str())),
            control,
        )
    }
    pub fn lookup(&self, selector: &str) -> Result<&Symbol> {
        let control = RequestControl::new(std::time::Duration::from_millis(
            self.config.analysis.query_timeout_ms,
        ))?;
        self.lookup_with_control(selector, &control)
    }
    /// Every symbol a selector names (id, qualified name, name, or `path:name` / `path:line`).
    fn find_matches(&self, selector: &str, control: &RequestControl) -> Result<Vec<&Symbol>> {
        let mut found = vec![];
        let index = self.snapshot.memo.try_cached::<NameIndex, Error>(
            &format!(
                "names:{}:{}",
                self.snapshot.generation_id,
                self.snapshot.files.len()
            ),
            || Ok(NameIndex::build(&self.snapshot)),
        )?;
        control.check()?;
        for (f, s) in index.lookup(selector) {
            if let Some(symbol) = self
                .snapshot
                .files
                .get(f)
                .and_then(|file| file.symbols.get(s))
                && (symbol.symbol_id == selector
                    || symbol.qualified_name == selector
                    || symbol.name == selector)
            {
                found.push(symbol);
            }
        }
        if let Some(symbol) = self.snapshot.symbol(selector)
            && !found.iter().any(|s| s.symbol_id == symbol.symbol_id)
        {
            found.push(symbol);
        }
        // Same order as a scan of the snapshot: by file, then by position in the file.
        found.sort_by_key(|s| {
            self.snapshot
                .files
                .iter()
                .position(|f| f.path == s.file_path)
                .unwrap_or(usize::MAX)
        });
        if found.is_empty()
            && let Some((path, name)) = selector.rsplit_once(':')
        {
            let line = name.parse::<usize>().ok();
            for s in self.snapshot.symbols() {
                control.check()?;
                if s.file_path == path
                    && match line {
                        Some(line) => {
                            s.span.start_line <= line && s.span.end_line >= line && s.kind != "file"
                        }
                        None => s.name == name || s.qualified_name == name,
                    }
                {
                    found.push(s);
                }
            }
            if line.is_some() {
                kortex_search::sort_with_control(
                    &mut found,
                    |a, b| {
                        (a.span.end_byte - a.span.start_byte)
                            .cmp(&(b.span.end_byte - b.span.start_byte))
                    },
                    control,
                )?;
                found.truncate(1);
            }
        }
        Ok(found)
    }
    /// All symbols a selector names, best first: real declarations (types, functions, methods)
    /// before variables and properties, production code before tests, then the most used. Ties are
    /// broken by path, so the order is stable. Returns the inbound-relationship count with each.
    pub fn lookup_ranked(
        &self,
        selector: &str,
        control: &RequestControl,
    ) -> Result<Vec<(&Symbol, usize)>> {
        let step = std::time::Instant::now();
        let found = self.find_matches(selector, control)?;
        kortex_core::trace("lookup: find matches", step);
        if found.is_empty() {
            return Err(Error::new("SYMBOL_NOT_FOUND", selector, 3));
        }
        let tier = |s: &Symbol| match s.kind.as_str() {
            "class" | "interface" | "struct" | "enum" | "trait" | "type_alias" | "function"
            | "method" | "constructor" | "route" | "module" | "namespace" | "table" | "view"
            | "test" => 0u8,
            "variable" | "property" | "column" | "index" | "config_key" => 1,
            _ => 2,
        };
        let mut ranked: Vec<(&Symbol, usize)> = Vec::with_capacity(found.len());
        for s in found {
            let inbound = self
                .matching_edges_at(control, &s.symbol_id, true, |e| {
                    e.kind != "CONTAINS" && e.kind != "DECLARES"
                })?
                .len();
            ranked.push((s, inbound));
        }
        ranked.sort_by(|(a, ia), (b, ib)| {
            (
                tier(a),
                risk::is_test_path(&a.file_path),
                std::cmp::Reverse(*ia),
                &a.file_path,
                a.span.start_line,
            )
                .cmp(&(
                    tier(b),
                    risk::is_test_path(&b.file_path),
                    std::cmp::Reverse(*ib),
                    &b.file_path,
                    b.span.start_line,
                ))
        });
        Ok(ranked)
    }
    /// The symbol a selector most plausibly means (see [`Service::lookup_ranked`]); several
    /// matches are no longer an error, and [`Service::ambiguity_note`] says which were passed over.
    pub fn lookup_with_control(&self, selector: &str, control: &RequestControl) -> Result<&Symbol> {
        Ok(self.lookup_ranked(selector, control)?[0].0)
    }
    /// Call and reference sites that name `symbol` but resolve to nothing (or to several candidates
    /// that include it): the callers the graph cannot show.
    fn unseen_callers_of(&self, symbol: &Symbol) -> usize {
        let key = format!(
            "unresolved-names:{}:{}",
            self.snapshot.generation_id,
            self.snapshot.edges.len()
        );
        let names = self.snapshot.memo.cached(&key, || {
            let mut counts: std::collections::HashMap<String, u32> =
                std::collections::HashMap::new();
            for e in &self.snapshot.edges {
                if !matches!(e.kind.as_str(), "CALLS" | "REFERENCES" | "USES_TYPE")
                    || !matches!(
                        e.resolution.as_str(),
                        "unresolved" | "dynamic" | "ambiguous"
                    )
                {
                    continue;
                }
                // Evidence reads `path:line: name (reason)`.
                let name = e
                    .evidence
                    .splitn(3, ':')
                    .nth(2)
                    .map(str::trim)
                    .unwrap_or("");
                let name = name.split([' ', '(']).next().unwrap_or("");
                let name = name.rsplit("::").next().unwrap_or("");
                if !name.is_empty() {
                    *counts.entry(name.to_owned()).or_default() += 1;
                }
            }
            counts
        });
        names.get(&symbol.name).copied().unwrap_or(0) as usize
    }
    /// Describes a selector that matched several symbols (None when it was unambiguous).
    fn ambiguity_note(&self, selector: &str, control: &RequestControl) -> Option<Value> {
        let ranked = self.lookup_ranked(selector, control).ok()?;
        if ranked.len() < 2 {
            return None;
        }
        let candidate = |(s, inbound): &(&Symbol, usize)| json!({"symbol_id":s.symbol_id,"kind":s.kind,"qualified_name":s.qualified_name,"file_path":s.file_path,"line":s.span.start_line,"inbound":inbound});
        Some(json!({
            "selector": selector,
            "matches": ranked.len(),
            "chosen": candidate(&ranked[0]),
            "others": ranked.iter().skip(1).take(8).map(candidate).collect::<Vec<_>>(),
            "rule": "declarations before variables, production before tests, then most used; add path:name to choose another",
        }))
    }
    /// Up to 501 edges that end (`incoming`) or start at `node` and satisfy `predicate`, in edge
    /// order. Uses a per-snapshot table, so it costs the node's own edges, not a scan of all of them.
    fn matching_edges_at(
        &self,
        control: &RequestControl,
        node: &str,
        incoming: bool,
        predicate: impl Fn(&kortex_core::Edge) -> bool,
    ) -> Result<Vec<&kortex_core::Edge>> {
        control.check()?;
        let key = format!(
            "edges-by-end:{}:{}",
            self.snapshot.generation_id,
            self.snapshot.edges.len()
        );
        let table = self.snapshot.memo.cached(&key, || {
            let mut by_source: std::collections::HashMap<String, Vec<u32>> =
                std::collections::HashMap::new();
            let mut by_target: std::collections::HashMap<String, Vec<u32>> =
                std::collections::HashMap::new();
            // Most edges share an end with an earlier one: look up first so that only the first
            // edge of each symbol allocates a key (4.4 million edges, 570,000 distinct symbols).
            fn push(map: &mut std::collections::HashMap<String, Vec<u32>>, key: &str, at: u32) {
                match map.get_mut(key) {
                    Some(list) => list.push(at),
                    None => {
                        map.insert(key.to_owned(), vec![at]);
                    }
                }
            }
            for (i, e) in self.snapshot.edges.iter().enumerate() {
                push(&mut by_source, &e.source_id, i as u32);
                if let Some(t) = &e.target_id {
                    push(&mut by_target, t, i as u32);
                }
            }
            (by_source, by_target)
        });
        let list = if incoming {
            table.1.get(node)
        } else {
            table.0.get(node)
        };
        let mut edges = vec![];
        for &i in list.into_iter().flatten() {
            let edge = &self.snapshot.edges[i as usize];
            if predicate(edge) {
                edges.push(edge);
                if edges.len() == 501 {
                    break;
                }
            }
        }
        Ok(edges)
    }
    fn limits(&self, args: &Value) -> Result<Limits> {
        let depth = number(args, "depth", self.config.analysis.default_depth)?;
        let max_nodes = number(args, "max_nodes", self.config.analysis.max_nodes)?;
        if depth > self.config.analysis.max_depth || max_nodes > self.config.analysis.max_nodes {
            return Err(Error::new(
                "QUERY_LIMIT",
                "requested bounds exceed policy",
                2,
            ));
        }
        Ok(Limits {
            depth,
            max_nodes,
            timeout_ms: number(
                args,
                "timeout_ms",
                self.config.analysis.query_timeout_ms as usize,
            )? as u64,
        })
    }
    pub fn execute(&self, operation: &str, args: &Value) -> Result<Value> {
        let control = RequestControl::new(std::time::Duration::from_millis(
            self.config.analysis.query_timeout_ms,
        ))?;
        self.execute_with_control(operation, args, &control)
    }
    /// Cooperative control shared with transports and all interruptible analysis loops.
    /// Kernel I/O, SQLite statements and individual native operators remain indivisible.
    pub fn execute_with_control(
        &self,
        operation: &str,
        args: &Value,
        control: &RequestControl,
    ) -> Result<Value> {
        self.execute_inner(operation, args, None, control)
    }
    /// Explicit SDK opt-in with a real, configured local provider. Transport defaults remain
    /// gated until the owner approves pretrained artifacts and relevance acceptance.
    /// All shared freshness, schema, cursor, deadline and output-budget semantics still apply.
    pub fn execute_with_local_model(
        &self,
        args: &Value,
        provider: &mut dyn kortex_search::hybrid::LocalEmbedder,
        cache: &mut kortex_search::hybrid::EmbeddingCache,
    ) -> Result<Value> {
        let control = RequestControl::new(std::time::Duration::from_millis(
            self.config.analysis.query_timeout_ms,
        ))?;
        self.execute_with_local_model_and_control(args, provider, cache, &control)
    }
    pub fn execute_with_local_model_and_control(
        &self,
        args: &Value,
        provider: &mut dyn kortex_search::hybrid::LocalEmbedder,
        cache: &mut kortex_search::hybrid::EmbeddingCache,
        control: &RequestControl,
    ) -> Result<Value> {
        control.check()?;
        if self.config.search.embeddings != "local" {
            return Err(Error::new(
                "LOCAL_MODEL_GATE",
                "trusted local-model configuration is required",
                7,
            ));
        }
        let manifest = kortex_search::hybrid::read_manifest(
            Path::new(&self.config.search.model_path),
            &self.config.search.model_checksum,
        )?;
        if &manifest != provider.model().manifest()
            || manifest.revision != self.config.search.model_version
        {
            return Err(Error::new(
                "INVALID_LOCAL_MODEL",
                "provider differs from the configured manifest/revision",
                2,
            ));
        }
        control.check()?;
        self.execute_inner("query", args, Some((provider, cache)), control)
    }
    fn execute_inner(
        &self,
        operation: &str,
        args: &Value,
        local: Option<(
            &mut dyn kortex_search::hybrid::LocalEmbedder,
            &mut kortex_search::hybrid::EmbeddingCache,
        )>,
        control: &RequestControl,
    ) -> Result<Value> {
        let context = contracts::CursorContext::from(self);
        let (started, control) = execution::prepare(&context, operation, args, control)?;
        let deadline = control.deadline();
        let freshness = self.freshness_with_control(&control)?;
        control.check()?;
        if args.get("require_fresh").and_then(Value::as_bool) == Some(true) && freshness != "fresh"
        {
            return Err(Error::new("STALE_INDEX", "reindex before querying", 5));
        }
        let mut truncated = false;
        let mut next_cursor = None;
        let body_started = std::time::Instant::now();
        let mut data = match operation {
            "status" => status_data(
                &kortex_storage::SnapshotMetadata::from_snapshot(&self.snapshot),
                Some(self.store.quick_integrity()?),
            ),
            "files" => {
                let limit = number(args, "limit", 20)?;
                let offset = contracts::cursor_offset(self, operation, args)?;
                let prefix = args
                    .get("path_prefix")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let mut files = vec![];
                for file in &self.snapshot.files {
                    control.check()?;
                    if file.path.starts_with(prefix) {
                        files.push(file);
                    }
                }
                kortex_search::sort_with_control(&mut files, |a, b| a.path.cmp(&b.path), &control)?;
                let more = files.len() > offset.saturating_add(limit);
                let items: Vec<_> = files.into_iter().skip(offset).take(limit).map(|file|json!({"path":file.path,"language":file.language,"size_bytes":file.size_bytes,"content_hash":file.content_hash})).collect();
                if more {
                    next_cursor = Some(contracts::cursor(
                        self,
                        operation,
                        args,
                        offset + items.len(),
                    ));
                }
                json!({"items":items})
            }
            "query" => {
                if self.config.search.embeddings != "disabled" && local.is_none() {
                    return Err(Error::new(
                        "LOCAL_MODEL_GATE",
                        "local inference is experimental and automatic transport activation is gated on pretrained-artifact and relevance acceptance; use explicit SDK provider integration or set search.embeddings=disabled",
                        7,
                    ));
                }
                let limit = number(args, "limit", 20)?;
                let offset = contracts::cursor_offset(self, operation, args)?;
                let filters = kortex_search::Filters {
                    language: args.get("language").and_then(Value::as_str),
                    kind: args.get("kind").and_then(Value::as_str),
                    path_prefix: args.get("path_prefix").and_then(Value::as_str),
                };
                let (hits, more, retrieval) = if let Some((provider, cache)) = local {
                    let result = kortex_search::retrieval::query_hybrid_with_control(
                        &self.store,
                        &self.snapshot,
                        string(args, "text")?,
                        provider,
                        cache,
                        &kortex_search::retrieval::HybridOptions {
                            filters,
                            limit,
                            offset,
                            deadline,
                            weights: kortex_search::hybrid::RankingWeights {
                                lexical: self.config.search.keyword_weight,
                                vector: self.config.search.vector_weight,
                                ..Default::default()
                            },
                            ..Default::default()
                        },
                        &control,
                    )?;
                    let retrieval = json!({"algorithm":result.algorithm,"model_fingerprint":result.model_fingerprint,"model_id":result.model_id,"model_revision":result.model_revision,"candidates_examined":result.candidates_examined,"experimental":true,"pretrained_quality_accepted":false});
                    (result.items, result.more, Some((retrieval, result.partial)))
                } else {
                    let (hits, more) = kortex_search::query_filtered_with_control(
                        &self.store,
                        &self.snapshot,
                        string(args, "text")?,
                        limit,
                        offset,
                        &filters,
                        &control,
                    )?;
                    (hits, more, None)
                };
                if more {
                    next_cursor = Some(contracts::cursor(self, operation, args, offset + limit));
                }
                let mut data = json!({"items":hits});
                // Two layers beside the ranked list: "determined" (words, stems, concepts, linked
                // documents, each with its reason) and "meaning" (the embedded model). Never fails the query.
                if offset == 0 && args.get("meaning").and_then(Value::as_bool) != Some(false) {
                    let name_hits: Vec<String> = data["items"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|h| h["symbol"]["symbol_id"].as_str().map(str::to_owned))
                        .collect();
                    data["layers"] = match self.store.search_layers_with(
                        string(args, "text")?,
                        limit.min(20),
                        Some(meaning::shared_embedder()),
                        &name_hits,
                    ) {
                        Ok(layers) => layers,
                        Err(error) => {
                            json!({"determined":[],"meaning":[],"notes":[format!("meaning search unavailable: {error}")]})
                        }
                    };
                }
                if let Some((retrieval, partial)) = retrieval {
                    data["retrieval"] = retrieval;
                    data["partial"] = json!(partial);
                }
                data
            }
            "context" => {
                let symbol = self.lookup_with_control(string(args, "symbol")?, &control)?;
                let callers = self
                    .matching_edges_at(&control, &symbol.symbol_id, true, |e| e.kind == "CALLS")?;
                let callees = self
                    .matching_edges_at(&control, &symbol.symbol_id, false, |e| e.kind == "CALLS")?;
                truncated = callers.len() > 500 || callees.len() > 500;
                let references =
                    self.matching_edges_at(&control, &symbol.symbol_id, true, |e| {
                        e.kind == "REFERENCES"
                    })?;
                let types = self.matching_edges_at(&control, &symbol.symbol_id, false, |e| {
                    e.kind == "USES_TYPE"
                })?;
                let associations = kortex_graph::traverse_with_control(
                    &self.snapshot,
                    &symbol.symbol_id,
                    Direction::Upstream,
                    &self.limits(args)?,
                    false,
                    &control,
                )?;
                truncated |= references.len() > 500 || types.len() > 500 || associations.truncated;
                let test_associations =
                    test_map::associations(self, &associations.items, &control)?;
                let tests: Vec<_> = test_associations
                    .iter()
                    .filter_map(|r| {
                        r["symbol_id"]
                            .as_str()
                            .and_then(|id| self.snapshot.symbol(id))
                    })
                    .collect();
                let documentation = docs::documents_for(
                    self,
                    &std::collections::HashSet::from([symbol.symbol_id.as_str()]),
                    &control,
                )?;
                json!({"symbol":symbol,"documentation":documentation,"owner":symbol.owner_id.as_deref().and_then(|id|self.snapshot.symbol(id)),"callers":callers.into_iter().take(500).collect::<Vec<_>>(),"callees":callees.into_iter().take(500).collect::<Vec<_>>(),"tests":tests,"references":references.into_iter().take(500).collect::<Vec<_>>(),"types":types.into_iter().take(500).collect::<Vec<_>>(),"test_associations":test_associations})
            }
            "impact" => {
                let step = std::time::Instant::now();
                let selector = string(args, "symbol")?;
                let ranked = self.lookup_ranked(selector, &control)?;
                let target = ranked[0].0;
                let ambiguity = self.ambiguity_note(selector, &control);
                kortex_core::trace("impact: resolve the name", step);
                let step = std::time::Instant::now();
                // Equally real declarations of one name (a function in two files, say) are all
                // analysed and merged, so a shared name cannot hide callers.
                let declaration = |s: &Symbol| {
                    matches!(
                        s.kind.as_str(),
                        "class"
                            | "interface"
                            | "struct"
                            | "enum"
                            | "trait"
                            | "type_alias"
                            | "function"
                            | "method"
                            | "constructor"
                            | "route"
                    )
                };
                let targets: Vec<&Symbol> = ranked
                    .iter()
                    .map(|(s, _)| *s)
                    .filter(|s| {
                        declaration(s) == declaration(target)
                            && risk::is_test_path(&s.file_path)
                                == risk::is_test_path(&target.file_path)
                    })
                    .take(4)
                    .collect();
                let limits = self.limits(args)?;
                let direction = Direction::parse(
                    args.get("direction")
                        .and_then(Value::as_str)
                        .unwrap_or("upstream"),
                )?;
                let mut merged = kortex_graph::Traversal {
                    items: vec![],
                    edges: vec![],
                    truncated: false,
                    ambiguous_relationships: 0,
                    unresolved_relationships: 0,
                };
                let mut seen_ids: std::collections::HashSet<String> =
                    targets.iter().map(|s| s.symbol_id.clone()).collect();
                for t in &targets {
                    let one = kortex_graph::traverse_with_control(
                        &self.snapshot,
                        &t.symbol_id,
                        direction,
                        &limits,
                        false,
                        &control,
                    )?;
                    merged.truncated |= one.truncated;
                    merged.ambiguous_relationships += one.ambiguous_relationships;
                    merged.unresolved_relationships += one.unresolved_relationships;
                    merged.edges.extend(one.edges);
                    for item in one.items {
                        if seen_ids.insert(item.symbol_id.clone()) {
                            merged.items.push(item);
                        }
                    }
                }
                merged
                    .items
                    .sort_by(|a, b| a.depth.cmp(&b.depth).then(a.symbol_id.cmp(&b.symbol_id)));
                let t = merged;
                truncated = t.truncated;
                let direct = t.items.iter().filter(|i| i.depth == 1).count();
                let indirect = t.items.len() - direct;
                kortex_core::trace("impact: traverse", step);
                let step = std::time::Instant::now();
                let associations = test_map::associations(self, &t.items, &control)?;
                kortex_core::trace("impact: test associations", step);
                let mut likely_test_associations = associations;
                for reach in &t.items {
                    if self
                        .snapshot
                        .symbol(&reach.symbol_id)
                        .is_some_and(|s| s.kind == "test")
                        && !likely_test_associations
                            .iter()
                            .any(|a| a["symbol_id"] == reach.symbol_id)
                    {
                        likely_test_associations.push(json!({"symbol_id":reach.symbol_id,"depth":reach.depth,"confidence":reach.confidence,"edge_path":reach.edge_path,"test_evidence":{"framework":"indexed-test-kind","framework_verified":false,"heuristic":true,"basis":"persisted test node classification plus reverse dependency path; not independent test-framework verification"}}));
                    }
                }
                let tests: Vec<_> = likely_test_associations
                    .iter()
                    .filter_map(|r| {
                        r["symbol_id"]
                            .as_str()
                            .and_then(|id| self.snapshot.symbol(id))
                    })
                    .collect();
                // Per-file view of who depends on this: compact even for hub symbols with
                // hundreds of dependent symbols.
                let target_files: std::collections::HashSet<&str> =
                    targets.iter().map(|s| s.file_path.as_str()).collect();
                let mut by_file: std::collections::BTreeMap<&str, (usize, usize)> =
                    std::collections::BTreeMap::new();
                let mut symbols_in: Vec<(&Symbol, usize)> = vec![];
                for r in &t.items {
                    if let Some(s) = self.snapshot.symbol(&r.symbol_id) {
                        symbols_in.push((s, r.depth));
                        if !target_files.contains(s.file_path.as_str()) {
                            let entry = by_file.entry(s.file_path.as_str()).or_default();
                            entry.1 += 1;
                            if r.depth == 1 {
                                entry.0 += 1;
                            }
                        }
                    }
                }
                let mut affected_files: Vec<Value> = by_file
                    .iter()
                    .map(|(path, (direct_n, total_n))| json!({"path":path,"direct":direct_n,"total":total_n,"is_test":risk::is_test_path(path),"module":risk::module_of(path)}))
                    .collect();
                affected_files.sort_by(|a, b| {
                    b["direct"]
                        .as_u64()
                        .cmp(&a["direct"].as_u64())
                        .then(b["total"].as_u64().cmp(&a["total"].as_u64()))
                        .then(a["path"].as_str().cmp(&b["path"].as_str()))
                });
                let direct_files = by_file.values().filter(|(d, _)| *d > 0).count();
                let test_files = affected_files
                    .iter()
                    .filter(|f| f["is_test"] == true)
                    .count();
                let modules: std::collections::BTreeSet<String> =
                    by_file.keys().map(|p| risk::module_of(p)).collect();
                let step = std::time::Instant::now();
                let unseen: usize = targets.iter().map(|s| self.unseen_callers_of(s)).sum();
                kortex_core::trace("impact: unseen callers", step);
                let risk_report = risk::assess(&risk::Inputs {
                    name: &target.name,
                    path: &target.file_path,
                    exported: target.attributes["exported"] == true
                        || target.visibility == "public",
                    direct_files,
                    total_files: by_file.len(),
                    test_files,
                    modules: modules.len(),
                    unseen_callers: unseen,
                });
                // Symbols ordered so that each dependent file appears early: a shortened list still
                // names as many files as possible.
                let mut first_of_file: std::collections::HashSet<&str> =
                    std::collections::HashSet::new();
                let (mut leading, mut rest): (Vec<&Symbol>, Vec<&Symbol>) = (vec![], vec![]);
                for (s, depth) in &symbols_in {
                    let _ = depth;
                    if first_of_file.insert(s.file_path.as_str()) {
                        leading.push(s)
                    } else {
                        rest.push(s)
                    }
                }
                leading.extend(rest);
                let symbols = leading;
                let mut reached: std::collections::HashSet<&str> =
                    t.items.iter().map(|r| r.symbol_id.as_str()).collect();
                reached.insert(target.symbol_id.as_str());
                let step = std::time::Instant::now();
                let affected_documents = docs::documents_for(self, &reached, &control)?;
                kortex_core::trace("impact: documents", step);
                let mut out = json!({"affected_documents":affected_documents,"target":target,"risk":risk_report["level"],"risk_score":risk_report["score"],"risk_factors":risk_report["factors"],"risk_basis":risk_report["basis"],"direct":direct,"indirect":indirect,"files":{"direct":direct_files,"total":by_file.len(),"tests":test_files,"modules":modules.len()},"affected_files":affected_files,"partial":t.ambiguous_relationships>0 || t.unresolved_relationships>0,"traversal":t,"symbols":symbols,"likely_tests":tests,"likely_test_associations":likely_test_associations});
                if targets.len() > 1 {
                    out["targets"] = json!(targets.iter().map(|s| json!({"symbol_id":s.symbol_id,"kind":s.kind,"qualified_name":s.qualified_name,"file_path":s.file_path,"line":s.span.start_line})).collect::<Vec<_>>());
                }
                if let Some(note) = ambiguity {
                    out["ambiguity"] = note;
                }
                out
            }
            "trace" => {
                let from = self.lookup_with_control(string(args, "from")?, &control)?;
                let to = self.lookup_with_control(string(args, "to")?, &control)?;
                let limits = self.limits(args)?;
                // Meet-in-the-middle search: examines a small part of the graph even from a hub, so
                // the answer no longer depends on a small node budget.
                let found = kortex_graph::find_path_with_control(
                    &self.snapshot,
                    &from.symbol_id,
                    &to.symbol_id,
                    limits.depth.max(self.config.analysis.default_depth),
                    250_000,
                    &control,
                )?;
                truncated = found.truncated && found.path.is_none();
                json!({"from":from,"to":to,"found":found.path.is_some(),"path":found.path,"search_bounded":found.truncated,"symbols_examined":found.visited,"partial":found.ambiguous_relationships>0 || found.unresolved_relationships>0})
            }
            "graph" => {
                let target = self.lookup_with_control(string(args, "symbol")?, &control)?;
                let t = kortex_graph::traverse_with_control(
                    &self.snapshot,
                    &target.symbol_id,
                    Direction::Both,
                    &self.limits(args)?,
                    true,
                    &control,
                )?;
                truncated = t.truncated;
                let mut nodes = vec![target];
                nodes.extend(
                    t.items
                        .iter()
                        .filter_map(|r| self.snapshot.symbol(&r.symbol_id)),
                );
                nodes.sort_by(|a, b| a.symbol_id.cmp(&b.symbol_id));
                json!({"nodes":nodes,"edges":t.edges,"partial":t.ambiguous_relationships>0 || t.unresolved_relationships>0,"ambiguous_relationships":t.ambiguous_relationships,"unresolved_relationships":t.unresolved_relationships})
            }
            "changes" => self.change_analysis(args, &control)?,
            "routes" => {
                let (result, cursor) = intelligence::discover_page(self, args, &control)?;
                next_cursor = cursor;
                result
            }
            "communities" | "flows" => {
                let (data, cursor) = if operation == "flows" {
                    flows::run(self, args, &control)?
                } else {
                    communities::run(self, args, &control)?
                };
                next_cursor = cursor;
                truncated = data["truncated"].as_bool().unwrap_or(false);
                data
            }
            "check" => rules::evaluate(self, args, &control)?,
            "docs" | "drift" => {
                let (data, cursor, more) = if operation == "docs" {
                    docs::documentation(self, args, &control)?
                } else {
                    docs::drift(self, args, &control)?
                };
                next_cursor = cursor;
                truncated = more;
                data
            }
            _ => return Err(Error::new("UNKNOWN_OPERATION", operation, 2)),
        };
        kortex_core::trace(&format!("operation {operation}"), body_started);
        // A name that matched several symbols is no longer an error: the best match is used and the
        // alternatives are listed, so the reader can see and override the choice.
        if matches!(operation, "context" | "graph" | "docs") {
            if let Some(note) = args
                .get("symbol")
                .and_then(Value::as_str)
                .and_then(|sel| self.ambiguity_note(sel, &control))
            {
                data["ambiguity"] = note;
            }
        } else if operation == "trace" {
            let notes: Vec<Value> = ["from", "to"]
                .iter()
                .filter_map(|k| {
                    args.get(*k)
                        .and_then(Value::as_str)
                        .and_then(|sel| self.ambiguity_note(sel, &control))
                })
                .collect();
            if !notes.is_empty() {
                data["ambiguity"] = json!(notes);
            }
        }
        execution::finish(
            &context,
            operation,
            args,
            execution::ResponseParts {
                started,
                freshness,
                indexed_partial: self.snapshot.files.iter().any(|f| {
                    f.diagnostics
                        .iter()
                        .any(|d| kortex_core::diagnostic_loses_data(d))
                }) || self
                    .snapshot
                    .diagnostics
                    .iter()
                    .any(|s| discovery_diagnostic_is_partial(s)),
                truncated,
                next_cursor,
                data,
            },
            &control,
        )
    }
    #[cfg(test)]
    fn changes(&self, args: &Value) -> Result<Value> {
        let control = RequestControl::new(std::time::Duration::from_millis(
            self.config.analysis.query_timeout_ms,
        ))?;
        self.change_analysis(args, &control)
    }
}
/// Open the lazy graph view of a registered repository: one pinned read-only connection and a
/// small overview projection, never the full snapshot. Errors with `OVERVIEW_MISSING` for an
/// index that predates the overview (call [`ensure_graph_overview`] first).
pub fn open_graph_view(
    repo_id: &str,
    authorized_root: &Path,
    config_path: Option<&Path>,
) -> Result<kortex_storage::graphview::GraphView> {
    let (root, config) = resolve_registered_selection(repo_id, authorized_root, config_path)?;
    let (root, store) = open_store_at_root(&root, &config)?;
    let view = kortex_storage::graphview::GraphView::open(
        store,
        root,
        &config.index.storage,
        config.repository.max_file_size_bytes,
    )?;
    // Search by meaning: the embedded model loads the first time a search needs vectors.
    view.set_embedder(meaning::shared_embedder());
    Ok(view)
}
/// Add the graph overview to an index published before it existed (derived data only).
/// Returns whether anything was built. Takes the writer lock briefly.
pub fn ensure_graph_overview(
    repo_id: &str,
    authorized_root: &Path,
    config_path: Option<&Path>,
) -> Result<bool> {
    let (root, config) = resolve_registered_selection(repo_id, authorized_root, config_path)?;
    {
        let (_, store) = open_store_at_root(&root, &config)?;
        store.read_session()?;
        if store.has_graph_overview()? {
            return Ok(false);
        }
    }
    // The same writable open the indexer uses for an existing index.
    let mut store = Store::open_with_storage(&root, &config.index.storage, true)?;
    let lock = store.writer_lock()?;
    store.ensure_graph_overview(&lock)
}
fn open_store_at_root(root: &Path, config: &Config) -> Result<(PathBuf, Store)> {
    config.validate()?;
    let root = root.canonicalize()?;
    if !root.is_dir() || root.to_str().is_none() {
        return Err(Error::new(
            "PATH_REFUSED",
            "effective root must be a UTF-8 directory",
            8,
        ));
    }
    let store = Store::open_with_storage(&root, &config.index.storage, false)?;
    Ok((root, store))
}
fn commit(root: &Path, reference: &str, control: &RequestControl) -> Result<String> {
    if reference.len() > 1024 {
        return Err(Error::new("INVALID_REF", "reference too long", 2));
    }
    Ok(kortex_repo::git_with_control(
        root,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{reference}^{{commit}}"),
        ],
        control,
    )?
    .trim()
    .into())
}
pub fn string<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 4096)
        .ok_or_else(|| {
            Error::new(
                "INVALID_INPUT",
                format!("{key}: expected nonempty string <=4096 bytes"),
                2,
            )
        })
}
pub fn number(args: &Value, key: &str, default: usize) -> Result<usize> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or_else(|| {
                Error::new(
                    "INVALID_INPUT",
                    format!("{key}: expected nonnegative integer"),
                    2,
                )
            }),
    }
}
pub fn boolean(args: &Value, key: &str, default: bool) -> Result<bool> {
    match args.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_bool()
            .ok_or_else(|| Error::new("INVALID_INPUT", format!("{key}: expected boolean"), 2)),
    }
}
pub fn error_json(error: &Error) -> Value {
    json!({"schema_version":"1.0","error":{"code":error.code,"message":error.message,"exit_code":error.exit}})
}

pub fn dot(graph: &Value) -> String {
    fn escape(s: &str) -> String {
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "")
    }
    let mut out = String::from("digraph kortex {\n");
    if let Some(nodes) = graph["nodes"].as_array() {
        for n in nodes {
            out.push_str(&format!(
                "  \"{}\" [label=\"{}\"];\n",
                escape(n["symbol_id"].as_str().unwrap_or("")),
                escape(n["qualified_name"].as_str().unwrap_or(""))
            ));
        }
    }
    if let Some(edges) = graph["edges"].as_array() {
        for e in edges {
            if let Some(target) = e["target_id"].as_str() {
                out.push_str(&format!(
                    "  \"{}\" -> \"{}\" [label=\"{}\"];\n",
                    escape(e["source_id"].as_str().unwrap_or("")),
                    escape(target),
                    escape(e["kind"].as_str().unwrap_or(""))
                ));
            }
        }
    }
    out.push_str("}\n");
    out
}
