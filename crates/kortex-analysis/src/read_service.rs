//! Pinned lazy query dispatch beside the eagerly public Service SDK compatibility API.
use crate::{
    Service, contracts::CursorContext, execution, number, resolve_registered_selection,
    resolve_selection, string,
};
use kortex_config::Config;
use kortex_core::{Edge, Error, RequestControl, Result, Snapshot, Symbol, id, public_path};
use kortex_storage::{
    FileInventoryEntry, MetadataSource, ReadPage, SnapshotMetadata, Store, SymbolFilter,
};
use serde_json::{Value, json};
use std::{
    cell::{OnceCell, RefCell},
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(test)]
#[path = "read_service_cache_tests.rs"]
mod cache_tests;

const QUERY_PAGE_CACHE_BYTES: usize = 256 * 1024;

struct QueryPage {
    key: Value,
    limit: usize,
    items: Vec<Value>,
    more: bool,
}

pub struct ReadService {
    pub root: PathBuf,
    pub config: Config,
    // SQLite Store is Send, not Sync. Interior state permits repeated MCP wire-budget
    // retries while moving exactly this connection into an explicit eager fallback.
    store: RefCell<Option<Store>>,
    eager: OnceCell<Service>,
    metadata: SnapshotMetadata,
    source: MetadataSource,
    // These belong to this owned Store's immutable pinned transaction, NEVER a global
    // generation-ID cache. They die with the reader and retain no second WAL handle.
    projected_files: OnceCell<Vec<FileInventoryEntry>>,
    projected_partial: OnceCell<bool>,
    query_page: RefCell<Option<QueryPage>>,
}
impl ReadService {
    pub fn open_selected(selector: Option<&str>, config_path: Option<&Path>) -> Result<Self> {
        let (root, config) = resolve_selection(selector, config_path)?;
        Self::open_at_root(&root, config)
    }
    pub fn open_registered(
        repo_id: &str,
        authorized_root: &Path,
        config_path: Option<&Path>,
    ) -> Result<Self> {
        let (root, config) = resolve_registered_selection(repo_id, authorized_root, config_path)?;
        Self::open_at_root(&root, config)
    }
    /// One read-only Store pinned by metadata. Legacy metadata may truthfully decode
    /// the full Snapshot; metadata_source reports that fallback, never invented headers.
    pub fn open_at_root(root: &Path, config: Config) -> Result<Self> {
        let opened = std::time::Instant::now();
        let (root, store) = super::open_store_at_root(root, &config)?;
        kortex_core::trace("open store", opened);
        let pinned = std::time::Instant::now();
        let session = store.read_session()?;
        kortex_core::trace("pin generation", pinned);
        let metadata = session.metadata().clone();
        let source = session.metadata_source();
        if metadata.root != public_path(&root) {
            return Err(Error::new(
                "INDEX_RELOCATED",
                "index belongs to another root; rebuild with index --full",
                6,
            ));
        }
        if metadata.repo_id != id(&["repository", &public_path(&root)]) {
            return Err(Error::new(
                "REPO_FORBIDDEN",
                "selection/index identity mismatch",
                8,
            ));
        }
        Ok(Self {
            root,
            config,
            store: RefCell::new(Some(store)),
            eager: OnceCell::new(),
            metadata,
            source,
            projected_files: OnceCell::new(),
            projected_partial: OnceCell::new(),
            query_page: RefCell::new(None),
        })
    }
    pub fn metadata(&self) -> &SnapshotMetadata {
        &self.metadata
    }
    pub fn metadata_source(&self) -> MetadataSource {
        self.source
    }
    /// True only after an unsupported/legacy operation explicitly materialized this reader.
    pub fn eager_materialized(&self) -> bool {
        self.eager.get().is_some()
    }
    fn with_store<T>(&self, read: impl FnOnce(&Store) -> Result<T>) -> Result<T> {
        if let Some(eager) = self.eager.get() {
            return read(&eager.store);
        }
        let borrowed = self.store.borrow();
        let store = borrowed
            .as_ref()
            .ok_or_else(|| Error::new("INTERNAL_STATE", "pinned Store is unavailable", 1))?;
        read(store)
    }
    fn check_snapshot(&self, snapshot: &Snapshot) -> Result<()> {
        if snapshot.repo_id != self.metadata.repo_id
            || snapshot.generation_id != self.metadata.generation_id
            || snapshot.root != self.metadata.root
        {
            return Err(Error::new(
                "CORRUPT_INDEX",
                "snapshot differs from pinned metadata",
                6,
            ));
        }
        Ok(())
    }
    fn materialize(&self, control: &RequestControl) -> Result<&Service> {
        control.check()?;
        if self.eager.get().is_none() {
            let loaded = std::time::Instant::now();
            execution::prefetch_freshness(&self.root, &self.config, control);
            let snapshot = self.with_store(|store| store.read_session()?.load_graph())?;
            kortex_core::trace("load snapshot", loaded);
            control.check()?;
            self.check_snapshot(&snapshot)?;
            // No fallible I/O or user callback occurs between taking and retaining Store.
            let store =
                self.store.borrow_mut().take().ok_or_else(|| {
                    Error::new("INTERNAL_STATE", "pinned Store is unavailable", 1)
                })?;
            let service = Service {
                root: self.root.clone(),
                config: self.config.clone(),
                store,
                snapshot,
            };
            self.eager
                .set(service)
                .map_err(|_| Error::new("INTERNAL_STATE", "reader was already materialized", 1))?;
        }
        self.eager
            .get()
            .ok_or_else(|| Error::new("INTERNAL_STATE", "eager reader is unavailable", 1))
    }
    pub fn file_inventory(&self, control: &RequestControl) -> Result<Vec<FileInventoryEntry>> {
        control.check()?;
        let inventory = self.with_store(|store| store.read_session()?.file_inventory())?;
        control.check()?;
        Ok(inventory)
    }
    pub fn get_symbol(&self, symbol_id: &str, control: &RequestControl) -> Result<Option<Symbol>> {
        control.check()?;
        let symbol = self.with_store(|store| store.read_session()?.get_symbol(symbol_id))?;
        control.check()?;
        Ok(symbol)
    }
    pub fn symbol_candidates(
        &self,
        filter: &SymbolFilter<'_>,
        after_id: Option<&str>,
        limit: usize,
        control: &RequestControl,
    ) -> Result<ReadPage<Symbol>> {
        control.check()?;
        let page = self.with_store(|store| {
            store
                .read_session()?
                .symbol_candidates(filter, after_id, limit)
        })?;
        control.check()?;
        Ok(page)
    }
    pub fn outgoing_edges(
        &self,
        symbol_id: &str,
        after_id: Option<&str>,
        limit: usize,
        control: &RequestControl,
    ) -> Result<ReadPage<Edge>> {
        control.check()?;
        let page = self.with_store(|store| {
            store
                .read_session()?
                .outgoing_edges(symbol_id, after_id, limit)
        })?;
        control.check()?;
        Ok(page)
    }
    pub fn incoming_edges(
        &self,
        symbol_id: &str,
        after_id: Option<&str>,
        limit: usize,
        control: &RequestControl,
    ) -> Result<ReadPage<Edge>> {
        control.check()?;
        let page = self.with_store(|store| {
            store
                .read_session()?
                .incoming_edges(symbol_id, after_id, limit)
        })?;
        control.check()?;
        Ok(page)
    }
    pub fn keyword(
        &self,
        text: &str,
        limit: usize,
        control: &RequestControl,
    ) -> Result<Vec<(String, f64)>> {
        control.check()?;
        let page = self.with_store(|store| store.read_session()?.keyword(text, limit))?;
        control.check()?;
        Ok(page)
    }
    pub fn freshness(&self) -> Result<String> {
        let control =
            RequestControl::new(Duration::from_millis(self.config.analysis.query_timeout_ms))?;
        self.freshness_with_control(&control)
    }
    pub fn freshness_with_control(&self, control: &RequestControl) -> Result<String> {
        control.check()?;
        if let Some(eager) = self.eager.get() {
            return eager.freshness_with_control(control);
        }
        let freshness = self.with_store(|store| {
            let session = store.read_session()?;
            if session.query_scope_source()? == MetadataSource::LegacySnapshot {
                return Ok(None);
            }
            self.projected_freshness(&session, control).map(Some)
        })?;
        match freshness {
            Some(value) => Ok(value),
            None => self.materialize(control)?.freshness_with_control(control),
        }
    }
    fn projected_freshness(
        &self,
        session: &kortex_storage::ReadSession<'_>,
        control: &RequestControl,
    ) -> Result<String> {
        if !execution::freshness_header(
            &self.root,
            &self.config,
            execution::FreshnessHeader {
                resolution_hash: &self.metadata.resolution_hash,
                config_hash: &self.metadata.config_hash,
                grammar_hash: &self.metadata.grammar_hash,
                git_head: &self.metadata.git_head,
            },
            control,
        )? {
            return Ok("stale".into());
        }
        if self.projected_files.get().is_none() {
            let files = session.query_file_inventory_snapshot_order()?;
            control.check()?;
            let _ = self.projected_files.set(files);
        }
        let files = self
            .projected_files
            .get()
            .ok_or_else(|| Error::new("INTERNAL_STATE", "pinned file inventory unavailable", 1))?;
        control.check()?;
        execution::freshness_files(
            &self.root,
            &self.config,
            files
                .iter()
                .map(|f| (f.path.as_str(), f.content_hash.as_str())),
            control,
        )
    }
    pub fn execute(&self, operation: &str, args: &Value) -> Result<Value> {
        let control =
            RequestControl::new(Duration::from_millis(self.config.analysis.query_timeout_ms))?;
        self.execute_with_control(operation, args, &control)
    }
    /// Shared versioned operation dispatch. Query uses real projections; unsupported
    /// operations/legacy projections explicitly materialize the SAME pinned Store.
    /// Retained fallback supports repeated MCP budget retries without reopening a reader.
    pub fn execute_with_control(
        &self,
        operation: &str,
        args: &Value,
        control: &RequestControl,
    ) -> Result<Value> {
        control.check()?;
        if let Some(eager) = self.eager.get() {
            return eager.execute_with_control(operation, args, control);
        }
        if operation == "status"
            && self.metadata.parser_diagnostic_count.is_some()
            && let Some(response) = self.projected_status(args, control)?
        {
            return Ok(response);
        }
        if operation != "query" {
            return self
                .materialize(control)?
                .execute_with_control(operation, args, control);
        }
        let context = CursorContext {
            repo_id: &self.metadata.repo_id,
            generation_id: &self.metadata.generation_id,
            config: &self.config,
        };
        let (started, control) = execution::prepare(&context, operation, args, control)?;
        let response = self.with_store(|store| {
            let session = store.read_session()?;
            if session.query_scope_source()? == MetadataSource::LegacySnapshot { return Ok(None); }
            let freshness = self.projected_freshness(&session, &control)?;
            control.check()?;
            if args.get("require_fresh").and_then(Value::as_bool) == Some(true) && freshness != "fresh" {
                return Err(Error::new("STALE_INDEX", "reindex before querying", 5));
            }
            if self.config.search.embeddings != "disabled" {
                return Err(Error::new("LOCAL_MODEL_GATE", "local inference is experimental and automatic transport activation is gated on pretrained-artifact and relevance acceptance; use explicit SDK provider integration or set search.embeddings=disabled", 7));
            }
            let limit = number(args, "limit", 20)?;
            let offset = context.cursor_offset(operation, args)?;
            let filters = kortex_search::Filters {
                language: args.get("language").and_then(Value::as_str),
                kind: args.get("kind").and_then(Value::as_str),
                path_prefix: args.get("path_prefix").and_then(Value::as_str),
            };
            let key = json!({"text":string(args, "text")?,"language":filters.language,"kind":filters.kind,"path_prefix":filters.path_prefix,"offset":offset});
            let cached = self.query_page.borrow();
            let page = cached.as_ref().filter(|page| page.key == key && limit <= page.limit);
            let (items, more) = if let Some(page) = page {
                (page.items.iter().take(limit).cloned().collect::<Vec<_>>(), page.more || page.items.len() > limit)
            } else {
                drop(cached);
                let (hits, more) = kortex_search::projected::query_projected_with_control(&session, string(args, "text")?, limit, offset, &filters, &control)?;
                let items = match serde_json::to_value(hits)? {
                    Value::Array(items) => items,
                    _ => return Err(Error::new("INTERNAL_STATE", "query page is not an array", 1)),
                };
                control.check()?;
                // Bound retained retry data independently of a caller's response budget.
                let cacheable = serde_json::to_vec(&items)?.len() <= QUERY_PAGE_CACHE_BYTES;
                *self.query_page.borrow_mut() = cacheable.then(|| QueryPage { key, limit, items:items.clone(), more });
                (items, more)
            };
            if self.projected_partial.get().is_none() {
                let presence = session.query_parser_diagnostic_presence()?;
                control.check()?;
                let partial = presence.iter().any(|f| f.has_parser_diagnostics)
                    || self.metadata.diagnostics.iter().any(|s| super::discovery_diagnostic_is_partial(s));
                let _ = self.projected_partial.set(partial);
            }
            let indexed_partial = *self.projected_partial.get().ok_or_else(|| Error::new("INTERNAL_STATE", "pinned diagnostic evidence unavailable", 1))?;
            execution::finish(&context, operation, args, execution::ResponseParts {
                started, freshness, indexed_partial, truncated: false,
                next_cursor: more.then(|| context.cursor(operation, args, offset + limit)),
                data: {
                    let mut data = json!({"items":items});
                    // Layers beside the ranked list (first page only): determined and meaning.
                    if offset == 0 && args.get("meaning").and_then(Value::as_bool) != Some(false) {
                        let name_hits: Vec<String> = data["items"].as_array().into_iter().flatten().filter_map(|h| h["symbol"]["symbol_id"].as_str().map(str::to_owned)).collect();
                        data["layers"] = match store.search_layers_with(string(args, "text")?, limit.min(20), Some(crate::meaning::shared_embedder()), &name_hits) {
                            Ok(layers) => layers,
                            Err(error) => json!({"determined":[],"meaning":[],"notes":[format!("meaning search unavailable: {error}")]}),
                        };
                    }
                    data
                },
            }, &control).map(Some)
        })?;
        match response {
            Some(value) => Ok(value),
            None => self
                .materialize(&control)?
                .execute_with_control(operation, args, &control),
        }
    }
    /// Status from recorded generation metadata, without deserializing the full snapshot.
    /// Returns None for legacy projections, which fall back to explicit materialization.
    fn projected_status(&self, args: &Value, control: &RequestControl) -> Result<Option<Value>> {
        let context = CursorContext {
            repo_id: &self.metadata.repo_id,
            generation_id: &self.metadata.generation_id,
            config: &self.config,
        };
        let (started, control) = execution::prepare(&context, "status", args, control)?;
        let phase = std::time::Instant::now();
        self.with_store(|store| {
            let session = store.read_session()?;
            if session.query_scope_source()? == MetadataSource::LegacySnapshot {
                return Ok(None);
            }
            let freshness = self.projected_freshness(&session, &control)?;
            control.check()?;
            if args.get("require_fresh").and_then(Value::as_bool) == Some(true)
                && freshness != "fresh"
            {
                return Err(Error::new("STALE_INDEX", "reindex before querying", 5));
            }
            // Leave half of the remaining deadline for the rest of the response. On a cold
            // multi-gigabyte index the check is deferred to `doctor` instead of timing out.
            kortex_core::trace("status: freshness", phase);
            let quick = std::time::Instant::now();
            let integrity = store.quick_integrity_within(control.remaining() / 2)?;
            kortex_core::trace("status: quick integrity", quick);
            control.check()?;
            let indexed_partial = self
                .metadata
                .parser_loss_count
                .or(self.metadata.parser_diagnostic_count)
                .unwrap_or_default()
                > 0
                || self
                    .metadata
                    .diagnostics
                    .iter()
                    .any(|s| super::discovery_diagnostic_is_partial(s));
            execution::finish(
                &context,
                "status",
                args,
                execution::ResponseParts {
                    started,
                    freshness,
                    indexed_partial,
                    truncated: false,
                    next_cursor: None,
                    data: super::status_data(&self.metadata, integrity),
                },
                &control,
            )
            .map(Some)
        })
    }
    /// Explicit SDK compatibility conversion, consuming this SAME pinned Store.
    pub fn into_eager(self, control: &RequestControl) -> Result<Service> {
        control.check()?;
        if let Some(eager) = self.eager.into_inner() {
            return Ok(eager);
        }
        let store = self
            .store
            .into_inner()
            .ok_or_else(|| Error::new("INTERNAL_STATE", "pinned Store is unavailable", 1))?;
        let snapshot = store.read_session()?.load()?;
        control.check()?;
        if snapshot.repo_id != self.metadata.repo_id
            || snapshot.generation_id != self.metadata.generation_id
            || snapshot.root != self.metadata.root
        {
            return Err(Error::new(
                "CORRUPT_INDEX",
                "snapshot differs from pinned metadata",
                6,
            ));
        }
        Ok(Service {
            root: self.root,
            config: self.config,
            store,
            snapshot,
        })
    }
}
