//! Compact graph overview projection for fast, memory-lean graph exploration.
//!
//! Written inside the publication transaction (and added in place to older indexes). It holds one
//! row per file and one aggregated row per (file, file, relationship kind), so an explorer can
//! draw a whole project's structure from a few thousand rows instead of reading millions of
//! symbol/edge rows or deserializing the snapshot. Symbol-level detail stays in `nodes`/`edges`
//! and is fetched with indexed lookups on demand.
use crate::{Store, WriterLock, db_error};
use kortex_core::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};

pub(crate) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS graph_overview_meta(generation_id TEXT PRIMARY KEY REFERENCES generations(id) ON DELETE CASCADE,files INTEGER NOT NULL,file_edges INTEGER NOT NULL,kinds_json TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS graph_file(generation_id TEXT NOT NULL REFERENCES generations(id) ON DELETE CASCADE,path TEXT NOT NULL,language TEXT,symbols INTEGER NOT NULL,PRIMARY KEY(generation_id,path)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS graph_external(generation_id TEXT NOT NULL REFERENCES generations(id) ON DELETE CASCADE,file_path TEXT NOT NULL,kind TEXT NOT NULL,label TEXT NOT NULL,n INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_graph_external_gen ON graph_external(generation_id);
CREATE TABLE IF NOT EXISTS graph_file_edge(generation_id TEXT NOT NULL REFERENCES generations(id) ON DELETE CASCADE,src TEXT NOT NULL,dst TEXT NOT NULL,kind TEXT NOT NULL,n INTEGER NOT NULL,inferred INTEGER NOT NULL,PRIMARY KEY(generation_id,src,dst,kind)) WITHOUT ROWID;
";
/// Calls/references that provably leave the repository, per file, labelled with what they reach
/// (`package react`, `builtin type Array`, ...). The label is read from the edge's evidence text.
pub(crate) const EXTERNAL_SQL: &str = "SELECT s.file_path AS file_path, e.kind AS kind, rtrim(substr(e.ev, instr(e.ev,'(external: ')+11), ')') AS label, count(*) AS n FROM (SELECT source_id, kind, json_extract(data_json,'$.evidence') AS ev FROM edges WHERE generation_id=?1 AND resolution='external') e JOIN nodes s ON s.generation_id=?1 AND s.id=e.source_id WHERE s.file_path IS NOT NULL AND instr(e.ev,'(external: ')>0 GROUP BY s.file_path,e.kind,label";
/// Relationship kinds that carry no dependency information for a picture of the graph.
pub const STRUCTURAL_KINDS: &str = "'DECLARES','CONTAINS','DEPENDS_ON','EXPORTS'";

/// Build the projection for one committed-or-building generation. Idempotent per generation.
pub(crate) fn write(conn: &Connection, generation: &str) -> Result<()> {
    conn.execute_batch(SCHEMA).map_err(db_error)?;
    for table in [
        "graph_file",
        "graph_file_edge",
        "graph_external",
        "graph_overview_meta",
    ] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE generation_id=?1"),
            [generation],
        )
        .map_err(db_error)?;
    }
    conn.execute(
        "INSERT INTO graph_file(generation_id,path,language,symbols) SELECT ?1,f.path,f.language,coalesce(c.n,0) FROM files f LEFT JOIN (SELECT file_path,count(*) n FROM nodes WHERE generation_id=?1 GROUP BY file_path) c ON c.file_path=f.path WHERE f.generation_id=?1",
        [generation],
    ).map_err(db_error)?;
    conn.execute(
        &format!("INSERT INTO graph_file_edge(generation_id,src,dst,kind,n,inferred) SELECT ?1,s.file_path,t.file_path,e.kind,count(*),sum(e.resolution='inferred') FROM edges e JOIN nodes s ON s.generation_id=e.generation_id AND s.id=e.source_id JOIN nodes t ON t.generation_id=e.generation_id AND t.id=e.target_id WHERE e.generation_id=?1 AND e.target_id IS NOT NULL AND e.resolution IN ('exact','inferred') AND e.kind NOT IN ({STRUCTURAL_KINDS}) AND s.file_path IS NOT NULL AND t.file_path IS NOT NULL AND s.file_path<>t.file_path GROUP BY s.file_path,t.file_path,e.kind"),
        [generation],
    ).map_err(db_error)?;
    conn.execute(
        &format!("INSERT INTO graph_external(generation_id,file_path,kind,label,n) SELECT ?1,file_path,kind,label,n FROM ({EXTERNAL_SQL})"),
        [generation],
    )
    .map_err(db_error)?;
    let kinds: Vec<String> = {
        let mut stmt = conn
            .prepare(&format!("SELECT DISTINCT kind FROM edges WHERE generation_id=?1 AND kind NOT IN ({STRUCTURAL_KINDS}) ORDER BY kind"))
            .map_err(db_error)?;
        stmt.query_map([generation], |r| r.get(0))
            .map_err(db_error)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_error)?
    };
    let files: i64 = conn
        .query_row(
            "SELECT count(*) FROM graph_file WHERE generation_id=?1",
            [generation],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    let edges: i64 = conn
        .query_row(
            "SELECT count(*) FROM graph_file_edge WHERE generation_id=?1",
            [generation],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    conn.execute(
        "INSERT INTO graph_overview_meta(generation_id,files,file_edges,kinds_json) VALUES(?1,?2,?3,?4)",
        params![generation, files, edges, serde_json::to_string(&kinds).map_err(|e| Error::new("INTERNAL_STATE", e.to_string(), 1))?],
    )
    .map_err(db_error)?;
    Ok(())
}

impl Store {
    /// Whether the active generation carries the overview projection (works on pinned readers).
    pub fn has_graph_overview(&self) -> Result<bool> {
        let table: bool = self
            .conn
            .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='graph_overview_meta')", [], |r| r.get(0))
            .map_err(db_error)?;
        if !table {
            return Ok(false);
        }
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM graph_overview_meta m JOIN index_state s ON s.active_generation_id=m.generation_id)",
                [],
                |r| r.get(0),
            )
            .map_err(db_error)
    }
    /// Add the overview to an index published before it existed. Needs the writer lock; derived
    /// data only, so the generation, nodes and edges are untouched. Returns whether it built one.
    pub fn ensure_graph_overview(&mut self, lock: &WriterLock) -> Result<bool> {
        if lock.directory != self.directory {
            return Err(Error::new(
                "WRITER_LOCK_MISMATCH",
                "writer lock belongs to another repository",
                8,
            ));
        }
        let generation: Option<String> = self
            .conn
            .query_row("SELECT g.id FROM index_state s JOIN generations g ON g.id=s.active_generation_id WHERE g.status='committed'", [], |r| r.get(0))
            .optional()
            .map_err(db_error)?;
        let generation = generation
            .ok_or_else(|| Error::new("INDEX_NOT_FOUND", "no committed generation", 3))?;
        if self.has_graph_overview()? {
            return Ok(false);
        }
        self.conn
            .pragma_update(None, "cache_size", -65_536)
            .map_err(db_error)?;
        let tx = self.conn.transaction().map_err(db_error)?;
        write(&tx, &generation)?;
        tx.commit().map_err(db_error)?;
        Ok(true)
    }
}
