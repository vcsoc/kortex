//! Lazy, memory-lean graph exploration over one pinned read-only index connection.
//!
//! Opening reads only the overview projection (one row per file plus aggregated file-to-file
//! relationships: a few MB even for very large projects). Everything at symbol level is an
//! indexed lookup issued when a view asks for it, so memory stays flat and each request is
//! milliseconds regardless of repository size. Nodes are directories (`d:path`), files (`f:path`)
//! and symbols (`s:id`). Source previews are hash-checked against the indexed content.
use crate::{Store, db_error, overview::STRUCTURAL_KINDS};
use kortex_core::{Error, Result};
use rusqlite::{OptionalExtension, params, params_from_iter};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

#[path = "report.rs"]
mod report;
const NONE: u32 = u32::MAX;
const PAGE: usize = 250;
const DRAWABLE: &str = "'function','method','constructor','class','struct','enum','trait','interface','type_alias','module','namespace','table','view','test','doc_section','doc_requirement','route'";
const DOC_KINDS: &str = "'DOCUMENTS','SPECIFIES','MENTIONS','SATISFIES','VERIFIES'";
/// Documentation, requirement and configuration links: not code dependencies.
const NON_CODE: [&str; 7] = [
    "DOCUMENTS",
    "SPECIFIES",
    "MENTIONS",
    "LINKS_TO",
    "CONFIGURES",
    "SATISFIES",
    "VERIFIES",
];
/// A node reference: kind (`d`, `f`, `s`) and index (symbols use their id string elsewhere).
type Ref = (char, u32);

struct Dir {
    path: String,
    parent: u32,
    subdirs: Vec<u32>,
    files: Vec<u32>,
    nfiles: usize,
    nsyms: usize,
    deg: u64,
    /// Relationships excluding documentation/configuration links.
    code_deg: u64,
}
struct FileRow {
    path: String,
    lang: String,
    symbols: usize,
}
#[derive(Clone, Copy)]
struct FileEdge {
    src: u32,
    dst: u32,
    kind: u32,
    n: u32,
    inferred: u32,
}

pub struct GraphView {
    store: Store,
    generation: String,
    root: PathBuf,
    storage: String,
    max_file_bytes: u64,
    counts: (usize, usize, usize),
    files: Vec<FileRow>,
    file_ix: HashMap<String, u32>,
    file_dir: Vec<u32>,
    file_deg: Vec<u64>,
    file_code_deg: Vec<u64>,
    dirs: Vec<Dir>,
    dir_ix: HashMap<String, u32>,
    kinds: Vec<String>,
    kind_ix: HashMap<String, u32>,
    file_edges: Vec<FileEdge>,
    /// Bounded edge rows per symbol (other end, kind, inferred, incoming) and resolved files,
    /// reused across refreshes so adding nodes only costs the new ones.
    link_cache: RefCell<LinkCache>,
    /// Per relationship kind: how many resolved edges touch each file (inside the file or across files).
    activity: RefCell<HashMap<String, Vec<u32>>>,
    /// Per file: what it reaches outside the repository (label, kind index, count); loaded on first use.
    externals: RefCell<Option<FileExternals>>,
    /// Embedding model for the Meaning layer of search (set by the application; loaded lazily).
    embedder: std::cell::Cell<Option<&'static dyn crate::meaning::QueryEmbedder>>,
}

/// File index -> (label, kind index, count) for what the file reaches outside the repository.
type FileExternals = HashMap<u32, Vec<(String, u32, u32)>>;

#[derive(Default)]
struct LinkCache {
    rows: HashMap<String, Vec<(String, u32, bool, bool)>>,
    files: HashMap<String, Option<String>>,
}

fn like(q: &str) -> String {
    let mut s = String::from("%");
    for c in q.chars() {
        if matches!(c, '%' | '_' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s.push('%');
    s
}

impl GraphView {
    /// `store` must be a pinned read-only Store. Errors with `OVERVIEW_MISSING` for an index that
    /// predates the overview projection (see [`Store::ensure_graph_overview`]).
    pub fn open(store: Store, root: PathBuf, storage: &str, max_file_bytes: u64) -> Result<Self> {
        let metadata = store.read_session()?.metadata().clone();
        let generation = metadata.generation_id.clone();
        let conn = &store.conn;
        // A small bounded page cache; the index may be gigabytes but views touch few pages.
        conn.pragma_update(None, "cache_size", -16_384)
            .map_err(db_error)?;
        let kinds_json: Option<String> = conn
            .query_row(
                "SELECT kinds_json FROM graph_overview_meta WHERE generation_id=?1",
                [&generation],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| {
                Error::new(
                    "OVERVIEW_MISSING",
                    "index predates the graph overview; run kortex view once to add it",
                    6,
                )
            })?;
        let kinds_json = kinds_json.ok_or_else(|| {
            Error::new(
                "OVERVIEW_MISSING",
                "index predates the graph overview; run kortex view once to add it",
                6,
            )
        })?;
        let kinds: Vec<String> = serde_json::from_str(&kinds_json)
            .map_err(|e| Error::new("CORRUPT_INDEX", e.to_string(), 6))?;
        let kind_ix: HashMap<String, u32> = kinds
            .iter()
            .enumerate()
            .map(|(i, k)| (k.clone(), i as u32))
            .collect();
        let mut files: Vec<FileRow> = vec![];
        {
            let mut stmt = conn
                .prepare("SELECT path,coalesce(language,''),symbols FROM graph_file WHERE generation_id=?1 ORDER BY path")
                .map_err(db_error)?;
            let rows = stmt
                .query_map([&generation], |r| {
                    Ok(FileRow {
                        path: r.get(0)?,
                        lang: r.get(1)?,
                        symbols: r.get::<_, i64>(2)? as usize,
                    })
                })
                .map_err(db_error)?;
            for r in rows {
                files.push(r.map_err(db_error)?);
            }
        }
        let file_ix: HashMap<String, u32> = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.clone(), i as u32))
            .collect();
        let mut dirs = vec![Dir {
            path: String::new(),
            parent: NONE,
            subdirs: vec![],
            files: vec![],
            nfiles: 0,
            nsyms: 0,
            deg: 0,
            code_deg: 0,
        }];
        let mut dir_ix: HashMap<String, u32> = HashMap::from([(String::new(), 0)]);
        let mut file_dir = vec![0u32; files.len()];
        for (fi, f) in files.iter().enumerate() {
            let mut parent = 0u32;
            let parts: Vec<&str> = f.path.split('/').collect();
            let mut acc = String::new();
            for part in &parts[..parts.len().saturating_sub(1)] {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                parent = match dir_ix.get(&acc) {
                    Some(&d) => d,
                    None => {
                        let d = dirs.len() as u32;
                        dirs.push(Dir {
                            path: acc.clone(),
                            parent,
                            subdirs: vec![],
                            files: vec![],
                            nfiles: 0,
                            nsyms: 0,
                            deg: 0,
                            code_deg: 0,
                        });
                        dirs[parent as usize].subdirs.push(d);
                        dir_ix.insert(acc.clone(), d);
                        d
                    }
                };
            }
            dirs[parent as usize].files.push(fi as u32);
            file_dir[fi] = parent;
        }
        let mut file_edges = vec![];
        let mut file_deg = vec![0u64; files.len()];
        let mut file_code_deg = vec![0u64; files.len()];
        {
            let mut stmt = conn
                .prepare(
                    "SELECT src,dst,kind,n,inferred FROM graph_file_edge WHERE generation_id=?1",
                )
                .map_err(db_error)?;
            let rows = stmt
                .query_map([&generation], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                })
                .map_err(db_error)?;
            for r in rows {
                let (src, dst, kind, n, inferred) = r.map_err(db_error)?;
                let (Some(&s), Some(&d), Some(&k)) =
                    (file_ix.get(&src), file_ix.get(&dst), kind_ix.get(&kind))
                else {
                    continue;
                };
                file_deg[s as usize] += n as u64;
                file_deg[d as usize] += n as u64;
                if !NON_CODE.contains(&kind.as_str()) {
                    file_code_deg[s as usize] += n as u64;
                    file_code_deg[d as usize] += n as u64;
                }
                file_edges.push(FileEdge {
                    src: s,
                    dst: d,
                    kind: k,
                    n: n as u32,
                    inferred: inferred as u32,
                });
            }
        }
        for (fi, f) in files.iter().enumerate() {
            let mut d = file_dir[fi];
            loop {
                let dir = &mut dirs[d as usize];
                dir.nfiles += 1;
                dir.nsyms += f.symbols;
                dir.deg += file_deg[fi];
                dir.code_deg += file_code_deg[fi];
                if dir.parent == NONE {
                    break;
                }
                d = dir.parent;
            }
        }
        // Warm the OS page cache for search on a separate read-only connection, off the caller's
        // thread: the first keystroke then never pays for a cold scan of the symbol inventory.
        {
            let (root, storage, generation) =
                (root.clone(), storage.to_owned(), generation.clone());
            std::thread::spawn(move || {
                if let Ok(store) = Store::open_with_storage(&root, &storage, false) {
                    let _ = store.conn.query_row(
                        "SELECT count(*) FROM query_symbol_inventory WHERE generation_id=?1 AND (name LIKE '%\u{1}%' OR qualified_name LIKE '%\u{1}%' OR file_path LIKE '%\u{1}%')",
                        [&generation],
                        |r| r.get::<_, i64>(0),
                    );
                }
            });
        }
        Ok(Self {
            counts: (
                metadata.file_count,
                metadata.symbol_count,
                metadata.edge_count,
            ),
            store,
            generation,
            root,
            storage: storage.to_owned(),
            max_file_bytes,
            files,
            file_ix,
            file_dir,
            file_deg,
            file_code_deg,
            dirs,
            dir_ix,
            kinds,
            kind_ix,
            file_edges,
            link_cache: RefCell::default(),
            activity: RefCell::default(),
            externals: RefCell::default(),
            embedder: std::cell::Cell::new(None),
        })
    }
    pub fn generation(&self) -> &str {
        &self.generation
    }
    /// The index's active generation right now, read on a fresh connection (this view stays pinned).
    pub fn current_generation(&self) -> Result<String> {
        let store = Store::open_with_storage(&self.root, &self.storage, false)?;
        let generation = store.read_session()?.metadata().generation_id.clone();
        Ok(generation)
    }
    /// Approximate resident bytes of the in-memory overview (not the SQLite page cache).
    pub fn overview_bytes(&self) -> usize {
        self.files
            .iter()
            .map(|f| f.path.len() + f.lang.len() + 48)
            .sum::<usize>()
            + self.dirs.iter().map(|d| d.path.len() + 96).sum::<usize>()
            + self.file_edges.len() * std::mem::size_of::<FileEdge>()
    }

    // ---- encoders ---------------------------------------------------------------------
    fn dir_node(&self, d: u32) -> Value {
        let dir = &self.dirs[d as usize];
        let name = dir.path.rsplit('/').next().unwrap_or("");
        json!({"id":format!("d:{}",dir.path),"t":"d","name":if name.is_empty(){"/"}else{name},"path":dir.path,"files":dir.nfiles,"symbols":dir.nsyms,"deg":dir.deg})
    }
    fn file_node(&self, f: u32) -> Value {
        let file = &self.files[f as usize];
        json!({"id":format!("f:{}",file.path),"t":"f","name":file.path.rsplit('/').next().unwrap_or(&file.path),"path":file.path,"lang":file.lang,"symbols":file.symbols,"deg":self.file_deg[f as usize]})
    }
    fn lang_of(&self, path: &str) -> &str {
        self.file_ix
            .get(path)
            .map_or("", |&i| self.files[i as usize].lang.as_str())
    }
    fn by_id<'a>(&self, id: &'a str) -> Option<(char, &'a str)> {
        let (t, rest) = id.split_at_checked(2)?;
        match t {
            "d:" => Some(('d', rest)),
            "f:" => Some(('f', rest)),
            "s:" => Some(('s', rest)),
            _ => None,
        }
    }
    fn dir_of(&self, path: &str) -> Option<u32> {
        self.dir_ix.get(path).copied()
    }

    /// Symbol rows as nodes. `where_sql` selects from `nodes n` with `?1` bound to the generation.
    fn symbol_nodes(
        &self,
        where_sql: &str,
        args: &[&dyn rusqlite::ToSql],
        limit: usize,
    ) -> Result<Vec<Value>> {
        let sql = format!(
            "SELECT n.id,n.kind,n.name,coalesce(n.qualified_name,n.name),coalesce(n.file_path,''),coalesce(n.start_line,0),substr(coalesce(json_extract(n.data_json,'$.signature'),''),1,240),(SELECT count(*) FROM (SELECT 1 FROM edges e WHERE e.generation_id=n.generation_id AND e.source_id=n.id AND e.kind NOT IN ({STRUCTURAL_KINDS}) LIMIT 500))+(SELECT count(*) FROM (SELECT 1 FROM edges e WHERE e.generation_id=n.generation_id AND e.target_id=n.id AND e.kind NOT IN ({STRUCTURAL_KINDS}) LIMIT 500)) FROM nodes n WHERE n.generation_id=?1 AND {where_sql} LIMIT {limit}"
        );
        let mut stmt = self.store.conn.prepare_cached(&sql).map_err(db_error)?;
        let mut all: Vec<&dyn rusqlite::ToSql> = vec![&self.generation];
        all.extend_from_slice(args);
        let rows = stmt
            .query_map(params_from_iter(all), |r| {
                let path: String = r.get(4)?;
                Ok(json!({"id":format!("s:{}",r.get::<_,String>(0)?),"t":"s","kind":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,"qn":r.get::<_,String>(3)?,"lang":self.lang_of(&path),"path":path,"line":r.get::<_,i64>(5)?,"sig":r.get::<_,String>(6)?,"deg":r.get::<_,i64>(7)?}))
            })
            .map_err(db_error)?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(db_error)
    }

    // ---- API ---------------------------------------------------------------------------
    pub fn meta(&self) -> Value {
        let mut langs: BTreeMap<&str, usize> = BTreeMap::new();
        for f in &self.files {
            *langs.entry(f.lang.as_str()).or_default() += 1;
        }
        let name = self
            .root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project");
        json!({"name":name,"root":self.root.to_string_lossy(),"generation":self.generation,"files":self.counts.0,"symbols":self.counts.1,"relationships":self.counts.2,"edge_kinds":self.kinds,"languages":langs,"overview_bytes":self.overview_bytes()})
    }
    /// A practical first screen from memory only. Starts at the top of the module tree, then keeps
    /// opening the folder with the most *code* relationships (documentation links excluded) until
    /// the picture has enough nodes to show real structure, so code connections are visible at once.
    pub fn start(&self) -> Value {
        const TARGET: usize = 90;
        let code = |&(k, i): &Ref| {
            if k == 'd' {
                self.dirs[i as usize].code_deg
            } else {
                self.file_code_deg[i as usize]
            }
        };
        let root = &self.dirs[0];
        let mut shown: Vec<Ref> = root.subdirs.iter().map(|&d| ('d', d)).collect();
        shown.extend(root.files.iter().map(|&f| ('f', f)));
        for _ in 0..40 {
            if shown.len() >= TARGET {
                break;
            }
            let Some(at) = shown
                .iter()
                .enumerate()
                .filter(|(_, (k, i))| *k == 'd' && self.dirs[*i as usize].nfiles > 1)
                .max_by_key(|(_, r)| (code(r), self.dirs[r.1 as usize].nfiles))
                .map(|(at, _)| at)
            else {
                break;
            };
            let (_, d) = shown.swap_remove(at);
            let dir = &self.dirs[d as usize];
            shown.extend(dir.subdirs.iter().map(|&d| ('d', d)));
            shown.extend(dir.files.iter().map(|&f| ('f', f)));
        }
        let total = shown.len();
        shown.sort_by_key(|r| std::cmp::Reverse(code(r)));
        shown.truncate(140);
        json!({"nodes":shown.iter().map(|&(k,i)|if k=='d'{self.dir_node(i)}else{self.file_node(i)}).collect::<Vec<_>>(),"total":total})
    }
    pub fn children(&self, id: &str) -> Result<Value> {
        match self.by_id(id) {
            Some(('d', path)) => {
                let d = self
                    .dir_of(path)
                    .ok_or_else(|| Error::new("NOT_FOUND", "unknown folder", 3))?;
                let dir = &self.dirs[d as usize];
                let mut subs = dir.subdirs.clone();
                subs.sort_by_key(|&s| std::cmp::Reverse(self.dirs[s as usize].deg));
                let mut files = dir.files.clone();
                files.sort_by_key(|&f| std::cmp::Reverse(self.file_deg[f as usize]));
                let total = subs.len() + files.len();
                let mut nodes: Vec<Value> = subs.iter().map(|&s| self.dir_node(s)).collect();
                nodes.extend(files.iter().map(|&f| self.file_node(f)));
                nodes.truncate(PAGE);
                Ok(json!({"shown":nodes.len(),"total":total,"nodes":nodes}))
            }
            Some(('f', path)) => {
                self.file_ix
                    .get(path)
                    .ok_or_else(|| Error::new("NOT_FOUND", "unknown file", 3))?;
                let total: i64 = self
                    .store
                    .conn
                    .query_row(&format!("SELECT count(*) FROM nodes WHERE generation_id=?1 AND file_path=?2 AND kind IN ({DRAWABLE})"), params![self.generation, path], |r| r.get(0))
                    .map_err(db_error)?;
                let nodes = self.symbol_nodes(
                    &format!("n.file_path=?2 AND n.kind IN ({DRAWABLE}) ORDER BY n.start_line"),
                    &[&path],
                    PAGE,
                )?;
                Ok(json!({"shown":nodes.len(),"total":total,"nodes":nodes}))
            }
            Some(('s', _)) => Ok(json!({"shown":0,"total":0,"nodes":[]})),
            _ => Err(Error::new("NOT_FOUND", "unknown node", 3)),
        }
    }
    pub fn neighbors(&self, id: &str) -> Result<Value> {
        match self.by_id(id) {
            Some(('s', sid)) => {
                let own: String = self
                    .store
                    .conn
                    .query_row("SELECT coalesce(qualified_name,name) FROM nodes WHERE generation_id=?1 AND id=?2", params![self.generation, sid], |r| r.get(0))
                    .optional()
                    .map_err(db_error)?
                    .ok_or_else(|| Error::new("NOT_FOUND", "unknown symbol", 3))?;
                let own_prefix = format!("{own}::");
                // One bounded JOIN on columns only: no JSON parsing, no per-endpoint queries.
                let mut raw: Vec<(String, String, String, String, bool)> = vec![];
                for (incoming, col, other, idx) in [
                    (false, "source_id", "target_id", "idx_edges_source"),
                    (true, "target_id", "source_id", "idx_edges_target"),
                ] {
                    let sql = format!(
                        "SELECT e.{other},n.kind,coalesce(n.qualified_name,n.name),coalesce(n.file_path,'') FROM edges e INDEXED BY {idx} JOIN nodes n ON n.generation_id=e.generation_id AND n.id=e.{other} WHERE e.generation_id=?1 AND e.{col}=?2 AND e.resolution IN ('exact','inferred') AND e.kind NOT IN ({STRUCTURAL_KINDS}) LIMIT 500"
                    );
                    let mut stmt = self.store.conn.prepare_cached(&sql).map_err(db_error)?;
                    let rows = stmt
                        .query_map(params![self.generation, sid], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                            ))
                        })
                        .map_err(db_error)?;
                    for r in rows {
                        let (id, kind, qn, path) = r.map_err(db_error)?;
                        raw.push((id, kind, qn, path, incoming));
                    }
                }
                // Locals and parameters of this symbol are its own; other non-drawable endpoints
                // roll up to the drawable declaration that encloses them (by qualified name).
                let drawable = |kind: &str| DRAWABLE.contains(&format!("'{kind}'"));
                let mut wanted: HashSet<(String, String)> = HashSet::new();
                for (_, kind, qn, path, _) in &raw {
                    if !drawable(kind)
                        && !qn.starts_with(&own_prefix)
                        && let Some((parent, _)) = qn.rsplit_once("::")
                    {
                        wanted.insert((parent.to_owned(), path.clone()));
                    }
                }
                let mut parent_id: HashMap<(String, String), String> = HashMap::new();
                let list: Vec<&(String, String)> = wanted.iter().collect();
                for chunk in list.chunks(300) {
                    let marks = vec!["?"; chunk.len()].join(",");
                    let mut all: Vec<&dyn rusqlite::ToSql> = vec![&self.generation];
                    all.extend(chunk.iter().map(|(qn, _)| qn as &dyn rusqlite::ToSql));
                    let mut stmt = self
                        .store
                        .conn
                        .prepare(&format!("SELECT id,qualified_name,file_path FROM nodes WHERE generation_id=?1 AND qualified_name IN ({marks}) AND kind IN ({DRAWABLE})"))
                        .map_err(db_error)?;
                    let rows = stmt
                        .query_map(params_from_iter(all), |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                            ))
                        })
                        .map_err(db_error)?;
                    for r in rows {
                        let (id, qn, path) = r.map_err(db_error)?;
                        parent_id.entry((qn, path)).or_insert(id);
                    }
                }
                let mut weights: HashMap<String, (usize, bool, bool)> = HashMap::new();
                for (other, kind, qn, path, incoming) in raw {
                    let owner = if drawable(&kind) {
                        Some(other)
                    } else if qn.starts_with(&own_prefix) {
                        None
                    } else {
                        qn.rsplit_once("::").and_then(|(p, _)| {
                            parent_id.get(&(p.to_owned(), path.clone())).cloned()
                        })
                    };
                    if let Some(owner) = owner.filter(|o| o != sid) {
                        let e = weights.entry(owner).or_default();
                        e.0 += 1;
                        e.1 |= !incoming;
                        e.2 |= incoming;
                    }
                }
                let mut ranked: Vec<_> = weights.into_iter().collect();
                ranked.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
                let total = ranked.len();
                ranked.truncate(60);
                let ids: Vec<String> = ranked.iter().map(|r| r.0.clone()).collect();
                let by_id = self.symbols_by_ids(&ids)?;
                let nodes: Vec<Value> = ranked
                    .iter()
                    .filter_map(|(oid, (w, out, inn))| {
                        let mut v = by_id.get(oid)?.clone();
                        v["weight"] = json!(w);
                        v["dir"] = json!(if *out && *inn {
                            "both"
                        } else if *out {
                            "out"
                        } else {
                            "in"
                        });
                        Some(v)
                    })
                    .collect();
                Ok(json!({"nodes":nodes,"total":total,"bounded":true}))
            }
            Some(('f', path)) => {
                let f = *self
                    .file_ix
                    .get(path)
                    .ok_or_else(|| Error::new("NOT_FOUND", "unknown file", 3))?;
                let mut w: HashMap<u32, usize> = HashMap::new();
                for e in &self.file_edges {
                    if e.src == f {
                        *w.entry(e.dst).or_default() += e.n as usize;
                    } else if e.dst == f {
                        *w.entry(e.src).or_default() += e.n as usize;
                    }
                }
                let mut ranked: Vec<_> = w.into_iter().collect();
                ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                let total = ranked.len();
                ranked.truncate(60);
                Ok(
                    json!({"nodes":ranked.iter().map(|&(o,w)|{let mut v=self.file_node(o);v["weight"]=json!(w);v}).collect::<Vec<_>>(),"total":total}),
                )
            }
            Some(('d', path)) => {
                let d = self
                    .dir_of(path)
                    .ok_or_else(|| Error::new("NOT_FOUND", "unknown folder", 3))?;
                let depth = if path.is_empty() {
                    0
                } else {
                    path.matches('/').count() + 1
                };
                let mut w: HashMap<u32, usize> = HashMap::new();
                for e in &self.file_edges {
                    let (a, b) = (self.in_dir(e.src, d), self.in_dir(e.dst, d));
                    if a == b {
                        continue;
                    }
                    let other = if a { e.dst } else { e.src };
                    if let Some(o) = self.ancestor_at(self.file_dir[other as usize], depth) {
                        *w.entry(o).or_default() += e.n as usize;
                    }
                }
                let mut ranked: Vec<_> = w.into_iter().collect();
                ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                let total = ranked.len();
                ranked.truncate(60);
                Ok(
                    json!({"nodes":ranked.iter().map(|&(o,w)|{let mut v=self.dir_node(o);v["weight"]=json!(w);v}).collect::<Vec<_>>(),"total":total}),
                )
            }
            _ => Err(Error::new("NOT_FOUND", "unknown node", 3)),
        }
    }
    fn symbols_by_ids(&self, ids: &[String]) -> Result<HashMap<String, Value>> {
        let mut out = HashMap::new();
        for chunk in ids.chunks(200) {
            let marks = vec!["?"; chunk.len()].join(",");
            let args: Vec<&dyn rusqlite::ToSql> =
                chunk.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
            for v in self.symbol_nodes(&format!("n.id IN ({marks})"), &args, chunk.len().max(1))? {
                out.insert(v["id"].as_str().unwrap_or("")[2..].to_owned(), v);
            }
        }
        Ok(out)
    }
    fn in_dir(&self, file: u32, dir: u32) -> bool {
        let mut d = self.file_dir[file as usize];
        loop {
            if d == dir {
                return true;
            }
            let p = self.dirs[d as usize].parent;
            if p == NONE {
                return false;
            }
            d = p;
        }
    }
    fn ancestor_at(&self, mut d: u32, depth: usize) -> Option<u32> {
        let seg = |d: u32| {
            let p = &self.dirs[d as usize].path;
            if p.is_empty() {
                0
            } else {
                p.matches('/').count() + 1
            }
        };
        while seg(d) > depth {
            d = self.dirs[d as usize].parent;
            if d == NONE {
                return None;
            }
        }
        Some(d)
    }
    /// Let search use the embedded model for its Meaning layer.
    pub fn set_embedder(&self, embedder: &'static dyn crate::meaning::QueryEmbedder) {
        self.embedder.set(Some(embedder));
    }
    /// Layer 1 (words, stems, concepts, linked documents) and Layer 2 (meaning) as drawable nodes.
    fn layer_nodes(&self, q: &str) -> Value {
        let layered = match crate::meaning::layered(
            &self.store.conn,
            &self.generation,
            q,
            15,
            self.embedder.get(),
        ) {
            Ok(l) => l,
            Err(e) => {
                return json!({"determined": [], "meaning": [], "notes": [format!("meaning search unavailable: {e}")]});
            }
        };
        let ids: Vec<String> = layered
            .determined
            .iter()
            .map(|h| h.reference.clone())
            .chain(layered.meaning.iter().map(|h| h.reference.clone()))
            .filter(|r| !r.starts_with("f:"))
            .collect();
        let symbols = self.symbols_by_ids(&ids).unwrap_or_default();
        let node_of = |reference: &str| -> Option<Value> {
            if let Some(path) = reference.strip_prefix("f:") {
                return self.file_ix.get(path).map(|&f| self.file_node(f));
            }
            symbols.get(reference).cloned()
        };
        let mut determined = vec![];
        for h in &layered.determined {
            if let Some(mut n) = node_of(&h.reference) {
                n["why"] = json!(h.why);
                determined.push(n);
            }
        }
        let mut meaning = vec![];
        for h in &layered.meaning {
            if let Some(mut n) = node_of(&h.reference) {
                n["similarity"] = json!((h.similarity * 1000.0).round() / 1000.0);
                meaning.push(n);
            }
        }
        json!({"determined": determined, "meaning": meaning, "notes": layered.notes})
    }
    pub fn search(&self, query: &str) -> Result<Value> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(json!({"nodes":[]}));
        }
        let pattern = like(q);
        let prefix = {
            let mut p = like(q);
            p.pop();
            p
        };
        let lower = q.to_lowercase();
        let mut ranked: Vec<(u8, u64, Value)> = vec![];
        // The compact inventory (columns only, no JSON payloads) keeps a cold full scan to a few
        // megabytes; indexes written before it existed fall back to the nodes table.
        let order = "ORDER BY CASE WHEN name=?3 THEN 0 WHEN name LIKE ?4 ESCAPE '\\' THEN 1 WHEN name LIKE ?2 ESCAPE '\\' THEN 2 ELSE 3 END, length(name) LIMIT 40";
        let filter = format!(
            "generation_id=?1 AND (name LIKE ?2 ESCAPE '\\' OR qualified_name LIKE ?2 ESCAPE '\\' OR file_path LIKE ?2 ESCAPE '\\') AND kind IN ({DRAWABLE})"
        );
        let run = |table: &str| -> std::result::Result<Vec<String>, rusqlite::Error> {
            let mut stmt = self
                .store
                .conn
                .prepare_cached(&format!("SELECT id FROM {table} WHERE {filter} {order}"))?;
            let rows =
                stmt.query_map(params![self.generation, pattern, q, prefix], |r| r.get(0))?;
            rows.collect()
        };
        let ids = run("query_symbol_inventory")
            .or_else(|_| run("nodes"))
            .map_err(db_error)?;
        let found = self.symbols_by_ids(&ids)?;
        for id in &ids {
            if let Some(v) = found.get(id) {
                let name = v["name"].as_str().unwrap_or("").to_lowercase();
                let rank = if name == lower {
                    0
                } else if name.starts_with(&lower) {
                    1
                } else if name.contains(&lower) {
                    2
                } else {
                    3
                };
                ranked.push((rank, u64::MAX - v["deg"].as_u64().unwrap_or(0), v.clone()));
            }
        }
        for (i, f) in self.files.iter().enumerate() {
            let p = f.path.to_lowercase();
            if p.contains(&lower) {
                let rank = if p.rsplit('/').next().is_some_and(|n| n.contains(&lower)) {
                    1
                } else {
                    3
                };
                ranked.push((rank, u64::MAX - self.file_deg[i], self.file_node(i as u32)));
            }
        }
        for (i, d) in self.dirs.iter().enumerate().skip(1) {
            if d.path.to_lowercase().contains(&lower) {
                ranked.push((2, u64::MAX - d.deg, self.dir_node(i as u32)));
            }
        }
        ranked.sort_by_key(|r| (r.0, r.1));
        let total = ranked.len();
        ranked.truncate(40);
        let layers = self.layer_nodes(q);
        Ok(
            json!({"nodes":ranked.into_iter().map(|r|r.2).collect::<Vec<_>>(),"total":total,"layers":layers}),
        )
    }
    pub fn locate(&self, id: &str) -> Result<Value> {
        let (kind, rest) = self
            .by_id(id)
            .ok_or_else(|| Error::new("NOT_FOUND", "unknown node", 3))?;
        let mut file_path: Option<String> = None;
        let mut d = match kind {
            'd' => {
                self.dirs[self
                    .dir_of(rest)
                    .ok_or_else(|| Error::new("NOT_FOUND", "unknown folder", 3))?
                    as usize]
                    .parent
            }
            'f' => {
                file_path = Some(rest.to_owned());
                self.file_dir[*self
                    .file_ix
                    .get(rest)
                    .ok_or_else(|| Error::new("NOT_FOUND", "unknown file", 3))?
                    as usize]
            }
            _ => {
                let path: Option<String> = self
                    .store
                    .conn
                    .query_row(
                        "SELECT file_path FROM nodes WHERE generation_id=?1 AND id=?2",
                        params![self.generation, rest],
                        |r| r.get(0),
                    )
                    .optional()
                    .map_err(db_error)?;
                let path = path.ok_or_else(|| Error::new("NOT_FOUND", "unknown symbol", 3))?;
                let f = *self.file_ix.get(&path).ok_or_else(|| {
                    Error::new("NOT_FOUND", "symbol file is not in the overview", 3)
                })?;
                file_path = Some(path);
                self.file_dir[f as usize]
            }
        };
        let mut chain: Vec<String> = vec![];
        while d != NONE {
            chain.push(format!("d:{}", self.dirs[d as usize].path));
            d = self.dirs[d as usize].parent;
        }
        chain.reverse();
        if let Some(p) = file_path.filter(|_| kind == 's') {
            chain.push(format!("f:{p}"));
        }
        Ok(json!({"open":chain}))
    }
    /// Node details plus an `info` block: path, type, size, last modified and connection counts.
    pub fn detail(&self, id: &str, source: bool) -> Result<Value> {
        let mut v = self.detail_inner(id, source)?;
        v["info"] = self.info(id, &v);
        Ok(v)
    }
    /// Size and modification time from the working tree (never follows symlinks or leaves the root).
    fn fs_facts(&self, path: &str) -> Value {
        let rel = std::path::Path::new(path);
        if rel
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            return json!({});
        }
        let Ok(meta) = std::fs::symlink_metadata(self.root.join(rel)) else {
            return json!({"missing": true});
        };
        if meta.file_type().is_symlink() {
            return json!({"symlink": true});
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64);
        json!({"size_bytes": meta.is_file().then_some(meta.len()), "modified_epoch": modified, "modified_utc": modified.map(utc_string)})
    }
    fn info(&self, id: &str, v: &Value) -> Value {
        let Some((kind, rest)) = self.by_id(id) else {
            return json!({});
        };
        let path = if kind == 's' {
            v["path"].as_str().unwrap_or("").to_owned()
        } else {
            rest.to_owned()
        };
        let language = match kind {
            's' => v["lang"].as_str().unwrap_or("").to_owned(),
            'f' => self
                .file_ix
                .get(rest)
                .map(|&f| self.files[f as usize].lang.clone())
                .unwrap_or_default(),
            _ => String::new(),
        };
        let kind_label = match kind {
            's' => v["kind"].as_str().unwrap_or("symbol").to_owned(),
            'f' => "file".to_owned(),
            _ => "folder".to_owned(),
        };
        let extension = std::path::Path::new(&path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_owned();
        let mut info = json!({
            "path": path,
            "absolute_path": self.root.join(&path).to_string_lossy(),
            "kind": kind_label,
            "language": language,
            "extension": extension,
            "line": if kind == 's' { v["line"].clone() } else { Value::Null },
            "qualified_name": if kind == 's' { v["qn"].clone() } else { Value::Null },
        });
        if let (Some(facts), Some(obj)) = (self.fs_facts(&path).as_object(), info.as_object_mut()) {
            for (k, val) in facts {
                obj.insert(k.clone(), val.clone());
            }
        }
        let mut out: BTreeMap<String, u64> = BTreeMap::new();
        let mut inn: BTreeMap<String, u64> = BTreeMap::new();
        let scope = match kind {
            's' => {
                for (target, key) in [(&mut out, "outgoing"), (&mut inn, "incoming")] {
                    if let Some(m) = v[key].as_object() {
                        for (k, n) in m {
                            target.insert(k.clone(), n.as_u64().unwrap_or(0));
                        }
                    }
                }
                "relationships of this symbol"
            }
            'f' => {
                if let Some(&f) = self.file_ix.get(rest) {
                    for e in &self.file_edges {
                        let name = self.kinds[e.kind as usize].clone();
                        if e.src == f {
                            *out.entry(name).or_default() += e.n as u64;
                        } else if e.dst == f {
                            *inn.entry(name).or_default() += e.n as u64;
                        }
                    }
                }
                "cross-file relationships of this file"
            }
            _ => {
                if let Some(d) = self.dir_of(rest) {
                    for e in &self.file_edges {
                        let (a, b) = (self.in_dir(e.src, d), self.in_dir(e.dst, d));
                        let name = self.kinds[e.kind as usize].clone();
                        if a && !b {
                            *out.entry(name).or_default() += e.n as u64;
                        } else if b && !a {
                            *inn.entry(name).or_default() += e.n as u64;
                        }
                    }
                    info["files"] = json!(self.dirs[d as usize].nfiles);
                    info["symbols"] = json!(self.dirs[d as usize].nsyms);
                }
                "relationships crossing this folder's boundary"
            }
        };
        if let (true, Some(&f)) = (kind == 'f', self.file_ix.get(rest)) {
            info["symbols"] = json!(self.files[f as usize].symbols);
        }
        info["connections"] = json!({"outgoing": out, "incoming": inn, "scope": scope});
        info
    }
    fn detail_inner(&self, id: &str, source: bool) -> Result<Value> {
        match self.by_id(id) {
            Some(('d', path)) => {
                let d = self
                    .dir_of(path)
                    .ok_or_else(|| Error::new("NOT_FOUND", "unknown folder", 3))?;
                Ok(self.dir_node(d))
            }
            Some(('f', path)) => {
                let f = *self
                    .file_ix
                    .get(path)
                    .ok_or_else(|| Error::new("NOT_FOUND", "unknown file", 3))?;
                Ok(self.file_node(f))
            }
            Some(('s', sid)) => {
                let mut v = self
                    .symbols_by_ids(&[sid.to_owned()])?
                    .remove(sid)
                    .ok_or_else(|| Error::new("NOT_FOUND", "unknown symbol", 3))?;
                let counts = |col: &str| -> Result<BTreeMap<String, i64>> {
                    let mut stmt = self
                        .store
                        .conn
                        .prepare_cached(&format!("SELECT kind,count(*) FROM edges WHERE generation_id=?1 AND {col}=?2 AND kind NOT IN ({STRUCTURAL_KINDS}) GROUP BY kind"))
                        .map_err(db_error)?;
                    let rows = stmt
                        .query_map(params![self.generation, sid], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                        })
                        .map_err(db_error)?;
                    rows.collect::<std::result::Result<_, _>>()
                        .map_err(db_error)
                };
                v["outgoing"] = json!(counts("source_id")?);
                v["incoming"] = json!(counts("target_id")?);
                let extra: (Option<String>, Option<String>) = self
                    .store
                    .conn
                    .query_row("SELECT json_extract(data_json,'$.doc_comment'),json_extract(data_json,'$.visibility') FROM nodes WHERE generation_id=?1 AND id=?2", params![self.generation, sid], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(db_error)?;
                v["doc_comment"] = json!(extra.0.map(|d| d.chars().take(2000).collect::<String>()));
                v["visibility"] = json!(extra.1);
                let mut stmt = self
                    .store
                    .conn
                    .prepare_cached(&format!("SELECT e.kind,e.resolution,n.file_path,coalesce(n.qualified_name,n.name),coalesce(n.start_line,0) FROM edges e JOIN nodes n ON n.generation_id=e.generation_id AND n.id=e.source_id WHERE e.generation_id=?1 AND e.target_id=?2 AND e.kind IN ({DOC_KINDS}) LIMIT 20"))
                    .map_err(db_error)?;
                let docs = stmt
                    .query_map(params![self.generation, sid], |r| Ok(json!({"relationship":r.get::<_,String>(0)?,"resolution":r.get::<_,String>(1)?,"path":r.get::<_,String>(2)?,"name":r.get::<_,String>(3)?,"line":r.get::<_,i64>(4)?})))
                    .map_err(db_error)?
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .map_err(db_error)?;
                v["documented_by"] = json!(docs);
                if source {
                    v["source"] = self.source(&v)?;
                }
                Ok(v)
            }
            _ => Err(Error::new("NOT_FOUND", "unknown node", 3)),
        }
    }
    fn source(&self, symbol: &Value) -> Result<Value> {
        let path = symbol["path"].as_str().unwrap_or("");
        let expected: Option<String> = self
            .store
            .conn
            .query_row(
                "SELECT content_hash FROM files WHERE generation_id=?1 AND path=?2",
                params![self.generation, path],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_error)?;
        let Some(expected) = expected else {
            return Ok(json!({"unavailable":"indexed file missing"}));
        };
        let Ok(content) = kortex_repo::read_confined(&self.root, path, self.max_file_bytes) else {
            return Ok(
                json!({"unavailable":"source cannot be read as text (binary document or missing)"}),
            );
        };
        if kortex_core::hash(&content) != expected {
            return Ok(
                json!({"unavailable":"source changed since indexing; reindex to preview it"}),
            );
        }
        let start = (symbol["line"].as_u64().unwrap_or(1) as usize).saturating_sub(4);
        let lines: Vec<String> = content
            .lines()
            .skip(start)
            .take(60)
            .map(|l| l.chars().take(500).collect())
            .collect();
        Ok(json!({"first":start + 1,"lines":lines}))
    }
    /// Relationships among the visible nodes, aggregated onto each endpoint's visible representative.
    fn load_externals(&self) -> Result<()> {
        if self.externals.borrow().is_some() {
            return Ok(());
        }
        let table: bool = self
            .store
            .conn
            .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='graph_external')", [], |r| r.get(0))
            .map_err(db_error)?;
        let stored: bool = table
            && self
                .store
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM graph_external WHERE generation_id=?1)",
                    [&self.generation],
                    |r| r.get(0),
                )
                .map_err(db_error)?;
        let sql = if stored {
            "SELECT file_path,kind,label,n FROM graph_external WHERE generation_id=?1"
        } else {
            crate::overview::EXTERNAL_SQL // older index: derive from the edges (once, then cached)
        };
        let mut stmt = self.store.conn.prepare(sql).map_err(db_error)?;
        let rows = stmt
            .query_map([&self.generation], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .map_err(db_error)?;
        let mut map: HashMap<u32, Vec<(String, u32, u32)>> = HashMap::new();
        for row in rows {
            let (path, kind, label, n) = row.map_err(db_error)?;
            if let (Some(&f), Some(&k)) = (self.file_ix.get(&path), self.kind_ix.get(&kind)) {
                map.entry(f)
                    .or_default()
                    .push((label, k, n.clamp(0, u32::MAX as i64) as u32));
            }
        }
        *self.externals.borrow_mut() = Some(map);
        Ok(())
    }

    /// The "external" layer: for the shown nodes, dotted links to named outside things (packages,
    /// built-ins, test frameworks). Capped to the busiest 40 so the picture stays readable.
    pub fn external_layer(&self, ids: &[String]) -> Result<Value> {
        self.load_externals()?;
        let guard = self.externals.borrow();
        let map = guard.as_ref().expect("loaded");
        // (shown node, label) -> kind -> count
        let mut agg: HashMap<(String, String), HashMap<u32, u64>> = HashMap::new();
        let add_file =
            |rep: &str, f: u32, agg: &mut HashMap<(String, String), HashMap<u32, u64>>| {
                for (label, k, n) in map.get(&f).into_iter().flatten() {
                    *agg.entry((rep.to_owned(), label.clone()))
                        .or_default()
                        .entry(*k)
                        .or_default() += u64::from(*n);
                }
            };
        for id in ids.iter().take(4000) {
            match self.by_id(id) {
                Some(('f', p)) => {
                    if let Some(&f) = self.file_ix.get(p) {
                        add_file(id, f, &mut agg);
                    }
                }
                Some(('d', p)) => {
                    if let Some(d) = self.dir_of(p) {
                        for f in 0..self.files.len() as u32 {
                            if self.in_dir(f, d) {
                                add_file(id, f, &mut agg);
                            }
                        }
                    }
                }
                Some(('s', sid)) => {
                    let mut stmt = self
                        .store
                        .conn
                        .prepare_cached("SELECT kind, json_extract(data_json,'$.evidence') FROM edges INDEXED BY idx_edges_source WHERE generation_id=?1 AND source_id=?2 AND resolution='external' LIMIT 300")
                        .map_err(db_error)?;
                    let rows = stmt
                        .query_map(params![self.generation, sid], |r| {
                            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                        })
                        .map_err(db_error)?;
                    for row in rows {
                        let (kind, ev) = row.map_err(db_error)?;
                        let label = ev
                            .as_deref()
                            .and_then(|e| e.split_once("(external: "))
                            .map(|(_, t)| t.trim_end_matches(')').to_owned());
                        if let (Some(label), Some(&k)) = (label, self.kind_ix.get(&kind)) {
                            *agg.entry((id.clone(), label))
                                .or_default()
                                .entry(k)
                                .or_default() += 1;
                        }
                    }
                }
                _ => {}
            }
        }
        let mut totals: HashMap<&str, u64> = HashMap::new();
        for ((_, label), kinds) in &agg {
            *totals.entry(label.as_str()).or_default() += kinds.values().sum::<u64>();
        }
        let mut top: Vec<(&str, u64)> = totals.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        top.truncate(40);
        let keep: HashMap<&str, u64> = top.iter().copied().collect();
        let nodes: Vec<Value> = top
            .iter()
            .map(|(label, n)| {
                let (group, name) = label
                    .rsplit_once(' ')
                    .map_or(("external", *label), |(g, n)| (g, n));
                json!({"id": format!("x:{label}"), "t": "x", "name": name, "group": group, "n": n})
            })
            .collect();
        let mut edges: Vec<Value> = vec![];
        for ((rep, label), kinds) in &agg {
            if !keep.contains_key(label.as_str()) {
                continue;
            }
            let mut kinds: Vec<_> = kinds.iter().collect();
            kinds.sort_by(|x, y| y.1.cmp(x.1).then(x.0.cmp(y.0)));
            let n: u64 = kinds.iter().map(|k| *k.1).sum();
            edges.push(json!({"a": rep, "b": format!("x:{label}"), "n": n, "inferred": false, "ext": true, "kinds": kinds.iter().take(5).map(|(k, c)| json!([k, c])).collect::<Vec<_>>()}));
        }
        edges.sort_by(|a, b| {
            b["n"]
                .as_u64()
                .cmp(&a["n"].as_u64())
                .then(a["a"].as_str().cmp(&b["a"].as_str()))
                .then(a["b"].as_str().cmp(&b["b"].as_str()))
        });
        Ok(json!({"nodes": nodes, "edges": edges}))
    }

    /// Edges of one kind touching each file. The overview projection only keeps edges that cross
    /// files, but most READS/WRITES stay inside one file, so this reads the real edges (once per
    /// kind, then cached).
    fn kind_activity(&self, kind: &str) -> Result<()> {
        if self.activity.borrow().contains_key(kind) {
            return Ok(());
        }
        let mut per_file = vec![0u32; self.files.len()];
        let mut stmt = self
            .store
            .conn
            .prepare_cached(
                "SELECT s.file_path,t.file_path,count(*) FROM edges e \
                 JOIN nodes s ON s.generation_id=e.generation_id AND s.id=e.source_id \
                 JOIN nodes t ON t.generation_id=e.generation_id AND t.id=e.target_id \
                 WHERE e.generation_id=?1 AND e.kind=?2 AND e.resolution IN ('exact','inferred') \
                 GROUP BY s.file_path,t.file_path",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map(params![self.generation, kind], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(db_error)?;
        for row in rows {
            let (a, b, n) = row.map_err(db_error)?;
            let n = n.clamp(0, u32::MAX as i64) as u32;
            let fa = a.as_deref().and_then(|p| self.file_ix.get(p)).copied();
            let fb = b.as_deref().and_then(|p| self.file_ix.get(p)).copied();
            if let Some(f) = fa {
                per_file[f as usize] = per_file[f as usize].saturating_add(n);
            }
            if let (Some(f), true) = (fb, fa != fb) {
                per_file[f as usize] = per_file[f as usize].saturating_add(n);
            }
        }
        self.activity.borrow_mut().insert(kind.to_owned(), per_file);
        Ok(())
    }

    /// For the shown nodes, how many relationships of the chosen kinds each one takes part in
    /// (folders: everything inside them). Used to highlight what a relationship filter applies to.
    pub fn activity(&self, ids: &[String], kinds: &[String]) -> Result<Value> {
        let kinds: Vec<&String> = kinds
            .iter()
            .filter(|k| self.kind_ix.contains_key(k.as_str()))
            .take(24)
            .collect();
        for k in &kinds {
            self.kind_activity(k)?;
        }
        let act = self.activity.borrow();
        let mut out = serde_json::Map::new();
        for id in ids.iter().take(4000) {
            let mut by: BTreeMap<String, u64> = BTreeMap::new();
            match self.by_id(id) {
                Some(('f', p)) => {
                    if let Some(&f) = self.file_ix.get(p) {
                        for k in &kinds {
                            let n = act[k.as_str()][f as usize];
                            if n > 0 {
                                by.insert((*k).clone(), n as u64);
                            }
                        }
                    }
                }
                Some(('d', p)) => {
                    if let Some(d) = self.dir_of(p) {
                        for f in 0..self.files.len() as u32 {
                            if !self.in_dir(f, d) {
                                continue;
                            }
                            for k in &kinds {
                                let n = act[k.as_str()][f as usize];
                                if n > 0 {
                                    *by.entry((*k).clone()).or_default() += n as u64;
                                }
                            }
                        }
                    }
                }
                Some(('s', sid)) => {
                    for k in &kinds {
                        let mut n = 0i64;
                        for (col, idx) in [
                            ("source_id", "idx_edges_source"),
                            ("target_id", "idx_edges_target"),
                        ] {
                            let sql = format!(
                                "SELECT count(*) FROM edges INDEXED BY {idx} WHERE generation_id=?1 AND {col}=?2 AND kind=?3 AND resolution IN ('exact','inferred')"
                            );
                            let mut stmt =
                                self.store.conn.prepare_cached(&sql).map_err(db_error)?;
                            n += stmt
                                .query_row(params![self.generation, sid, k.as_str()], |r| {
                                    r.get::<_, i64>(0)
                                })
                                .map_err(db_error)?;
                        }
                        if n > 0 {
                            by.insert((*k).clone(), n as u64);
                        }
                    }
                }
                _ => {}
            }
            if !by.is_empty() {
                out.insert(id.clone(), json!(by));
            }
        }
        Ok(json!({"counts": out}))
    }

    pub fn links(&self, ids: &[String]) -> Result<Value> {
        let mut vs: HashSet<String> = HashSet::new();
        let (mut vf, mut vd): (HashSet<u32>, HashSet<u32>) = (HashSet::new(), HashSet::new());
        for id in ids.iter().take(4000) {
            match self.by_id(id) {
                Some(('s', s)) => {
                    vs.insert(s.to_owned());
                }
                Some(('f', p)) => {
                    if let Some(&f) = self.file_ix.get(p) {
                        vf.insert(f);
                    }
                }
                Some(('d', p)) => {
                    if let Some(d) = self.dir_of(p) {
                        vd.insert(d);
                    }
                }
                _ => {}
            }
        }
        let rep_file = |file: u32| -> Option<(char, String)> {
            if vf.contains(&file) {
                return Some(('f', self.files[file as usize].path.clone()));
            }
            let mut d = self.file_dir[file as usize];
            while d != NONE {
                if vd.contains(&d) {
                    return Some(('d', self.dirs[d as usize].path.clone()));
                }
                d = self.dirs[d as usize].parent;
            }
            None
        };
        type Key = ((char, String), (char, String));
        let mut agg: HashMap<Key, (usize, usize, HashMap<u32, usize>)> = HashMap::new();
        let mut add =
            |a: (char, String), b: (char, String), kind: u32, n: usize, inferred: usize| {
                if a == b {
                    return;
                }
                let e = agg.entry((a, b)).or_default();
                e.0 += n;
                e.1 += inferred;
                *e.2.entry(kind).or_default() += n;
            };
        for e in &self.file_edges {
            if let (Some(a), Some(b)) = (rep_file(e.src), rep_file(e.dst)) {
                add(a, b, e.kind, e.n as usize, e.inferred as usize);
            }
        }
        // Symbol-level evidence for symbols shown individually (cached per symbol).
        let mut cache = self.link_cache.borrow_mut();
        if cache.rows.len() > 20_000 || cache.files.len() > 200_000 {
            *cache = LinkCache::default();
        }
        for sid in &vs {
            if !cache.rows.contains_key(sid) {
                let mut rows: Vec<(String, u32, bool, bool)> = vec![];
                for (incoming, col, other_col, idx) in [
                    (false, "source_id", "target_id", "idx_edges_source"),
                    (true, "target_id", "source_id", "idx_edges_target"),
                ] {
                    let sql = format!(
                        "SELECT {other_col},kind,resolution FROM edges INDEXED BY {idx} WHERE generation_id=?1 AND {col}=?2 AND resolution IN ('exact','inferred') AND kind NOT IN ({STRUCTURAL_KINDS}) LIMIT 150"
                    );
                    let mut stmt = self.store.conn.prepare_cached(&sql).map_err(db_error)?;
                    let found = stmt
                        .query_map(params![self.generation, sid], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)? == "inferred",
                            ))
                        })
                        .map_err(db_error)?;
                    for r in found {
                        let (other, kind, inferred) = r.map_err(db_error)?;
                        if let Some(&k) = self.kind_ix.get(&kind) {
                            rows.push((other, k, inferred, incoming));
                        }
                    }
                }
                cache.rows.insert(sid.clone(), rows);
            }
        }
        // Resolve every endpoint that is not itself a visible symbol to its file, in batches.
        let unknown: Vec<String> = vs
            .iter()
            .flat_map(|sid| cache.rows[sid].iter().map(|r| r.0.clone()))
            .filter(|o| !vs.contains(o) && !cache.files.contains_key(o))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        for chunk in unknown.chunks(300) {
            let marks = vec!["?"; chunk.len()].join(",");
            let mut all: Vec<&dyn rusqlite::ToSql> = vec![&self.generation];
            all.extend(chunk.iter().map(|s| s as &dyn rusqlite::ToSql));
            let mut q = self
                .store
                .conn
                .prepare(&format!(
                    "SELECT id,file_path FROM nodes WHERE generation_id=?1 AND id IN ({marks})"
                ))
                .map_err(db_error)?;
            let found = q
                .query_map(params_from_iter(all), |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
                })
                .map_err(db_error)?;
            for f in found {
                let (id, path) = f.map_err(db_error)?;
                cache.files.insert(id, path);
            }
        }
        for sid in &vs {
            for (other, k, inferred, incoming) in &cache.rows[sid] {
                let other_rep = if vs.contains(other) {
                    if *incoming {
                        continue; // counted from that symbol's own outgoing edges
                    }
                    Some(('s', other.clone()))
                } else {
                    cache
                        .files
                        .get(other)
                        .cloned()
                        .flatten()
                        .and_then(|p| self.file_ix.get(&p).copied())
                        .and_then(rep_file)
                };
                let me = ('s', sid.clone());
                if let Some(o) = other_rep {
                    if *incoming {
                        add(o, me, *k, 1, usize::from(*inferred))
                    } else {
                        add(me, o, *k, 1, usize::from(*inferred))
                    }
                }
            }
        }
        let name = |(k, v): &(char, String)| format!("{k}:{v}");
        let mut rows: Vec<_> = agg.into_iter().collect();
        rows.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
        let total = rows.len();
        rows.truncate(12000);
        let edges: Vec<Value> = rows
            .into_iter()
            .map(|((a, b), (n, inferred, kinds))| {
                let mut kinds: Vec<_> = kinds.into_iter().collect();
                kinds.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
                json!({"a":name(&a),"b":name(&b),"n":n,"inferred":inferred==n,"kinds":kinds.iter().take(5).map(|(k,c)|json!([k,c])).collect::<Vec<_>>()})
            })
            .collect();
        Ok(json!({"edges":edges,"total":total}))
    }
}

/// Route a request (no query string in `path`) to the view. Shared by the desktop app and the
/// browser fallback so both speak exactly the same protocol.
pub fn route(
    view: &GraphView,
    method: &str,
    path: &str,
    query: &HashMap<String, String>,
    body: &[u8],
) -> Result<Value> {
    let get = |k: &str| query.get(k).map(String::as_str).unwrap_or("");
    match (method, path) {
        ("GET", "/api/ping") => Ok(
            json!({"ok":true,"generation":view.generation,"current":view.current_generation().ok()}),
        ),
        ("GET", "/api/meta") => Ok(view.meta()),
        // Everything the first screen needs in one round trip (IPC latency dominates otherwise).
        ("GET", "/api/open") => {
            let start = view.start();
            let ids: Vec<String> = start["nodes"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|n| n["id"].as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            Ok(json!({"meta":view.meta(),"start":start,"links":view.links(&ids)?}))
        }
        ("GET", "/api/start") => Ok(view.start()),
        ("GET", "/api/report") => Ok(json!({"name":view.meta()["name"],"markdown":view.report()?})),
        ("GET", "/api/children") => view.children(get("id")),
        ("GET", "/api/neighbors") => view.neighbors(get("id")),
        ("GET", "/api/search") => view.search(get("q")),
        ("GET", "/api/locate") => view.locate(get("id")),
        ("GET", "/api/node") => view.detail(get("id"), get("source") == "1"),
        ("POST", "/api/links") => {
            let v: Value = serde_json::from_slice(body)
                .map_err(|e| Error::new("INVALID_INPUT", e.to_string(), 2))?;
            let ids: Vec<String> = v["ids"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            view.links(&ids)
        }
        ("POST", "/api/external") => {
            let v: Value = serde_json::from_slice(body)
                .map_err(|e| Error::new("INVALID_INPUT", e.to_string(), 2))?;
            let ids: Vec<String> = v["ids"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            view.external_layer(&ids)
        }
        ("POST", "/api/activity") => {
            let v: Value = serde_json::from_slice(body)
                .map_err(|e| Error::new("INVALID_INPUT", e.to_string(), 2))?;
            let list = |key: &str| -> Vec<String> {
                v[key]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|s| s.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            view.activity(&list("ids"), &list("kinds"))
        }
        _ => Err(Error::new("NOT_FOUND", "unknown endpoint", 3)),
    }
}

fn utc_string(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod info_tests {
    #[test]
    fn utc_string_formats_known_instants() {
        assert_eq!(super::utc_string(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(super::utc_string(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(super::utc_string(1_700_000_000), "2023-11-14 22:13:20 UTC");
    }
}
