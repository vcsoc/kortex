//! Lazy graph exploration for the browser fallback of `kortex view`.
//!
//! The whole generation is indexed once (adjacency, directory tree, name table); every request then
//! returns only the nodes a view asks for. Nodes are directories (`d:path`), files (`f:path`) or
//! symbols (`s:id`). Edges between whatever is currently visible are aggregated onto the visible
//! representative of each endpoint, so mixed granularity (an open module next to a collapsed one)
//! stays consistent. Nothing here touches the network or executes repository code.
use kortex_core::{Error, ParsedFile, Result, Snapshot, Symbol};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

const NONE: u32 = u32::MAX;
/// A node reference: kind (`d`, `f`, `s`) and index.
type Ref = (char, u32);
/// Aggregated relationship: total, inferred count, per-kind counts.
type Tally = (usize, usize, HashMap<u8, usize>);
const PAGE: usize = 250;

/// Structural or derived edges add nothing to a picture of dependencies.
fn structural(kind: &str) -> bool {
    matches!(kind, "DECLARES" | "CONTAINS" | "DEPENDS_ON" | "EXPORTS")
}
fn drawable(s: &Symbol) -> bool {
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
            | "table"
            | "view"
            | "test"
            | "doc_section"
            | "doc_requirement"
            | "route"
    )
}

struct Dir {
    path: String,
    parent: u32,
    subdirs: Vec<u32>,
    files: Vec<u32>,
    nfiles: usize,
    nsyms: usize,
    deg: usize,
}
#[derive(Clone, Copy)]
struct Link {
    src_file: u32,
    src_sym: u32,
    dst_file: u32,
    dst_sym: u32,
    kind: u8,
    inferred: bool,
}

pub struct Explorer<'a> {
    snap: &'a Snapshot,
    pub root: PathBuf,
    max_file_bytes: u64,
    freshness: String,
    syms: Vec<&'a Symbol>,
    sym_ix: HashMap<&'a str, u32>,
    sym_file: Vec<u32>,
    files: Vec<&'a ParsedFile>,
    file_ix: HashMap<&'a str, u32>,
    file_dir: Vec<u32>,
    file_syms: Vec<Vec<u32>>,
    file_deg: Vec<usize>,
    sym_deg: Vec<usize>,
    dirs: Vec<Dir>,
    dir_ix: HashMap<String, u32>,
    kinds: Vec<&'a str>,
    links: Vec<Link>,
    sym_links: Vec<Vec<u32>>,
    file_links: Vec<Vec<u32>>,
    lower_names: Vec<String>,
}

impl<'a> Explorer<'a> {
    pub fn new(snap: &'a Snapshot, root: PathBuf, max_file_bytes: u64, freshness: String) -> Self {
        let files: Vec<&ParsedFile> = snap.files.iter().collect();
        let file_ix: HashMap<&str, u32> = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.as_str(), i as u32))
            .collect();
        let mut syms: Vec<&Symbol> = vec![];
        let mut sym_file = vec![];
        let mut sym_ix = HashMap::new();
        let mut file_syms: Vec<Vec<u32>> = vec![vec![]; files.len()];
        for (fi, f) in files.iter().enumerate() {
            for s in &f.symbols {
                let i = syms.len() as u32;
                sym_ix.entry(s.symbol_id.as_str()).or_insert(i);
                if drawable(s) {
                    file_syms[fi].push(i);
                }
                syms.push(s);
                sym_file.push(fi as u32);
            }
            file_syms[fi].sort_by_key(|&i| syms[i as usize].span.start_line);
        }
        // Directory tree.
        let mut dirs = vec![Dir {
            path: String::new(),
            parent: NONE,
            subdirs: vec![],
            files: vec![],
            nfiles: 0,
            nsyms: 0,
            deg: 0,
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
        // Relationships: resolved, non-structural. Endpoints roll up to the nearest drawable symbol.
        let rep = |id: &str| -> Option<(u32, u32)> {
            let mut at = *sym_ix.get(id)?;
            for _ in 0..12 {
                let s = syms[at as usize];
                if drawable(s) {
                    return Some((sym_file[at as usize], at));
                }
                match s.owner_id.as_deref().and_then(|o| sym_ix.get(o)) {
                    Some(&o) => at = o,
                    None => break,
                }
            }
            Some((sym_file[at as usize], NONE))
        };
        let mut kinds: Vec<&str> = vec![];
        let mut kind_ix: HashMap<&str, u8> = HashMap::new();
        let mut links: Vec<Link> = vec![];
        for e in &snap.edges {
            if structural(&e.kind) || e.target_id.is_none() {
                continue;
            }
            if !matches!(e.resolution.as_str(), "exact" | "inferred") {
                continue;
            }
            let (Some((sf, ss)), Some((df, ds))) =
                (rep(&e.source_id), e.target_id.as_deref().and_then(rep))
            else {
                continue;
            };
            if sf == df && ss == ds {
                continue;
            }
            let next = kinds.len() as u8;
            let kind = *kind_ix.entry(e.kind.as_str()).or_insert_with(|| {
                kinds.push(e.kind.as_str());
                next
            });
            links.push(Link {
                src_file: sf,
                src_sym: ss,
                dst_file: df,
                dst_sym: ds,
                kind,
                inferred: e.resolution == "inferred",
            });
        }
        let mut sym_links: Vec<Vec<u32>> = vec![vec![]; syms.len()];
        let mut file_links: Vec<Vec<u32>> = vec![vec![]; files.len()];
        let mut sym_deg = vec![0usize; syms.len()];
        let mut file_deg = vec![0usize; files.len()];
        for (i, l) in links.iter().enumerate() {
            for (f, s) in [(l.src_file, l.src_sym), (l.dst_file, l.dst_sym)] {
                file_links[f as usize].push(i as u32);
                file_deg[f as usize] += 1;
                if s != NONE {
                    sym_links[s as usize].push(i as u32);
                    sym_deg[s as usize] += 1;
                }
            }
        }
        for (fi, f) in files.iter().enumerate() {
            let mut d = file_dir[fi];
            loop {
                let dir = &mut dirs[d as usize];
                dir.nfiles += 1;
                dir.nsyms += f.symbols.len();
                dir.deg += file_deg[fi];
                if dir.parent == NONE {
                    break;
                }
                d = dir.parent;
            }
        }
        let lower_names = syms.iter().map(|s| s.name.to_lowercase()).collect();
        Self {
            snap,
            root,
            max_file_bytes,
            freshness,
            syms,
            sym_ix,
            sym_file,
            files,
            file_ix,
            file_dir,
            file_syms,
            file_deg,
            sym_deg,
            dirs,
            dir_ix,
            kinds,
            links,
            sym_links,
            file_links,
            lower_names,
        }
    }

    // ---- node encoders -------------------------------------------------------------------
    fn dir_node(&self, d: u32) -> Value {
        let dir = &self.dirs[d as usize];
        let name = dir.path.rsplit('/').next().unwrap_or("");
        json!({"id":format!("d:{}",dir.path),"t":"d","name":if name.is_empty(){"/"}else{name},"path":dir.path,"files":dir.nfiles,"symbols":dir.nsyms,"deg":dir.deg})
    }
    fn file_node(&self, f: u32) -> Value {
        let file = self.files[f as usize];
        json!({"id":format!("f:{}",file.path),"t":"f","name":file.path.rsplit('/').next().unwrap_or(&file.path),"path":file.path,"lang":file.language,"symbols":file.symbols.len(),"deg":self.file_deg[f as usize]})
    }
    fn sym_node(&self, s: u32) -> Value {
        let sym = self.syms[s as usize];
        json!({"id":format!("s:{}",sym.symbol_id),"t":"s","name":sym.name,"qn":sym.qualified_name,"kind":sym.kind,"lang":sym.language,"path":sym.file_path,"line":sym.span.start_line,"sig":sym.signature.chars().take(240).collect::<String>(),"deg":self.sym_deg[s as usize]})
    }
    fn by_id(&self, id: &str) -> Option<(char, u32)> {
        let (t, rest) = id.split_at_checked(2)?;
        match t {
            "d:" => self.dir_ix.get(rest).map(|&d| ('d', d)),
            "f:" => self.file_ix.get(rest).map(|&f| ('f', f)),
            "s:" => self.sym_ix.get(rest).map(|&s| ('s', s)),
            _ => None,
        }
    }
    fn node(&self, kind: char, i: u32) -> Value {
        match kind {
            'd' => self.dir_node(i),
            'f' => self.file_node(i),
            _ => self.sym_node(i),
        }
    }

    // ---- API -----------------------------------------------------------------------------
    pub fn meta(&self) -> Value {
        let mut langs: BTreeMap<&str, usize> = BTreeMap::new();
        for f in &self.files {
            *langs.entry(f.language.as_str()).or_default() += 1;
        }
        let name = self
            .root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project");
        json!({"name":name,"generation":self.snap.generation_id,"index_status":self.freshness,"files":self.files.len(),"symbols":self.syms.len(),"relationships":self.snap.edges.len(),"drawn_relationships":self.links.len(),"edge_kinds":self.kinds,"languages":langs})
    }
    /// A practical first screen: the top of the module tree, never the whole graph.
    pub fn start(&self) -> Value {
        // Start at the root; while the picture is nearly empty, open every folder one level
        // (files already shown stay). Large repositories begin with their top-level modules.
        let root = &self.dirs[0];
        let mut shown: Vec<(char, u32)> = root.subdirs.iter().map(|&d| ('d', d)).collect();
        shown.extend(root.files.iter().map(|&f| ('f', f)));
        for _ in 0..4 {
            if shown.len() >= 8 || !shown.iter().any(|(k, _)| *k == 'd') {
                break;
            }
            let mut next = vec![];
            for (k, i) in shown {
                if k == 'd' {
                    let dir = &self.dirs[i as usize];
                    next.extend(dir.subdirs.iter().map(|&d| ('d', d)));
                    next.extend(dir.files.iter().map(|&f| ('f', f)));
                } else {
                    next.push((k, i));
                }
            }
            shown = next;
        }
        let total = shown.len();
        shown.sort_by_key(|&(k, i)| {
            std::cmp::Reverse(match k {
                'd' => self.dirs[i as usize].deg,
                _ => self.file_deg[i as usize],
            })
        });
        shown.truncate(60);
        json!({"nodes":shown.iter().map(|&(k,i)|self.node(k,i)).collect::<Vec<_>>(),"total":total})
    }
    pub fn children(&self, id: &str) -> Result<Value> {
        let (kind, i) = self
            .by_id(id)
            .ok_or_else(|| Error::new("NOT_FOUND", "unknown node", 3))?;
        let mut nodes: Vec<Value> = vec![];
        let total;
        match kind {
            'd' => {
                let dir = &self.dirs[i as usize];
                let mut subs = dir.subdirs.clone();
                subs.sort_by_key(|&d| std::cmp::Reverse(self.dirs[d as usize].deg));
                let mut files = dir.files.clone();
                files.sort_by_key(|&f| std::cmp::Reverse(self.file_deg[f as usize]));
                total = subs.len() + files.len();
                nodes.extend(subs.iter().map(|&d| self.dir_node(d)));
                nodes.extend(files.iter().map(|&f| self.file_node(f)));
            }
            'f' => {
                let all = &self.file_syms[i as usize];
                total = all.len();
                nodes.extend(all.iter().map(|&s| self.sym_node(s)));
            }
            _ => {
                total = 0;
            }
        }
        nodes.truncate(PAGE);
        Ok(json!({"nodes":nodes,"total":total,"shown":nodes.len()}))
    }
    pub fn neighbors(&self, id: &str) -> Result<Value> {
        let (kind, i) = self
            .by_id(id)
            .ok_or_else(|| Error::new("NOT_FOUND", "unknown node", 3))?;
        let mut weights: HashMap<(char, u32), usize> = HashMap::new();
        match kind {
            's' => {
                for &l in &self.sym_links[i as usize] {
                    let l = self.links[l as usize];
                    let other = if l.src_sym == i {
                        (l.dst_file, l.dst_sym)
                    } else {
                        (l.src_file, l.src_sym)
                    };
                    let key = if other.1 != NONE {
                        ('s', other.1)
                    } else {
                        ('f', other.0)
                    };
                    *weights.entry(key).or_default() += 1;
                }
            }
            'f' => {
                for &l in &self.file_links[i as usize] {
                    let l = self.links[l as usize];
                    let other = if l.src_file == i {
                        l.dst_file
                    } else {
                        l.src_file
                    };
                    if other != i {
                        *weights.entry(('f', other)).or_default() += 1;
                    }
                }
            }
            _ => {
                let inside = |f: u32| self.in_dir(f, i);
                let depth = self.dirs[i as usize].path.matches('/').count()
                    + usize::from(!self.dirs[i as usize].path.is_empty());
                for l in &self.links {
                    let (a, b) = (inside(l.src_file), inside(l.dst_file));
                    if a == b {
                        continue;
                    }
                    let other = if a { l.dst_file } else { l.src_file };
                    if let Some(d) = self.ancestor_at(self.file_dir[other as usize], depth) {
                        *weights.entry(('d', d)).or_default() += 1;
                    }
                }
            }
        }
        let mut ranked: Vec<_> = weights
            .into_iter()
            .filter(|((k, n), _)| !(*k == kind && *n == i))
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let total = ranked.len();
        ranked.truncate(60);
        Ok(
            json!({"nodes":ranked.iter().map(|((k,n),w)|{let mut v=self.node(*k,*n);v["weight"]=json!(w);v}).collect::<Vec<_>>(),"total":total}),
        )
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
    /// The ancestor directory with `depth` path segments (root is depth 0).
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
    pub fn search(&self, query: &str) -> Value {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return json!({"nodes":[]});
        }
        let mut hits: Vec<(u8, usize, Value)> = vec![];
        for (i, name) in self.lower_names.iter().enumerate() {
            let s = self.syms[i];
            if !drawable(s) {
                continue;
            }
            let rank = if *name == q {
                0
            } else if name.starts_with(&q) {
                1
            } else if name.contains(&q) {
                2
            } else if s.file_path.to_lowercase().contains(&q)
                || s.qualified_name.to_lowercase().contains(&q)
            {
                3
            } else {
                continue;
            };
            hits.push((rank, usize::MAX - self.sym_deg[i], self.sym_node(i as u32)));
        }
        for (i, f) in self.files.iter().enumerate() {
            let p = f.path.to_lowercase();
            if p.contains(&q) {
                let rank = if p.rsplit('/').next().is_some_and(|n| n.contains(&q)) {
                    1
                } else {
                    3
                };
                hits.push((
                    rank,
                    usize::MAX - self.file_deg[i],
                    self.file_node(i as u32),
                ));
            }
        }
        for (i, d) in self.dirs.iter().enumerate().skip(1) {
            if d.path.to_lowercase().contains(&q) {
                hits.push((2, usize::MAX - d.deg, self.dir_node(i as u32)));
            }
        }
        hits.sort_by_key(|h| (h.0, h.1));
        let total = hits.len();
        hits.truncate(40);
        json!({"nodes":hits.into_iter().map(|h|h.2).collect::<Vec<_>>(),"total":total})
    }
    /// Reveal a node by path: the chain of ancestors the client must open to show it.
    pub fn locate(&self, id: &str) -> Result<Value> {
        let (kind, i) = self
            .by_id(id)
            .ok_or_else(|| Error::new("NOT_FOUND", "unknown node", 3))?;
        let file = match kind {
            's' => Some(self.sym_file[i as usize]),
            'f' => Some(i),
            _ => None,
        };
        let mut chain: Vec<String> = vec![];
        let mut d = match kind {
            'd' => self.dirs[i as usize].parent,
            _ => self.file_dir[file.unwrap_or(0) as usize],
        };
        while d != NONE {
            chain.push(format!("d:{}", self.dirs[d as usize].path));
            d = self.dirs[d as usize].parent;
        }
        chain.reverse();
        if kind == 's'
            && let Some(f) = file
        {
            chain.push(format!("f:{}", self.files[f as usize].path));
        }
        Ok(json!({"open":chain}))
    }
    pub fn detail(&self, id: &str, source: bool) -> Result<Value> {
        let (kind, i) = self
            .by_id(id)
            .ok_or_else(|| Error::new("NOT_FOUND", "unknown node", 3))?;
        let mut v = self.node(kind, i);
        match kind {
            's' => {
                let s = self.syms[i as usize];
                let mut out: BTreeMap<&str, usize> = BTreeMap::new();
                let mut inn: BTreeMap<&str, usize> = BTreeMap::new();
                for &l in &self.sym_links[i as usize] {
                    let l = self.links[l as usize];
                    let k = self.kinds[l.kind as usize];
                    *if l.src_sym == i { &mut out } else { &mut inn }
                        .entry(k)
                        .or_default() += 1;
                }
                v["outgoing"] = json!(out);
                v["incoming"] = json!(inn);
                v["doc_comment"] = json!(
                    s.doc_comment
                        .as_deref()
                        .map(|d| d.chars().take(2000).collect::<String>())
                );
                v["visibility"] = json!(s.visibility);
                v["documented_by"] = self.documented_by(&s.symbol_id);
                if source {
                    v["source"] = self.source(s)?;
                }
            }
            'f' => {
                let f = self.files[i as usize];
                v["diagnostics"] = json!(f.diagnostics.iter().take(5).collect::<Vec<_>>());
            }
            _ => {}
        }
        Ok(v)
    }
    fn documented_by(&self, id: &str) -> Value {
        let mut rows = vec![];
        for e in &self.snap.edges {
            if e.target_id.as_deref() == Some(id)
                && matches!(
                    e.kind.as_str(),
                    "DOCUMENTS" | "SPECIFIES" | "MENTIONS" | "SATISFIES" | "VERIFIES"
                )
                && let Some(&s) = self.sym_ix.get(e.source_id.as_str())
            {
                let s = self.syms[s as usize];
                rows.push(json!({"relationship":e.kind,"resolution":e.resolution,"path":s.file_path,"name":s.qualified_name,"line":s.span.start_line}));
                if rows.len() >= 20 {
                    break;
                }
            }
        }
        json!(rows)
    }
    fn source(&self, s: &Symbol) -> Result<Value> {
        let file = self
            .file_ix
            .get(s.file_path.as_str())
            .map(|&f| self.files[f as usize])
            .ok_or_else(|| Error::new("NOT_FOUND", "indexed file missing", 3))?;
        let content = kortex_repo::read_confined(&self.root, &file.path, self.max_file_bytes);
        let Ok(content) = content else {
            return Ok(
                json!({"unavailable":"source cannot be read as text (binary document or missing)"}),
            );
        };
        if kortex_core::hash(&content) != file.content_hash {
            return Ok(
                json!({"unavailable":"source changed since indexing; reindex to preview it"}),
            );
        }
        let start = s.span.start_line.saturating_sub(4);
        let lines: Vec<String> = content
            .lines()
            .skip(start)
            .take(60)
            .map(|l| l.chars().take(500).collect())
            .collect();
        Ok(json!({"first":start + 1,"lines":lines}))
    }
    /// Relationships among the currently visible nodes, aggregated onto visible representatives.
    pub fn links(&self, ids: &[String]) -> Value {
        let mut vs: HashSet<u32> = HashSet::new();
        let mut vf: HashSet<u32> = HashSet::new();
        let mut vd: HashSet<u32> = HashSet::new();
        for id in ids.iter().take(4000) {
            match self.by_id(id) {
                Some(('s', i)) => {
                    vs.insert(i);
                }
                Some(('f', i)) => {
                    vf.insert(i);
                }
                Some(('d', i)) => {
                    vd.insert(i);
                }
                _ => {}
            }
        }
        let rep = |file: u32, sym: u32| -> Option<(char, u32)> {
            if sym != NONE && vs.contains(&sym) {
                return Some(('s', sym));
            }
            if vf.contains(&file) {
                return Some(('f', file));
            }
            let mut d = self.file_dir[file as usize];
            while d != NONE {
                if vd.contains(&d) {
                    return Some(('d', d));
                }
                d = self.dirs[d as usize].parent;
            }
            None
        };
        let mut agg: HashMap<(Ref, Ref), Tally> = HashMap::new();
        for l in &self.links {
            let (Some(a), Some(b)) = (rep(l.src_file, l.src_sym), rep(l.dst_file, l.dst_sym))
            else {
                continue;
            };
            if a == b {
                continue;
            }
            let e = agg.entry((a, b)).or_default();
            e.0 += 1;
            e.1 += usize::from(l.inferred);
            *e.2.entry(l.kind).or_default() += 1;
        }
        let name = |(k, i): (char, u32)| match k {
            'd' => format!("d:{}", self.dirs[i as usize].path),
            'f' => format!("f:{}", self.files[i as usize].path),
            _ => format!("s:{}", self.syms[i as usize].symbol_id),
        };
        let mut rows: Vec<_> = agg.into_iter().collect();
        rows.sort_by(|a, b| b.1.0.cmp(&a.1.0).then(a.0.cmp(&b.0)));
        let total = rows.len();
        rows.truncate(12000);
        let edges: Vec<Value> = rows
            .into_iter()
            .map(|((a, b), (n, inferred, kinds))| {
                let mut kinds: Vec<_> = kinds.into_iter().collect();
                kinds.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
                json!({"a":name(a),"b":name(b),"n":n,"inferred":inferred==n,"kinds":kinds.iter().take(5).map(|(k,c)|json!([k,c])).collect::<Vec<_>>()})
            })
            .collect();
        json!({"edges":edges,"total":total})
    }
}

/// Resolve a request path (no query string) and query pairs to a JSON response.
pub fn route(
    explorer: &Explorer<'_>,
    method: &str,
    path: &str,
    query: &HashMap<String, String>,
    body: &[u8],
) -> Result<Value> {
    let get = |k: &str| query.get(k).map(String::as_str).unwrap_or("");
    match (method, path) {
        ("GET", "/api/ping") => Ok(json!({"ok":true})),
        ("GET", "/api/meta") => Ok(explorer.meta()),
        ("GET", "/api/start") => Ok(explorer.start()),
        ("GET", "/api/children") => explorer.children(get("id")),
        ("GET", "/api/neighbors") => explorer.neighbors(get("id")),
        ("GET", "/api/search") => Ok(explorer.search(get("q"))),
        ("GET", "/api/locate") => explorer.locate(get("id")),
        ("GET", "/api/node") => explorer.detail(get("id"), get("source") == "1"),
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
            Ok(explorer.links(&ids))
        }
        _ => Err(Error::new("NOT_FOUND", "unknown endpoint", 3)),
    }
}

pub const PAGE_HTML: &str = include_str!("explorer.html");
