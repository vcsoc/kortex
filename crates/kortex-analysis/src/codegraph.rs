//! A compact, per-snapshot symbol graph for whole-graph questions (communities, flows).
//!
//! Nodes are the snapshot's symbols numbered in file order; only resolved (exact or inferred)
//! relationships are used, so a missing edge is a missing edge and never a guessed one. Built once
//! per loaded snapshot and shared through the snapshot memo.
use kortex_core::{RequestControl, Result, Snapshot};
use std::collections::HashMap;
use std::sync::Arc;

/// How strongly a relationship ties two symbols together when clustering.
fn weight(kind: &str) -> Option<f32> {
    Some(match kind {
        "CALLS" | "INHERITS" | "IMPLEMENTS" => 1.0,
        "REFERENCES" | "USES_TYPE" | "IMPORTS" => 0.5,
        _ => return None,
    })
}
/// Documentation, data and configuration files are not part of the code graph.
fn is_code(language: &str) -> bool {
    !matches!(
        language,
        "markdown"
            | "rst"
            | "asciidoc"
            | "text"
            | "json"
            | "yaml"
            | "toml"
            | "html"
            | "document"
            | ""
    )
}
/// Weight of the tie between a symbol and the symbol that contains it (its file, class...).
pub(crate) const OWNER_WEIGHT: f32 = 0.3;
const HUB_CAP: f32 = 100.0;

#[derive(Default, Debug, Clone)]
pub(crate) struct GraphStats {
    pub calls_total: usize,
    pub calls_resolved: usize,
    pub edges_used: usize,
}
pub(crate) struct CodeGraph {
    /// (file index, symbol index) of each node.
    pub nodes: Vec<(u32, u32)>,
    pub index: HashMap<String, u32>,
    /// Resolved CALLS by caller, in edge order: offsets, callee node, edge position.
    pub call_off: Vec<u32>,
    pub call_to: Vec<u32>,
    pub call_edge: Vec<u32>,
    /// Resolved incoming CALLS / REFERENCES / USES_TYPE per node.
    pub callers: Vec<u32>,
    pub referrers: Vec<u32>,
    /// CALLS edges leaving the node that are ambiguous, unresolved or dynamic.
    pub unresolved_calls: Vec<u32>,
    /// Undirected weighted adjacency (rows sorted by neighbour, parallel edges merged).
    pub und_off: Vec<u32>,
    pub und_to: Vec<u32>,
    pub und_w: Vec<f32>,
    pub stats: GraphStats,
}
impl CodeGraph {
    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn calls(&self, node: u32) -> impl Iterator<Item = (u32, u32)> + '_ {
        let (a, b) = (
            self.call_off[node as usize] as usize,
            self.call_off[node as usize + 1] as usize,
        );
        (a..b).map(move |i| (self.call_to[i], self.call_edge[i]))
    }
    pub fn neighbours(&self, node: u32) -> impl Iterator<Item = (u32, f32)> + '_ {
        let (a, b) = (
            self.und_off[node as usize] as usize,
            self.und_off[node as usize + 1] as usize,
        );
        (a..b).map(move |i| (self.und_to[i], self.und_w[i]))
    }
    pub fn symbol<'a>(&self, snapshot: &'a Snapshot, node: u32) -> &'a kortex_core::Symbol {
        let (f, s) = self.nodes[node as usize];
        &snapshot.files[f as usize].symbols[s as usize]
    }
}

/// Whether a symbol counts as a member of a community or flow: files, locals, parameters, fields
/// and bindings take part in the graph but are not what a reader looks for.
pub(crate) fn significant(kind: &str) -> bool {
    !matches!(
        kind,
        "file"
            | "variable"
            | "parameter"
            | "import_binding"
            | "property"
            | "field"
            | "enum_member"
            | "config_key"
            | "column"
            | "index"
    )
}

pub(crate) fn code_graph(
    snapshot: &Snapshot,
    include_tests: bool,
    control: &RequestControl,
) -> Result<Arc<CodeGraph>> {
    let key = format!(
        "code-graph:{include_tests}:{}:{}:{}",
        snapshot.generation_id,
        snapshot.files.len(),
        snapshot.edges.len()
    );
    snapshot
        .memo
        .try_cached(&key, || build(snapshot, include_tests, control))
}

fn build(snapshot: &Snapshot, include_tests: bool, control: &RequestControl) -> Result<CodeGraph> {
    let started = std::time::Instant::now();
    let mut nodes = vec![];
    let mut ids: HashMap<&str, u32> = HashMap::new();
    for (f, file) in snapshot.files.iter().enumerate() {
        for (s, symbol) in file.symbols.iter().enumerate() {
            ids.entry(symbol.symbol_id.as_str())
                .or_insert(nodes.len() as u32);
            nodes.push((f as u32, s as u32));
        }
    }
    control.check()?;
    let n = nodes.len();
    let code: Vec<bool> = snapshot
        .files
        .iter()
        .map(|f| is_code(&f.language) && (include_tests || !crate::risk::is_test_path(&f.path)))
        .collect();
    let mut stats = GraphStats::default();
    let mut calls: Vec<(u32, u32, u32)> = vec![];
    let mut callers = vec![0u32; n];
    let mut referrers = vec![0u32; n];
    let mut unresolved_calls = vec![0u32; n];
    let mut ties: Vec<(u32, u32, f32)> = vec![];
    for (position, e) in snapshot.edges.iter().enumerate() {
        if position % 8192 == 0 {
            control.check()?;
        }
        let Some(&u) = ids
            .get(e.source_id.as_str())
            .filter(|u| code[nodes[**u as usize].0 as usize])
        else {
            continue;
        };
        let resolved = matches!(e.resolution.as_str(), "exact" | "inferred");
        if e.kind == "CALLS" {
            stats.calls_total += 1;
            if !resolved {
                unresolved_calls[u as usize] += 1;
            }
        }
        let Some(w) = weight(&e.kind) else { continue };
        if !resolved {
            continue;
        }
        let Some(&v) = e
            .target_id
            .as_deref()
            .and_then(|t| ids.get(t))
            .filter(|v| **v != u && code[nodes[**v as usize].0 as usize])
        else {
            continue;
        };
        stats.edges_used += 1;
        match e.kind.as_str() {
            "CALLS" => {
                stats.calls_resolved += 1;
                calls.push((u, position as u32, v));
                callers[v as usize] += 1;
            }
            "REFERENCES" | "USES_TYPE" => referrers[v as usize] += 1,
            _ => {}
        }
        ties.push((u, v, w));
    }
    // Containment: a symbol belongs with the symbol that owns it.
    for (i, &(f, s)) in nodes.iter().enumerate() {
        if !code[f as usize] {
            continue;
        }
        if let Some(owner) = snapshot.files[f as usize].symbols[s as usize]
            .owner_id
            .as_deref()
            .and_then(|o| ids.get(o))
            && *owner as usize != i
        {
            ties.push((i as u32, *owner, OWNER_WEIGHT));
        }
    }
    control.check()?;
    // Hubs (a logging helper, a shared base class) would glue unrelated code into one cluster:
    // a node with more than HUB_CAP ties spreads that much weight over all of them instead.
    let mut ties_at = vec![0u32; n];
    for (u, v, _) in &ties {
        ties_at[*u as usize] += 1;
        ties_at[*v as usize] += 1;
    }
    let damp = |at: u32| (HUB_CAP / at.max(1) as f32).min(1.0);
    for (u, v, w) in ties.iter_mut() {
        *w *= damp(ties_at[*u as usize]) * damp(ties_at[*v as usize]);
    }
    drop(ties_at);
    // Directed resolved CALLS, grouped by caller in edge order.
    calls.sort_unstable();
    let mut call_off = vec![0u32; n + 1];
    for (u, _, _) in &calls {
        call_off[*u as usize + 1] += 1;
    }
    for i in 0..n {
        call_off[i + 1] += call_off[i];
    }
    let call_to = calls.iter().map(|c| c.2).collect();
    let call_edge = calls.iter().map(|c| c.1).collect();
    drop(calls);
    // Undirected adjacency with merged parallel edges.
    let mut degree = vec![0u32; n + 1];
    for (u, v, _) in &ties {
        degree[*u as usize + 1] += 1;
        degree[*v as usize + 1] += 1;
    }
    for i in 0..n {
        degree[i + 1] += degree[i];
    }
    let mut fill = degree.clone();
    let mut raw: Vec<(u32, f32)> = vec![(0, 0.0); ties.len() * 2];
    for (u, v, w) in &ties {
        raw[fill[*u as usize] as usize] = (*v, *w);
        fill[*u as usize] += 1;
        raw[fill[*v as usize] as usize] = (*u, *w);
        fill[*v as usize] += 1;
    }
    drop(ties);
    let mut und_off = vec![0u32; n + 1];
    let mut und_to = Vec::with_capacity(raw.len());
    let mut und_w: Vec<f32> = Vec::with_capacity(raw.len());
    for u in 0..n {
        if u % 8192 == 0 {
            control.check()?;
        }
        let row = &mut raw[degree[u] as usize..degree[u + 1] as usize];
        row.sort_unstable_by_key(|(v, _)| *v);
        for (v, w) in row.iter() {
            if und_to.len() > und_off[u] as usize && und_to.last() == Some(v) {
                *und_w.last_mut().unwrap_or(&mut 0.0) += *w;
            } else {
                und_to.push(*v);
                und_w.push(*w);
            }
        }
        und_off[u + 1] = und_to.len() as u32;
    }
    kortex_core::trace("code graph: build", started);
    Ok(CodeGraph {
        nodes,
        index: ids.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
        call_off,
        call_to,
        call_edge,
        callers,
        referrers,
        unresolved_calls,
        und_off,
        und_to,
        und_w,
        stats,
    })
}
