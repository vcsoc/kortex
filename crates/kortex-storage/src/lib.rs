//! SQLite generation store. Commit publishes all graph/FTS records atomically.
mod edge_codec;
/// Explicit scratch-only API. Not used by default Store, CLI or indexer.
pub mod experimental;
pub mod graphview;
pub mod location;
mod maintenance;
pub mod meaning;
mod overview;
pub use overview::STRUCTURAL_KINDS;
mod publication;
mod reads;
pub use reads::{
    FileDiagnosticPresence, FileInventoryEntry, MetadataSource, OrderedEdge, OrderedEdgePage,
    QueryCandidateFilter, QueryCandidateInventory, ReadPage, ReadSession, STATUS_DIAGNOSTIC_SAMPLE,
    SnapshotMetadata, SymbolFilter, SymbolInventoryEntry,
};
#[cfg(test)]
#[path = "placement_tests.rs"]
mod placement_integration_tests;
#[cfg(test)]
mod query_scope_tests;
#[cfg(test)]
mod read_cache_tests;
#[cfg(test)]
mod read_candidate_tests;
#[cfg(test)]
mod read_tests;
#[cfg(test)]
mod test_support;
pub use publication::CommitTimings;
#[cfg(test)]
mod publication_tests;
#[cfg(test)]
mod recovery;
pub mod registry;
pub use maintenance::RepairReport;
pub use registry::RepositorySelection;
#[cfg(test)]
mod boundary_tests;
#[cfg(all(test, unix))]
mod permission_policy_tests;
#[cfg(test)]
mod readiness_tests;
#[cfg(test)]
mod registry_tests;
#[cfg(test)]
mod safety_tests;
use fs2::FileExt;
use kortex_core::{Error, Result, Snapshot, Symbol};
use rusqlite::{Connection, OptionalExtension, params};
#[cfg(test)]
use std::fs;
use std::{
    fs::File,
    path::{Path, PathBuf},
    time::Duration,
};

fn db_error(e: rusqlite::Error) -> Error {
    Error::new("STORAGE_ERROR", e.to_string(), 6)
}
pub struct Store {
    conn: Connection,
    // Successful validation belongs to this immutable read-only transaction, not a request.
    projection_source: std::cell::OnceCell<MetadataSource>,
    // Query approval must never authorize full graph evidence.
    query_projection: std::cell::OnceCell<(MetadataSource, bool)>,
    pub directory: PathBuf,
}
pub struct WriterLock {
    file: File,
    directory: PathBuf,
}
impl Drop for WriterLock {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}
impl Store {
    /// Compatible default repository-local placement.
    pub fn open(root: &Path, create: bool) -> Result<Self> {
        Self::open_with_storage(root, "repository", create)
    }
    pub fn directory_for(root: &Path, storage: &str) -> Result<PathBuf> {
        location::directory_for(root, storage)
    }
    pub fn open_with_storage(root: &Path, storage: &str, create: bool) -> Result<Self> {
        kortex_repo::placement::require_derived_data_support()?;
        let directory = Self::directory_for(root, storage)?;
        if !create
            && directory
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(Error::new("INDEX_NOT_FOUND", "run kortex index first", 3));
        }
        location::check_index_directory(&directory, storage, create)?;
        let db = directory.join("index.db");
        for name in [
            "index.db",
            "index.db-wal",
            "index.db-shm",
            "index.db-journal",
            "writer.lock",
        ] {
            location::check_file(&directory.join(name))?;
        }
        location::identity(&directory, root, false)?;
        if !create && !db.is_file() {
            return Err(Error::new("INDEX_NOT_FOUND", "run kortex index first", 3));
        }
        let _initialization_lock = if create {
            Some(acquire_writer(&directory)?)
        } else {
            None
        };
        let conn = if create {
            // Create privately and without following symlinks before SQLite sees the path.
            drop(location::open_private(&db, false)?);
            Connection::open_with_flags(
                &db,
                rusqlite::OpenFlags::default() | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
        } else {
            Connection::open_with_flags(
                &db,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
        }
        .map_err(db_error)?;
        conn.busy_timeout(Duration::from_secs(5))
            .map_err(db_error)?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")
            .map_err(db_error)?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(db_error)?;
        if version > 1 {
            return Err(Error::new(
                "INDEX_VERSION",
                "index created by newer Kortex; refusing migration",
                6,
            ));
        }
        if create {
            // Refuse unsupported schemas before any database-writing PRAGMA.
            // A new index frees the file's pages back to the filesystem after each publish
            // (this must be chosen before the first table exists).
            if version == 0 {
                conn.execute_batch("PRAGMA auto_vacuum=INCREMENTAL;")
                    .map_err(db_error)?;
            }
            maintenance::migrate(&conn, &directory, version)?;
            conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")
                .map_err(db_error)?;
            location::identity(&directory, root, true)?;
        } else if version != 1 {
            return Err(Error::new(
                "INDEX_VERSION",
                "unsupported index schema; rebuild the index",
                6,
            ));
        } else {
            conn.execute_batch("BEGIN DEFERRED").map_err(db_error)?;
        }
        Ok(Self {
            conn,
            projection_source: std::cell::OnceCell::new(),
            query_projection: std::cell::OnceCell::new(),
            directory,
        })
    }
    pub fn writer_lock(&self) -> Result<WriterLock> {
        acquire_writer(&self.directory)
    }
    /// The whole committed snapshot, including the function-local bindings an incremental index
    /// needs to resolve exactly like a full one.
    pub fn load(&self) -> Result<Snapshot> {
        self.load_with(true)
    }
    /// The committed graph for answering questions: declarations and relationships, without the
    /// function-local bindings (about a third of the stored facts on a large repository), which
    /// makes a command start measurably faster.
    pub fn load_graph(&self) -> Result<Snapshot> {
        self.load_with(false)
    }
    fn load_with(&self, with_locals: bool) -> Result<Snapshot> {
        let raw:Option<(String,String)>=self.conn.query_row("SELECT g.id,g.snapshot FROM index_state s JOIN generations g ON g.id=s.active_generation_id WHERE g.status='committed'",[],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(db_error)?;
        let corrupt = |e: serde_json::Error| Error::new("CORRUPT_INDEX", e.to_string(), 6);
        match raw {
            // An empty inline snapshot marks a chunked large snapshot.
            Some((generation, s)) if s.is_empty() => {
                let mut statement = self
                    .conn
                    .prepare("SELECT seq,data FROM generation_snapshot_chunks WHERE generation_id=?1 ORDER BY seq")
                    .map_err(|_| Error::new("CORRUPT_INDEX", "snapshot chunks missing", 6))?;
                let mut rows = statement.query([&generation]).map_err(db_error)?;
                let mut stored: Vec<Vec<u8>> = Vec::new();
                let mut expected = 0i64;
                while let Some(row) = rows.next().map_err(db_error)? {
                    let seq: i64 = row.get(0).map_err(db_error)?;
                    if seq != expected {
                        return Err(Error::new(
                            "CORRUPT_INDEX",
                            "snapshot chunk sequence gap",
                            6,
                        ));
                    }
                    expected += 1;
                    stored.push(row.get(1).map_err(db_error)?);
                }
                if stored.first().is_some_and(|c| c.starts_with(PART_MAGIC)) {
                    return snapshot_from_parts(&stored, with_locals);
                }
                // Compressed chunks are independent, so they are inflated side by side.
                let bytes = if stored
                    .first()
                    .is_some_and(|c| c.starts_with(COMPRESSED_CHUNK_MAGIC))
                {
                    let parts: Vec<Result<Vec<u8>>> = std::thread::scope(|scope| {
                        let handles: Vec<_> = stored
                            .iter()
                            .map(|c| scope.spawn(move || inflate_chunk(c)))
                            .collect();
                        handles
                            .into_iter()
                            .map(|h| {
                                h.join().unwrap_or_else(|_| {
                                    Err(Error::new(
                                        "CORRUPT_INDEX",
                                        "snapshot chunk worker failed",
                                        6,
                                    ))
                                })
                            })
                            .collect()
                    });
                    let mut all = Vec::new();
                    for part in parts {
                        all.extend_from_slice(&part?);
                    }
                    all
                } else {
                    stored.concat()
                };
                if bytes.is_empty() {
                    return Err(Error::new("CORRUPT_INDEX", "snapshot chunks missing", 6));
                }
                serde_json::from_slice(&bytes).map_err(corrupt)
            }
            Some((_, s)) => serde_json::from_str(&s).map_err(corrupt),
            None => Err(Error::new("INDEX_NOT_FOUND", "no committed generation", 3)),
        }
    }
    pub fn commit(&mut self, snapshot: &Snapshot, lock: &WriterLock) -> Result<()> {
        self.commit_profiled(snapshot, lock).map(|_| ())
    }
    pub fn keyword(
        &self,
        generation: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<(String, f64)>> {
        let tokens: Vec<_> = query
            .split_whitespace()
            .take(32)
            .map(|s| format!("\"{}\"", s.replace('"', "\"\"")))
            .collect();
        if tokens.is_empty() {
            return Ok(vec![]);
        }
        let mut stmt=self.conn.prepare("SELECT symbol_id,bm25(symbol_fts) FROM symbol_fts WHERE symbol_fts MATCH ?1 AND generation_id=?2 ORDER BY bm25(symbol_fts),symbol_id LIMIT ?3").map_err(db_error)?;
        stmt.query_map(
            params![tokens.join(" OR "), generation, limit as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(db_error)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db_error)
    }
    /// Full SQLite integrity check, foreign keys, row counts and FTS identities (`doctor`).
    pub fn integrity(&self) -> Result<String> {
        let verdict = self.check_integrity(true)?;
        // A full check that passed also settles the quick one for as long as the file is untouched.
        if verdict == "ok"
            && let Some(stamp) = self.integrity_stamp()
        {
            let _ = write_private(&self.directory.join("integrity.ok"), &stamp);
        }
        Ok(verdict)
    }
    /// Bounded-cost check for routine status on multi-gigabyte indexes: SQLite
    /// `quick_check`, a single active state and active-generation row counts. Foreign-key
    /// and FTS identity cross-checks (random reads over every edge/node) are left to doctor.
    pub fn quick_integrity(&self) -> Result<String> {
        self.check_integrity(false)
    }
    /// `quick_integrity` bounded by `budget`. Returns `None` when the budget elapsed first
    /// (the check is interrupted and nothing is concluded), never a guessed result.
    pub fn quick_integrity_within(&self, budget: std::time::Duration) -> Result<Option<String>> {
        // A passing check stays valid while the index file is untouched (same size and
        // modification time, nothing pending in the WAL), so repeat calls skip the full page scan.
        let stamp = self.integrity_stamp();
        if let Some(stamp) = &stamp
            && std::fs::read_to_string(self.directory.join("integrity.ok"))
                .is_ok_and(|saved| saved.trim() == stamp)
        {
            return Ok(Some("ok".into()));
        }
        // Scanning every page of a multi-gigabyte index takes longer than a status call should:
        // leave it to `doctor`, which remembers a pass, rather than spend seconds on every call.
        let big =
            std::fs::metadata(self.directory.join("index.db")).is_ok_and(|m| m.len() > 1 << 30);
        if big {
            return Ok(None);
        }
        let result = self.quick_integrity_within_uncached(budget);
        if let (Ok(Some(verdict)), Some(stamp)) = (&result, &stamp)
            && verdict == "ok"
        {
            let _ = write_private(&self.directory.join("integrity.ok"), stamp);
        }
        result
    }
    /// Size and modification time of the index file; `None` while a WAL has pending changes.
    fn integrity_stamp(&self) -> Option<String> {
        let db = std::fs::metadata(self.directory.join("index.db")).ok()?;
        if std::fs::metadata(self.directory.join("index.db-wal")).is_ok_and(|w| w.len() > 0) {
            return None;
        }
        let mtime = db
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_nanos();
        Some(format!("{}:{mtime}", db.len()))
    }
    fn quick_integrity_within_uncached(
        &self,
        budget: std::time::Duration,
    ) -> Result<Option<String>> {
        let handle = self.conn.get_interrupt_handle();
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let timer = std::thread::spawn(move || {
            if wait.recv_timeout(budget) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                handle.interrupt();
                true
            } else {
                false
            }
        });
        let result = self.check_integrity(false);
        let _ = done.send(());
        let interrupted = timer.join().unwrap_or(true);
        match result {
            Err(error) if interrupted && error.message.contains("interrupt") => Ok(None),
            // A late interrupt can land after the check completed; the result stands.
            result => result.map(Some),
        }
    }
    /// Active generation identity and expected row counts. The full check always decodes
    /// the committed snapshot (detecting its corruption); the quick check uses recorded
    /// metadata when present, avoiding deserialization of a multi-gigabyte snapshot.
    fn expected_counts(&self, full: bool) -> Result<(String, usize, usize, usize)> {
        let recorded: Option<String> = if full {
            None
        } else {
            self
            .conn
            .query_row(
                "SELECT m.metadata_json FROM index_state s JOIN generation_metadata m ON m.generation_id=s.active_generation_id",
                [],
                |r| r.get(0),
            )
            .optional()
            .or_else(|e| match e {
                // Indexes written before metadata projections have no such table.
                rusqlite::Error::SqliteFailure(_, Some(ref m)) if m.contains("no such table") => Ok(None),
                e => Err(e),
            })
            .map_err(db_error)?
        };
        if let Some(raw) = recorded {
            let m: SnapshotMetadata = serde_json::from_str(&raw)
                .map_err(|e| Error::new("CORRUPT_INDEX", e.to_string(), 6))?;
            return Ok((m.generation_id, m.file_count, m.symbol_count, m.edge_count));
        }
        let snapshot = self.load()?;
        Ok((
            snapshot.generation_id.clone(),
            snapshot.files.len(),
            snapshot.symbols().count(),
            snapshot.edges.len(),
        ))
    }
    fn check_integrity(&self, full: bool) -> Result<String> {
        let pragma = if full {
            "PRAGMA integrity_check"
        } else {
            "PRAGMA quick_check"
        };
        let physical: String = self
            .conn
            .query_row(pragma, [], |r| r.get(0))
            .map_err(db_error)?;
        if physical != "ok" {
            return Ok(physical);
        }
        if full {
            let broken_foreign_key = self
                .conn
                .prepare("PRAGMA foreign_key_check")
                .map_err(db_error)?
                .exists([])
                .map_err(db_error)?;
            if broken_foreign_key {
                return Err(Error::new(
                    "CORRUPT_INDEX",
                    "foreign key integrity failure",
                    6,
                ));
            }
        }
        let states: i64 = self
            .conn
            .query_row("SELECT count(*) FROM index_state", [], |r| r.get(0))
            .map_err(db_error)?;
        if states == 0 {
            return Ok(physical);
        }
        if states != 1 {
            return Err(Error::new(
                "CORRUPT_INDEX",
                "index contains multiple repository states",
                6,
            ));
        }
        let (generation, files, symbols, edges) = self.expected_counts(full)?;
        let tables: &[(&str, usize)] = if full {
            &[
                ("files", files),
                ("nodes", symbols),
                ("edges", edges),
                ("symbol_fts", symbols),
            ]
        } else {
            &[("files", files), ("nodes", symbols), ("edges", edges)]
        };
        for (table, expected) in tables {
            let actual: i64 = self
                .conn
                .query_row(
                    &format!("SELECT count(*) FROM {table} WHERE generation_id=?1"),
                    [&generation],
                    |r| r.get(0),
                )
                .map_err(db_error)?;
            if actual != *expected as i64 {
                return Err(Error::new(
                    "CORRUPT_INDEX",
                    format!("active generation {table} count differs from committed snapshot"),
                    6,
                ));
            }
        }
        if !full {
            return Ok(physical);
        }
        // FTS identity fields are UNINDEXED. A correlated NOT EXISTS scanned the
        // entire FTS table for each node (quadratic at reference scale). Materialize
        // the identity set once; NULLs cannot mask a missing identity with NOT IN.
        let missing: i64 = self.conn.query_row("SELECT count(*) FROM nodes n WHERE n.generation_id=?1 AND (n.id IS NULL OR n.id NOT IN(SELECT symbol_id FROM symbol_fts WHERE generation_id=?1 AND symbol_id IS NOT NULL))", [&generation], |r| r.get(0)).map_err(db_error)?;
        if missing != 0 {
            return Err(Error::new(
                "CORRUPT_INDEX",
                "active generation FTS identities differ from graph",
                6,
            ));
        }
        Ok(physical)
    }
    pub fn symbol_rows(&self) -> Result<Vec<Symbol>> {
        let snap = self.load()?;
        Ok(snap.symbols().cloned().collect())
    }
}
fn acquire_writer(directory: &Path) -> Result<WriterLock> {
    location::check_directory(directory, false)?;
    let path = directory.join("writer.lock");
    let file = location::open_private(&path, false)?;
    file.try_lock_exclusive()
        .map_err(|_| Error::new("WRITER_BUSY", "another index writer holds the lock", 7))?;
    Ok(WriterLock {
        file,
        directory: directory.to_owned(),
    })
}
/// Snapshots larger than this are stored as ordered chunks of at most this size, below
/// SQLite's ~1 GB per-value limit. Smaller snapshots keep the original inline format.
pub(crate) const SNAPSHOT_CHUNK_BYTES: usize = 256 * 1024 * 1024;
#[cfg(test)]
thread_local! {
    /// Test-only override so real commits exercise chunking without gigabyte fixtures.
    pub(crate) static TEST_SNAPSHOT_CHUNK_BYTES: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}
/// Write a small file readable only by the owner.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(text.as_bytes())
}
pub(crate) fn snapshot_chunk_bytes() -> usize {
    #[cfg(test)]
    if let Some(n) = TEST_SNAPSHOT_CHUNK_BYTES.with(|c| c.get()) {
        return n;
    }
    SNAPSHOT_CHUNK_BYTES
}
/// Marks a snapshot chunk stored as raw DEFLATE (the JSON compresses about tenfold). Chunks
/// without it are the older uncompressed format and are still read.
pub(crate) const COMPRESSED_CHUNK_MAGIC: &[u8; 4] = b"KXZ1";
/// Marks the part format: each stored chunk is one self-contained piece of the snapshot (the header,
/// a batch of files, or a batch of edges) as raw DEFLATE, so the whole graph is read back in parallel.
pub(crate) const PART_MAGIC: &[u8; 4] = b"KXZ2";
/// Snapshots with at least this many files plus edges use the part format.
pub(crate) const PART_THRESHOLD: usize = 20_000;
const FILES_PER_PART: usize = 400;
const EDGES_PER_PART: usize = 40_000;

fn worker_count() -> usize {
    std::thread::available_parallelism()
        .map_or(2, usize::from)
        .clamp(1, 8)
}
/// Run `job` for every index in `0..n` on a small pool, keeping results in order.
fn parallel_map<T: Send>(n: usize, job: impl Fn(usize) -> Result<T> + Sync) -> Result<Vec<T>> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots: std::sync::Mutex<Vec<Option<Result<T>>>> =
        std::sync::Mutex::new((0..n).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..worker_count().min(n.max(1)) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= n {
                        break;
                    }
                    let result = job(i);
                    slots.lock().unwrap_or_else(|p| p.into_inner())[i] = Some(result);
                }
            });
        }
    });
    slots
        .into_inner()
        .unwrap_or_else(|p| p.into_inner())
        .into_iter()
        .map(|slot| {
            slot.unwrap_or_else(|| {
                Err(Error::new(
                    "STORAGE_ERROR",
                    "snapshot worker did not finish",
                    6,
                ))
            })
        })
        .collect()
}
fn deflate(kind: u8, json: &[u8]) -> Result<Vec<u8>> {
    use std::io::Write;
    let mut out = PART_MAGIC.to_vec();
    out.push(kind);
    let mut encoder = flate2::write::DeflateEncoder::new(out, flate2::Compression::new(3));
    encoder
        .write_all(json)
        .map_err(|e| Error::new("STORAGE_ERROR", e.to_string(), 6))?;
    encoder
        .finish()
        .map_err(|e| Error::new("STORAGE_ERROR", e.to_string(), 6))
}
/// The snapshot as independent compressed parts, built on all cores. Never forms the whole graph as one string.
pub(crate) fn snapshot_parts(snapshot: &Snapshot) -> Result<Vec<Vec<u8>>> {
    let file_parts = snapshot.files.len().div_ceil(FILES_PER_PART);
    let edge_parts = snapshot.edges.len().div_ceil(EDGES_PER_PART);
    let header = serde_json::json!({
        "repo_id": snapshot.repo_id, "root": snapshot.root, "generation_id": snapshot.generation_id, "git_head": snapshot.git_head,
        "config_hash": snapshot.config_hash, "grammar_hash": snapshot.grammar_hash, "resolution_hash": snapshot.resolution_hash,
        "diagnostics": snapshot.diagnostics,
    });
    let mut parts = vec![deflate(b'H', &serde_json::to_vec(&header)?)?];
    let local_entries: Vec<(&String, &Vec<(usize, kortex_core::Symbol)>)> =
        snapshot.locals.iter().collect();
    parts.extend(parallel_map(
        local_entries.len().div_ceil(FILES_PER_PART),
        |i| {
            let range = i * FILES_PER_PART..((i + 1) * FILES_PER_PART).min(local_entries.len());
            deflate(b'L', &serde_json::to_vec(&local_entries[range])?)
        },
    )?);
    parts.extend(parallel_map(file_parts, |i| {
        let range = i * FILES_PER_PART..((i + 1) * FILES_PER_PART).min(snapshot.files.len());
        deflate(b'F', &serde_json::to_vec(&snapshot.files[range])?)
    })?);
    parts.extend(parallel_map(edge_parts, |i| {
        let range = i * EDGES_PER_PART..((i + 1) * EDGES_PER_PART).min(snapshot.edges.len());
        deflate(b'E', &serde_json::to_vec(&snapshot.edges[range])?)
    })?);
    Ok(parts)
}
/// Rebuild a snapshot from its parts, decompressing and parsing them in parallel.
fn snapshot_from_parts(stored: &[Vec<u8>], with_locals: bool) -> Result<Snapshot> {
    use std::io::Read;
    enum Part {
        Header(Box<serde_json::Value>),
        Files(Vec<kortex_core::ParsedFile>),
        Edges(Vec<kortex_core::Edge>),
        Locals(Vec<(String, Vec<(usize, kortex_core::Symbol)>)>),
    }
    let corrupt = |m: String| Error::new("CORRUPT_INDEX", m, 6);
    let parts = parallel_map(stored.len(), |i| {
        let chunk = &stored[i];
        if chunk.len() < 5 || &chunk[..4] != PART_MAGIC {
            return Err(corrupt("snapshot part has no header".into()));
        }
        if chunk[4] == b'L' && !with_locals {
            return Ok(Part::Locals(Vec::new()));
        }
        let mut json = Vec::new();
        flate2::read::DeflateDecoder::new(&chunk[5..])
            .read_to_end(&mut json)
            .map_err(|e| corrupt(format!("snapshot part cannot be decompressed: {e}")))?;
        let bad = |e: serde_json::Error| corrupt(e.to_string());
        Ok(match chunk[4] {
            b'H' => Part::Header(Box::new(serde_json::from_slice(&json).map_err(bad)?)),
            b'F' => Part::Files(serde_json::from_slice(&json).map_err(bad)?),
            b'E' => Part::Edges(serde_json::from_slice(&json).map_err(bad)?),
            b'L' => Part::Locals(serde_json::from_slice(&json).map_err(bad)?),
            _ => return Err(corrupt("unknown snapshot part".into())),
        })
    })?;
    let mut snapshot = Snapshot::default();
    let mut have_header = false;
    for part in parts {
        match part {
            Part::Header(h) => {
                let text = |k: &str| h[k].as_str().unwrap_or("").to_owned();
                snapshot.repo_id = text("repo_id");
                snapshot.root = text("root");
                snapshot.generation_id = text("generation_id");
                snapshot.git_head = h["git_head"].as_str().map(str::to_owned);
                snapshot.config_hash = text("config_hash");
                snapshot.grammar_hash = text("grammar_hash");
                snapshot.resolution_hash = text("resolution_hash");
                snapshot.diagnostics =
                    serde_json::from_value(h["diagnostics"].clone()).unwrap_or_default();
                have_header = true;
            }
            Part::Files(mut f) => snapshot.files.append(&mut f),
            Part::Edges(mut e) => snapshot.edges.append(&mut e),
            Part::Locals(l) => snapshot.locals.extend(l),
        }
    }
    if !have_header {
        return Err(corrupt("snapshot header part missing".into()));
    }
    Ok(snapshot)
}

pub(crate) fn compress_chunk(raw: &[u8]) -> Result<Vec<u8>> {
    use std::io::Write;
    let mut out = COMPRESSED_CHUNK_MAGIC.to_vec();
    let mut encoder = flate2::write::DeflateEncoder::new(out, flate2::Compression::new(3));
    encoder
        .write_all(raw)
        .map_err(|e| Error::new("STORAGE_ERROR", e.to_string(), 6))?;
    out = encoder
        .finish()
        .map_err(|e| Error::new("STORAGE_ERROR", e.to_string(), 6))?;
    Ok(out)
}
fn inflate_chunk(stored: &[u8]) -> Result<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::DeflateDecoder::new(&stored[COMPRESSED_CHUNK_MAGIC.len()..])
        .read_to_end(&mut out)
        .map_err(|e| {
            Error::new(
                "CORRUPT_INDEX",
                format!("snapshot chunk cannot be decompressed: {e}"),
                6,
            )
        })?;
    Ok(out)
}
pub(crate) const SNAPSHOT_CHUNKS_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS generation_snapshot_chunks(generation_id TEXT NOT NULL REFERENCES generations(id) ON DELETE CASCADE,seq INTEGER NOT NULL,data BLOB NOT NULL,PRIMARY KEY(generation_id,seq));";
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS schema_migrations(version INTEGER PRIMARY KEY,applied_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS repositories(id TEXT PRIMARY KEY,root TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS generations(id TEXT PRIMARY KEY,repo_id TEXT NOT NULL REFERENCES repositories(id),status TEXT NOT NULL CHECK(status IN ('building','committed','failed')),git_head TEXT,config_hash TEXT NOT NULL,grammar_hash TEXT NOT NULL,started_at TEXT NOT NULL,committed_at TEXT,snapshot TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS files(id TEXT,generation_id TEXT REFERENCES generations(id) ON DELETE CASCADE,path TEXT NOT NULL,language TEXT,content_hash TEXT NOT NULL,size_bytes INTEGER NOT NULL,facts_json TEXT NOT NULL,PRIMARY KEY(id,generation_id));
CREATE TABLE IF NOT EXISTS nodes(id TEXT,generation_id TEXT REFERENCES generations(id) ON DELETE CASCADE,repo_id TEXT NOT NULL REFERENCES repositories(id),kind TEXT NOT NULL,name TEXT NOT NULL,qualified_name TEXT,file_path TEXT,start_line INTEGER,end_line INTEGER,data_json TEXT NOT NULL,PRIMARY KEY(id,generation_id));
CREATE TABLE IF NOT EXISTS edges(id TEXT,generation_id TEXT REFERENCES generations(id) ON DELETE CASCADE,repo_id TEXT NOT NULL REFERENCES repositories(id),source_id TEXT NOT NULL,target_id TEXT,kind TEXT NOT NULL,resolution TEXT NOT NULL,confidence REAL NOT NULL CHECK(confidence>=0 AND confidence<=1),data_json TEXT NOT NULL,PRIMARY KEY(id,generation_id),FOREIGN KEY(source_id,generation_id) REFERENCES nodes(id,generation_id),FOREIGN KEY(target_id,generation_id) REFERENCES nodes(id,generation_id));
CREATE TABLE IF NOT EXISTS symbol_aliases(repo_id TEXT,old_id TEXT,new_id TEXT,confidence REAL NOT NULL,generation_id TEXT);
CREATE TABLE IF NOT EXISTS index_state(repo_id TEXT PRIMARY KEY REFERENCES repositories(id),active_generation_id TEXT REFERENCES generations(id),index_format_version INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_nodes_lookup ON nodes(generation_id,kind,name);
CREATE INDEX IF NOT EXISTS idx_nodes_file ON nodes(generation_id,file_path);
CREATE INDEX IF NOT EXISTS idx_nodes_qualified ON nodes(generation_id,qualified_name);
CREATE INDEX IF NOT EXISTS idx_edges_source ON edges(generation_id,source_id,kind);
CREATE INDEX IF NOT EXISTS idx_edges_target ON edges(generation_id,target_id,kind);
CREATE INDEX IF NOT EXISTS idx_edges_kind ON edges(generation_id,kind,resolution,source_id,target_id);
CREATE VIRTUAL TABLE IF NOT EXISTS symbol_fts USING fts5(symbol_id UNINDEXED,generation_id UNINDEXED,name,qualified_name,file_path,text);
INSERT OR IGNORE INTO schema_migrations VALUES(1,datetime('now'));
PRAGMA user_version=1;
";

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(g: &str) -> Snapshot {
        Snapshot {
            repo_id: "repo".into(),
            root: "/sample".into(),
            generation_id: g.into(),
            ..Snapshot::default()
        }
    }
    #[test]
    fn generations_lock_restart_rollback() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Store::open(d.path(), true).unwrap();
        let l = s.writer_lock().unwrap();
        assert!(s.writer_lock().is_err());
        match Store::open(d.path(), true) {
            Ok(_) => panic!("schema initializer bypassed writer lock"),
            Err(e) => assert_eq!(e.code, "WRITER_BUSY"),
        };
        s.commit(&sample("one"), &l).unwrap();
        assert_eq!(s.load().unwrap().generation_id, "one");
        assert!(s.commit(&sample("one"), &l).is_err());
        assert_eq!(s.load().unwrap().generation_id, "one");
        s.commit(&sample("two"), &l).unwrap();
        drop(l);
        drop(s);
        let s = Store::open(d.path(), false).unwrap();
        assert_eq!(s.load().unwrap().generation_id, "two");
        assert_eq!(s.integrity().unwrap(), "ok");
    }
    #[test]
    fn corrupt_db_diagnostic() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir(d.path().join(".kortex")).unwrap();
        fs::write(d.path().join(".kortex/index.db"), "invalid database").unwrap();
        assert!(Store::open(d.path(), false).is_err());
    }
}
