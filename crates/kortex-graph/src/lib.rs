//! Bounded deterministic graph algorithms with evidence paths.
#[cfg(test)]
mod control_tests;
use kortex_core::{Edge, Error, RequestControl, Result, Snapshot};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Upstream,
    Downstream,
    Both,
}
impl Direction {
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "upstream" => Ok(Self::Upstream),
            "downstream" => Ok(Self::Downstream),
            "both" => Ok(Self::Both),
            _ => Err(Error::new(
                "INVALID_DIRECTION",
                "expected upstream, downstream or both",
                2,
            )),
        }
    }
}
#[derive(Debug, Serialize)]
pub struct Reach {
    pub symbol_id: String,
    pub depth: usize,
    pub confidence: f64,
    pub edge_path: Vec<String>,
}
#[derive(Debug, Serialize)]
pub struct Traversal {
    pub items: Vec<Reach>,
    pub edges: Vec<Edge>,
    pub truncated: bool,
    pub ambiguous_relationships: usize,
    pub unresolved_relationships: usize,
}
pub struct Limits {
    pub depth: usize,
    pub max_nodes: usize,
    pub timeout_ms: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            depth: 3,
            max_nodes: 500,
            timeout_ms: 30000,
        }
    }
}
fn dependency(e: &Edge) -> bool {
    matches!(
        e.kind.as_str(),
        "CALLS"
            | "IMPORTS"
            | "REFERENCES"
            | "DEPENDS_ON"
            | "INHERITS"
            | "IMPLEMENTS"
            | "USES_TYPE"
            | "TESTS"
    )
}
pub fn traverse(
    snapshot: &Snapshot,
    start: &str,
    direction: Direction,
    limits: &Limits,
    all_edges: bool,
) -> Result<Traversal> {
    let control = RequestControl::new(Duration::from_millis(limits.timeout_ms))?;
    traverse_with_control(snapshot, start, direction, limits, all_edges, &control)
}
/// Shared cancellation and monotonic deadline; graph policy can only shorten the deadline.
pub fn traverse_with_control(
    snapshot: &Snapshot,
    start: &str,
    direction: Direction,
    limits: &Limits,
    all_edges: bool,
    control: &RequestControl,
) -> Result<Traversal> {
    traverse_selected(snapshot, start, direction, limits, all_edges, None, control)
}
/// Restrict traversal to explicitly evidenced relationship kinds (e.g. process CALLS).
pub fn traverse_kinds(
    snapshot: &Snapshot,
    start: &str,
    direction: Direction,
    limits: &Limits,
    edge_kinds: &[&str],
) -> Result<Traversal> {
    let control = RequestControl::new(Duration::from_millis(limits.timeout_ms))?;
    traverse_kinds_with_control(snapshot, start, direction, limits, edge_kinds, &control)
}
pub fn traverse_kinds_with_control(
    snapshot: &Snapshot,
    start: &str,
    direction: Direction,
    limits: &Limits,
    edge_kinds: &[&str],
    control: &RequestControl,
) -> Result<Traversal> {
    traverse_selected(
        snapshot,
        start,
        direction,
        limits,
        false,
        Some(edge_kinds),
        control,
    )
}
/// Traversal tables for one (edge kinds, dependency-only) choice, built once per loaded snapshot
/// and shared by every traversal over it (a route listing or change analysis runs hundreds).
struct AdjacencyIndex {
    /// Resolved (exact or inferred) edges by source and by target, as positions in `snapshot.edges`.
    out: HashMap<String, Vec<u32>>,
    inn: HashMap<String, Vec<u32>>,
    /// Unresolved or dynamic edges per source node.
    unresolved: HashMap<String, u32>,
    /// Ambiguous edges by source and by each candidate.
    ambiguous: HashMap<String, Vec<u32>>,
}
impl AdjacencyIndex {
    fn neighbours<'a>(
        &self,
        snapshot: &'a Snapshot,
        node: &str,
        direction: Direction,
    ) -> Vec<(&'a str, &'a Edge)> {
        self.neighbours_at(snapshot, node, direction)
            .into_iter()
            .map(|(_, next, e)| (next, e))
            .collect()
    }
    /// Like `neighbours`, with each edge's position in `snapshot.edges`.
    fn neighbours_at<'a>(
        &self,
        snapshot: &'a Snapshot,
        node: &str,
        direction: Direction,
    ) -> Vec<(u32, &'a str, &'a Edge)> {
        let mut found: Vec<(u32, u8, &'a str, &'a Edge)> = vec![];
        if direction != Direction::Upstream
            && let Some(list) = self.out.get(node)
        {
            for &i in list {
                let e = &snapshot.edges[i as usize];
                if let Some(target) = e.target_id.as_deref() {
                    found.push((i, 0, target, e));
                }
            }
        }
        if direction != Direction::Downstream
            && let Some(list) = self.inn.get(node)
        {
            for &i in list {
                let e = &snapshot.edges[i as usize];
                found.push((i, 1, e.source_id.as_str(), e));
            }
        }
        if direction == Direction::Both {
            found.sort_by_key(|f| (f.0, f.1));
        }
        found
            .into_iter()
            .map(|(i, _, next, e)| (i, next, e))
            .collect()
    }
}
fn adjacency_index(
    snapshot: &Snapshot,
    edge_kinds: Option<&[&str]>,
    all_edges: bool,
    control: &RequestControl,
) -> Result<std::sync::Arc<AdjacencyIndex>> {
    let key = format!(
        "graph:{}:{}:{all_edges}:{}",
        snapshot.generation_id,
        snapshot.edges.len(),
        edge_kinds
            .map(|k| k.join(","))
            .unwrap_or_else(|| "*".into())
    );
    snapshot.memo.try_cached(&key, || {
        let built = Instant::now();
        let mut index = AdjacencyIndex {
            out: HashMap::new(),
            inn: HashMap::new(),
            unresolved: HashMap::new(),
            ambiguous: HashMap::new(),
        };
        for (position, e) in snapshot.edges.iter().enumerate() {
            if position % 4096 == 0 {
                control.check()?;
            }
            if edge_kinds.is_some_and(|kinds| !kinds.contains(&e.kind.as_str()))
                || (!all_edges && !dependency(e))
            {
                continue;
            }
            let at = position as u32;
            if matches!(e.resolution.as_str(), "unresolved" | "dynamic") {
                match index.unresolved.get_mut(e.source_id.as_str()) {
                    Some(n) => *n += 1,
                    None => {
                        index.unresolved.insert(e.source_id.clone(), 1);
                    }
                }
            }
            if e.resolution == "ambiguous" {
                index
                    .ambiguous
                    .entry(e.source_id.clone())
                    .or_default()
                    .push(at);
                for c in &e.candidates {
                    index.ambiguous.entry(c.clone()).or_default().push(at);
                }
            }
            // Candidate relationships never become executable/dependency paths merely because
            // malformed/legacy input happens to carry a target_id.
            if !matches!(e.resolution.as_str(), "exact" | "inferred") {
                continue;
            }
            let Some(target) = e.target_id.as_deref() else {
                continue;
            };
            match index.out.get_mut(e.source_id.as_str()) {
                Some(list) => list.push(at),
                None => {
                    index.out.insert(e.source_id.clone(), vec![at]);
                }
            }
            match index.inn.get_mut(target) {
                Some(list) => list.push(at),
                None => {
                    index.inn.insert(target.to_owned(), vec![at]);
                }
            }
        }
        kortex_core::trace("graph index", built);
        Ok(index)
    })
}
fn traverse_selected(
    snapshot: &Snapshot,
    start: &str,
    direction: Direction,
    limits: &Limits,
    all_edges: bool,
    edge_kinds: Option<&[&str]>,
    control: &RequestControl,
) -> Result<Traversal> {
    if limits.depth > 10 || limits.max_nodes == 0 || limits.max_nodes > 10000 {
        return Err(Error::new(
            "QUERY_LIMIT",
            "depth <=10 and nodes 1..10000 required",
            2,
        ));
    }
    let deadline = Instant::now()
        .checked_add(Duration::from_millis(limits.timeout_ms))
        .ok_or_else(|| Error::new("QUERY_LIMIT", "graph timeout is not representable", 2))?;
    let control = control.restrict_deadline(deadline);
    control.check()?;
    let index = adjacency_index(snapshot, edge_kinds, all_edges, &control)?;
    let mut queue = VecDeque::from([(start.to_owned(), 0, 1.0_f64, Vec::<String>::new())]);
    let mut seen = BTreeSet::from([start.to_owned()]);
    let mut items = vec![];
    let mut edges = BTreeMap::new();
    let mut truncated = false;
    while let Some((node, depth, confidence, path)) = queue.pop_front() {
        control.check()?;
        // Neighbours in edge order, as the original per-call map produced them.
        let neighbours = index.neighbours(snapshot, &node, direction);
        for (position, (next, e)) in neighbours.iter().enumerate() {
            if position % 1024 == 0 {
                control.check()?;
            }
            if depth >= limits.depth {
                if !seen.contains(*next) {
                    truncated = true;
                }
                continue;
            }
            if !seen.contains(*next) && seen.len() >= limits.max_nodes {
                truncated = true;
                continue;
            }
            edges.insert(e.id.clone(), (*e).clone());
            if seen.insert((*next).to_owned()) {
                let mut edge_path = path.clone();
                edge_path.push(e.id.clone());
                let c = confidence.min(e.confidence);
                items.push(Reach {
                    symbol_id: (*next).into(),
                    depth: depth + 1,
                    confidence: c,
                    edge_path: edge_path.clone(),
                });
                queue.push_back(((*next).into(), depth + 1, c, edge_path));
            }
        }
    }
    items.sort_by(|a, b| a.depth.cmp(&b.depth).then(a.symbol_id.cmp(&b.symbol_id)));
    let unresolved: usize = seen
        .iter()
        .map(|node| index.unresolved.get(node).copied().unwrap_or(0) as usize)
        .sum();
    let mut ambiguous_edges: BTreeSet<u32> = BTreeSet::new();
    for node in &seen {
        if let Some(list) = index.ambiguous.get(node) {
            ambiguous_edges.extend(list.iter().copied());
        }
    }
    let ambiguous = ambiguous_edges.len();
    control.check()?;
    Ok(Traversal {
        items,
        edges: edges.into_values().collect(),
        truncated,
        ambiguous_relationships: ambiguous,
        unresolved_relationships: unresolved,
    })
}
/// What a path search found, and whether the search ran out of budget before it could say there is none.
pub struct PathSearch {
    pub path: Option<Vec<Edge>>,
    /// True when the search stopped at its limit of visited symbols: "no path" then only means "none
    /// within the symbols examined".
    pub truncated: bool,
    pub visited: usize,
    pub ambiguous_relationships: usize,
    pub unresolved_relationships: usize,
}
/// The shortest chain of resolved dependency edges from `from` to `to` of at most `max_depth` hops,
/// found by searching forwards from `from` and backwards from `to` at the same time, always growing
/// the smaller side. A plain forward search from a well-connected function exhausts a node budget long
/// before it reaches a distant target; meeting in the middle examines a small fraction of the graph.
pub fn find_path_with_control(
    snapshot: &Snapshot,
    from: &str,
    to: &str,
    max_depth: usize,
    max_visited: usize,
    control: &RequestControl,
) -> Result<PathSearch> {
    control.check()?;
    if from == to {
        return Ok(PathSearch {
            path: Some(vec![]),
            truncated: false,
            visited: 1,
            ambiguous_relationships: 0,
            unresolved_relationships: 0,
        });
    }
    let index = adjacency_index(snapshot, None, false, control)?;
    // For every reached symbol: the symbol before it (on its side) and the edge between them.
    let mut forward: HashMap<String, Option<(String, u32)>> =
        HashMap::from([(from.to_owned(), None)]);
    let mut backward: HashMap<String, Option<(String, u32)>> =
        HashMap::from([(to.to_owned(), None)]);
    let mut front_f = vec![from.to_owned()];
    let mut front_b = vec![to.to_owned()];
    let (mut depth_f, mut depth_b) = (0usize, 0usize);
    let mut meet: Option<String> = None;
    let mut truncated = false;
    'search: while !front_f.is_empty() && !front_b.is_empty() && depth_f + depth_b < max_depth {
        control.check()?;
        let grow_forward = front_f.len() <= front_b.len();
        let (front, seen, other, direction) = if grow_forward {
            (&mut front_f, &mut forward, &backward, Direction::Downstream)
        } else {
            (&mut front_b, &mut backward, &forward, Direction::Upstream)
        };
        let mut next_front = vec![];
        for (n, node) in front.iter().enumerate() {
            if n % 256 == 0 {
                control.check()?;
            }
            for (position, next, _edge) in index.neighbours_at(snapshot, node, direction) {
                if seen.contains_key(next) {
                    continue;
                }
                if seen.len() + other.len() >= max_visited {
                    truncated = true;
                    break 'search;
                }
                seen.insert(next.to_owned(), Some((node.clone(), position)));
                if other.contains_key(next) {
                    meet = Some(next.to_owned());
                    break 'search;
                }
                next_front.push(next.to_owned());
            }
        }
        *front = next_front;
        if grow_forward {
            depth_f += 1;
        } else {
            depth_b += 1;
        }
    }
    let visited = forward.len() + backward.len();
    let mut path = None;
    if let Some(middle) = meet {
        let mut edges: Vec<Edge> = vec![];
        let mut at = middle.clone();
        while let Some(Some((before, position))) = forward.get(&at) {
            edges.push(snapshot.edges[*position as usize].clone());
            at = before.clone();
        }
        edges.reverse();
        let mut at = middle;
        while let Some(Some((after, position))) = backward.get(&at) {
            edges.push(snapshot.edges[*position as usize].clone());
            at = after.clone();
        }
        path = Some(edges);
    }
    let seen_all = forward.keys().chain(backward.keys());
    let unresolved: usize = seen_all
        .clone()
        .map(|n| index.unresolved.get(n).copied().unwrap_or(0) as usize)
        .sum();
    let mut ambiguous_edges: BTreeSet<u32> = BTreeSet::new();
    for node in seen_all {
        if let Some(list) = index.ambiguous.get(node) {
            ambiguous_edges.extend(list.iter().copied());
        }
    }
    Ok(PathSearch {
        path,
        truncated: truncated || (depth_f + depth_b >= max_depth && meet_none(&front_f, &front_b)),
        visited,
        ambiguous_relationships: ambiguous_edges.len(),
        unresolved_relationships: unresolved,
    })
}
fn meet_none(front_f: &[String], front_b: &[String]) -> bool {
    !front_f.is_empty() && !front_b.is_empty()
}
pub fn shortest_path(
    snapshot: &Snapshot,
    from: &str,
    to: &str,
    limits: &Limits,
) -> Result<Option<Vec<Edge>>> {
    if from == to {
        return Ok(Some(vec![]));
    }
    let t = traverse(snapshot, from, Direction::Downstream, limits, false)?;
    Ok(t.items.iter().find(|n| n.symbol_id == to).map(|n| {
        n.edge_path
            .iter()
            .filter_map(|id| snapshot.edges.iter().find(|e| e.id == *id).cloned())
            .collect()
    }))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn e(a: &str, b: &str) -> Edge {
        Edge {
            id: format!("{a}-{b}"),
            repo_id: "r".into(),
            source_id: a.into(),
            target_id: Some(b.into()),
            kind: "CALLS".into(),
            source_span: Default::default(),
            resolution: "exact".into(),
            confidence: 1.,
            resolver: "test".into(),
            evidence: "test".into(),
            candidates: vec![],
        }
    }
    #[test]
    fn repeated_and_mixed_traversals_share_tables_without_changing_answers() {
        let snapshot = Snapshot {
            edges: vec![e("a", "b"), e("b", "c"), e("c", "d"), e("x", "b")],
            ..Snapshot::default()
        };
        let limits = Limits::default();
        let ids = |t: Traversal| {
            t.items
                .iter()
                .map(|r| r.symbol_id.clone())
                .collect::<Vec<_>>()
        };
        for _ in 0..3 {
            assert_eq!(
                ids(traverse(&snapshot, "a", Direction::Downstream, &limits, false).unwrap()),
                ["b", "c", "d"]
            );
            assert_eq!(
                ids(traverse(&snapshot, "d", Direction::Upstream, &limits, false).unwrap()),
                ["c", "b", "a", "x"]
            );
            assert_eq!(
                ids(traverse_kinds(&snapshot, "b", Direction::Both, &limits, &["CALLS"]).unwrap()),
                ["a", "c", "x", "d"]
            );
            assert!(
                traverse_kinds(&snapshot, "a", Direction::Downstream, &limits, &["IMPORTS"])
                    .unwrap()
                    .items
                    .is_empty()
            );
        }
    }
    #[test]
    fn exhaustive_four_node_reachability_and_evidence_paths() {
        let pairs: Vec<_> = (0..4)
            .flat_map(|a| (0..4).filter(move |b| *b != a).map(move |b| (a, b)))
            .collect();
        for mask in 0u32..(1 << pairs.len()) {
            let mut matrix = [[false; 4]; 4];
            let mut edges = vec![];
            for (bit, (a, b)) in pairs.iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    matrix[*a][*b] = true;
                    edges.push(e(&a.to_string(), &b.to_string()));
                }
            }
            for k in 0..4 {
                for a in 0..4 {
                    for b in 0..4 {
                        matrix[a][b] |= matrix[a][k] && matrix[k][b];
                    }
                }
            }
            let snapshot = Snapshot {
                edges,
                ..Snapshot::default()
            };
            for (start, row) in matrix.iter().enumerate() {
                let t = traverse(
                    &snapshot,
                    &start.to_string(),
                    Direction::Downstream,
                    &Limits::default(),
                    false,
                )
                .unwrap();
                let expected: BTreeSet<_> = row
                    .iter()
                    .enumerate()
                    .filter(|(i, reachable)| **reachable && *i != start)
                    .map(|(i, _)| i.to_string())
                    .collect();
                assert_eq!(
                    t.items
                        .iter()
                        .map(|r| r.symbol_id.clone())
                        .collect::<BTreeSet<_>>(),
                    expected
                );
                for reach in &t.items {
                    let mut at = start.to_string();
                    for id in &reach.edge_path {
                        let edge = snapshot.edges.iter().find(|e| e.id == *id).unwrap();
                        assert_eq!(edge.source_id, at);
                        at = edge.target_id.clone().unwrap();
                    }
                    assert_eq!(at, reach.symbol_id);
                    assert_eq!(reach.depth, reach.edge_path.len());
                }
            }
        }
    }
    #[test]
    fn cycles_directions_limits_and_paths() {
        let s = Snapshot {
            edges: vec![e("a", "b"), e("b", "c"), e("c", "a")],
            ..Snapshot::default()
        };
        let l = Limits::default();
        let t = traverse(&s, "c", Direction::Upstream, &l, false).unwrap();
        assert_eq!(t.items[0].symbol_id, "b");
        assert_eq!(t.items[1].symbol_id, "a");
        assert_eq!(shortest_path(&s, "a", "c", &l).unwrap().unwrap().len(), 2);
        assert!(shortest_path(&s, "a", "missing", &l).unwrap().is_none());
        assert!(
            traverse(
                &s,
                "a",
                Direction::Downstream,
                &Limits { max_nodes: 1, ..l },
                false
            )
            .unwrap()
            .truncated
        );
    }
}
