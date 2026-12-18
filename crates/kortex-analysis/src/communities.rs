//! Communities: groups of symbols that call, reference, import and contain each other far more
//! than they touch the rest of the code (deterministic Louvain modularity clustering over the
//! resolved relationships of one snapshot).
use crate::codegraph::{CodeGraph, code_graph, significant};
use crate::{Service, number};
use kortex_core::{Error, RequestControl, Result, short_id};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub(crate) struct Clusters {
    /// Community of each node (compact ids, largest community first, ties by smallest member id).
    pub of: Vec<u32>,
    pub members: Vec<Vec<u32>>,
    /// Stable public id of each community.
    pub ids: Vec<String>,
    pub modularity: f64,
    pub levels: usize,
}

struct Level {
    off: Vec<u32>,
    to: Vec<u32>,
    w: Vec<f64>,
    selfw: Vec<f64>,
    deg: Vec<f64>,
}
impl Level {
    fn len(&self) -> usize {
        self.deg.len()
    }
    fn row(&self, u: usize) -> std::ops::Range<usize> {
        self.off[u] as usize..self.off[u + 1] as usize
    }
}

/// Greedy local moving: each node, in index order, joins the neighbouring community with the best
/// modularity gain (ties to the smaller community id). Deterministic for a given graph.
fn local_moving(
    g: &Level,
    comm: &mut [u32],
    total: f64,
    resolution: f64,
    control: &RequestControl,
) -> Result<bool> {
    let n = g.len();
    let mut tot = vec![0.0f64; n];
    for u in 0..n {
        tot[comm[u] as usize] += g.deg[u];
    }
    let mut to_comm = vec![0.0f64; n];
    let mut touched: Vec<u32> = vec![];
    let mut improved = false;
    for pass in 0..24 {
        let mut moved = 0usize;
        for u in 0..n {
            if u % 4096 == 0 {
                control.check()?;
            }
            let cu = comm[u];
            touched.clear();
            for i in g.row(u) {
                let c = comm[g.to[i] as usize];
                if to_comm[c as usize] == 0.0 {
                    touched.push(c);
                }
                to_comm[c as usize] += g.w[i];
            }
            if touched.is_empty() {
                continue;
            }
            tot[cu as usize] -= g.deg[u];
            let gain = |c: u32, to_comm: &[f64], tot: &[f64]| {
                to_comm[c as usize] - resolution * tot[c as usize] * g.deg[u] / total
            };
            let mut best = cu;
            let mut best_gain = gain(cu, &to_comm, &tot);
            for &c in &touched {
                let value = gain(c, &to_comm, &tot);
                if value > best_gain + 1e-12 || ((value - best_gain).abs() <= 1e-12 && c < best) {
                    best = c;
                    best_gain = value;
                }
            }
            tot[best as usize] += g.deg[u];
            for &c in &touched {
                to_comm[c as usize] = 0.0;
            }
            if best != cu {
                comm[u] = best;
                moved += 1;
            }
        }
        improved |= moved > 0;
        if moved == 0 || (pass > 2 && moved * 1000 < n) {
            break;
        }
    }
    Ok(improved)
}

/// Collapse each community into one node of the next level.
fn aggregate(g: &Level, comm: &[u32], count: usize) -> Level {
    let mut by_comm: Vec<Vec<u32>> = vec![vec![]; count];
    for (u, c) in comm.iter().enumerate() {
        by_comm[*c as usize].push(u as u32);
    }
    let mut off = vec![0u32; count + 1];
    let (mut to, mut w) = (vec![], vec![]);
    let mut selfw = vec![0.0f64; count];
    let mut scratch = vec![0.0f64; count];
    let mut touched: Vec<u32> = vec![];
    for (c, members) in by_comm.iter().enumerate() {
        touched.clear();
        for &u in members {
            selfw[c] += g.selfw[u as usize];
            for i in g.row(u as usize) {
                let cv = comm[g.to[i] as usize];
                if cv as usize == c {
                    selfw[c] += g.w[i] / 2.0;
                } else {
                    if scratch[cv as usize] == 0.0 {
                        touched.push(cv);
                    }
                    scratch[cv as usize] += g.w[i];
                }
            }
        }
        touched.sort_unstable();
        for &cv in &touched {
            to.push(cv);
            w.push(scratch[cv as usize]);
            scratch[cv as usize] = 0.0;
        }
        off[c + 1] = to.len() as u32;
    }
    let deg = (0..count)
        .map(|c| w[off[c] as usize..off[c + 1] as usize].iter().sum::<f64>() + 2.0 * selfw[c])
        .collect();
    Level {
        off,
        to,
        w,
        selfw,
        deg,
    }
}

/// Louvain over an undirected weighted graph in CSR form; returns each node's community
/// (compact ids), the number of communities and the number of aggregation levels.
fn louvain(
    off: &[u32],
    to: &[u32],
    w: &[f32],
    resolution: f64,
    control: &RequestControl,
) -> Result<(Vec<u32>, usize, usize)> {
    let n = off.len() - 1;
    let mut level = Level {
        off: off.to_vec(),
        to: to.to_vec(),
        w: w.iter().map(|x| *x as f64).collect(),
        selfw: vec![0.0; n],
        deg: (0..n)
            .map(|u| {
                w[off[u] as usize..off[u + 1] as usize]
                    .iter()
                    .map(|x| *x as f64)
                    .sum()
            })
            .collect(),
    };
    let total: f64 = level.deg.iter().sum();
    let mut assignment: Vec<u32> = (0..n as u32).collect();
    if total <= 0.0 {
        return Ok((assignment, n, 0));
    }
    let mut levels = 0;
    loop {
        let m = level.len();
        let mut comm: Vec<u32> = (0..m as u32).collect();
        let improved = local_moving(&level, &mut comm, total, resolution, control)?;
        if !improved {
            break;
        }
        // Renumber in first-seen order so the result does not depend on hash order.
        let mut renumber = vec![u32::MAX; m];
        let mut count = 0u32;
        for c in comm.iter_mut() {
            if renumber[*c as usize] == u32::MAX {
                renumber[*c as usize] = count;
                count += 1;
            }
            *c = renumber[*c as usize];
        }
        for a in assignment.iter_mut() {
            *a = comm[*a as usize];
        }
        levels += 1;
        if count as usize == m || levels >= 12 {
            break;
        }
        level = aggregate(&level, &comm, count as usize);
    }
    let count = assignment
        .iter()
        .copied()
        .max()
        .map_or(0, |m| m as usize + 1);
    Ok((assignment, count, levels))
}

fn modularity(g: &CodeGraph, of: &[u32], count: usize) -> f64 {
    let (mut inner, mut tot, mut total) = (vec![0.0f64; count], vec![0.0f64; count], 0.0f64);
    for u in 0..g.len() {
        for (v, w) in g.neighbours(u as u32) {
            let w = w as f64;
            total += w;
            tot[of[u] as usize] += w;
            if of[u] == of[v as usize] {
                inner[of[u] as usize] += w;
            }
        }
    }
    if total <= 0.0 {
        return 0.0;
    }
    (0..count)
        .map(|c| inner[c] / total - (tot[c] / total).powi(2))
        .sum()
}

pub(crate) fn clusters(
    service: &Service,
    resolution: f64,
    include_tests: bool,
    control: &RequestControl,
) -> Result<Arc<Clusters>> {
    let snapshot = &service.snapshot;
    let graph = code_graph(snapshot, include_tests, control)?;
    let key = format!(
        "clusters-v1:{resolution}:{include_tests}:{}:{}:{}",
        snapshot.generation_id,
        snapshot.files.len(),
        snapshot.edges.len()
    );
    snapshot.memo.try_cached(&key, || {
        let started = std::time::Instant::now();
        let (raw, count, levels) = louvain(
            &graph.und_off,
            &graph.und_to,
            &graph.und_w,
            resolution,
            control,
        )?;
        // Order communities: biggest first, ties by the smallest symbol id they contain.
        let mut members: Vec<Vec<u32>> = vec![vec![]; count];
        for (u, c) in raw.iter().enumerate() {
            members[*c as usize].push(u as u32);
        }
        let smallest = |m: &Vec<u32>| {
            m.iter()
                .map(|u| graph.symbol(snapshot, *u).symbol_id.as_str())
                .min()
                .unwrap_or("")
                .to_owned()
        };
        let mut keyed: Vec<(usize, String, Vec<u32>)> = members
            .into_iter()
            .map(|m| (m.len(), smallest(&m), m))
            .collect();
        control.check()?;
        keyed.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut of = vec![0u32; graph.len()];
        let mut ids = vec![];
        let mut members = vec![];
        for (c, (_, smallest, m)) in keyed.into_iter().enumerate() {
            for u in &m {
                of[*u as usize] = c as u32;
            }
            ids.push(short_id(&["community-v1", &smallest])[..12].to_owned());
            members.push(m);
        }
        let modularity = modularity(&graph, &of, members.len());
        kortex_core::trace("communities: cluster", started);
        Ok::<_, Error>(Clusters {
            of,
            members,
            ids,
            modularity,
            levels,
        })
    })
}

/// Modularity resolution: above 1 favours smaller, tighter communities.
pub(crate) fn resolution(args: &Value) -> Result<f64> {
    match args.get("resolution") {
        None | Some(Value::Null) => Ok(DEFAULT_RESOLUTION),
        Some(v) => v
            .as_f64()
            .filter(|r| (0.1..=20.0).contains(r))
            .ok_or_else(|| Error::new("INVALID_INPUT", "resolution must be 0.1..20", 2)),
    }
}
pub(crate) const DEFAULT_RESOLUTION: f64 = 2.0;

/// Non-file members: a community's size is the number of symbols in it, not counting files.
fn symbol_members<'a>(
    service: &'a Service,
    graph: &'a CodeGraph,
    members: &'a [u32],
) -> impl Iterator<Item = u32> + 'a {
    members
        .iter()
        .copied()
        .filter(|u| significant(&graph.symbol(&service.snapshot, *u).kind))
}

fn last_segments(path: &str, n: usize) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    parts[parts.len().saturating_sub(n)..].join("/")
}

/// The public summary of one community.
pub(crate) fn summarise(
    service: &Service,
    graph: &CodeGraph,
    clusters: &Clusters,
    c: usize,
    top: usize,
) -> Value {
    let snapshot = &service.snapshot;
    let members = &clusters.members[c];
    let (mut internal, mut boundary) = (0.0f64, 0.0f64);
    let mut neighbours: HashMap<u32, f64> = HashMap::new();
    let mut files: BTreeMap<&str, usize> = BTreeMap::new();
    let mut areas: BTreeMap<String, usize> = BTreeMap::new();
    let mut ranked: Vec<(f64, u32)> = vec![];
    let mut size = 0usize;
    for &u in members {
        let sym = graph.symbol(snapshot, u);
        let mut degree = 0.0f64;
        for (v, w) in graph.neighbours(u) {
            let w = w as f64;
            degree += w;
            let cv = clusters.of[v as usize];
            if cv as usize == c {
                internal += w;
            } else {
                boundary += w;
                *neighbours.entry(cv).or_default() += w;
            }
        }
        if !significant(&sym.kind) {
            continue;
        }
        *files.entry(sym.file_path.as_str()).or_default() += 1;
        size += 1;
        *areas
            .entry(crate::risk::module_of(&sym.file_path))
            .or_default() += 1;
        ranked.push((degree, u));
    }
    ranked.sort_by(|a, b| {
        b.0.total_cmp(&a.0).then_with(|| {
            graph
                .symbol(snapshot, a.1)
                .symbol_id
                .cmp(&graph.symbol(snapshot, b.1).symbol_id)
        })
    });
    let top_symbols: Vec<Value> = ranked
        .iter()
        .take(top)
        .map(|(degree, u)| {
            let s = graph.symbol(snapshot, *u);
            json!({"symbol_id":s.symbol_id,"name":s.name,"kind":s.kind,"file_path":s.file_path,"line":s.span.start_line,"connections":(degree*10.0).round()/10.0})
        })
        .collect();
    let mut file_rank: Vec<(&str, usize)> = files.into_iter().collect();
    file_rank.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let area = areas
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        .map(|(a, _)| last_segments(a, 2))
        .unwrap_or_default();
    let lead = ranked
        .first()
        .map(|(_, u)| graph.symbol(snapshot, *u).name.clone())
        .unwrap_or_default();
    let name = match (area.is_empty(), lead.is_empty()) {
        (false, false) => format!("{area} · {lead}"),
        (false, true) => area,
        _ => lead,
    };
    let mut near: Vec<(u32, f64)> = neighbours.into_iter().collect();
    near.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let near: Vec<Value> = near
        .iter()
        .take(5)
        .map(|(cv, w)| {
            json!({"community_id":clusters.ids[*cv as usize],"size":symbol_members(service,graph,&clusters.members[*cv as usize]).count(),"link_weight":(w*10.0).round()/10.0})
        })
        .collect();
    let touching = internal + boundary;
    json!({
        "community_id":clusters.ids[c],
        "name":name,
        "size":size,
        "file_count":file_rank.len(),
        "cohesion":if touching>0.0{((internal/touching)*1000.0).round()/1000.0}else{0.0},
        "top_symbols":top_symbols,
        "top_files":file_rank.iter().take(3).map(|(p,n)|json!({"path":p,"symbols":n})).collect::<Vec<_>>(),
        "neighbours":near,
    })
}

/// A short label for flows: the community's name only.
pub(crate) fn label(service: &Service, graph: &CodeGraph, clusters: &Clusters, c: usize) -> Value {
    let s = summarise(service, graph, clusters, c, 1);
    json!({"community_id":s["community_id"],"name":s["name"],"size":s["size"]})
}

pub(crate) fn run(
    service: &Service,
    args: &Value,
    control: &RequestControl,
) -> Result<(Value, Option<String>)> {
    let limit = number(args, "limit", 20)?;
    if !(1..=500).contains(&limit) {
        return Err(Error::new("QUERY_LIMIT", "limit must be 1..500", 2));
    }
    let min_size = number(args, "min_size", 3)?;
    let offset = crate::contracts::cursor_offset(service, "communities", args)?;
    let include_tests = crate::boolean(args, "include_tests", false)?;
    let graph = code_graph(&service.snapshot, include_tests, control)?;
    let clusters = clusters(service, resolution(args)?, include_tests, control)?;
    let sizes = |c: usize| symbol_members(service, &graph, &clusters.members[c]).count();
    let mut warnings: Vec<String> = vec![];
    let total_calls = graph.stats.calls_total.max(1);
    let unresolved = graph.stats.calls_total - graph.stats.calls_resolved;
    if unresolved * 2 > total_calls {
        warnings.push(format!(
            "{unresolved} of {} calls are unresolved or ambiguous and were ignored by clustering",
            graph.stats.calls_total
        ));
    }
    let sizes_all: Vec<usize> = (0..clusters.members.len()).map(sizes).collect();
    let eligible: Vec<usize> = (0..clusters.members.len())
        .filter(|c| sizes_all[*c] >= min_size)
        .collect();
    let multi = |c: &usize| sizes_all[*c] >= 2;
    let clustered: usize = (0..clusters.members.len())
        .filter(multi)
        .map(|c| sizes_all[c])
        .sum();
    let communities_total = (0..clusters.members.len()).filter(multi).count();
    let summary = json!({"algorithm":"louvain-v1","modularity":(clusters.modularity*1000.0).round()/1000.0,"levels":clusters.levels,"communities_total":communities_total,"communities_listed":eligible.len(),"min_size":min_size,"include_tests":include_tests,"symbols_in_graph":graph.len(),"symbols_clustered":clustered,"relationships_used":graph.stats.edges_used,"calls_total":graph.stats.calls_total,"calls_resolved":graph.stats.calls_resolved});
    let partial = unresolved * 2 > total_calls;
    if let Some(selector) = args.get("community").and_then(Value::as_str) {
        let lower = selector.to_lowercase();
        let by_id: Vec<usize> = (0..clusters.ids.len())
            .filter(|c| clusters.ids[*c].starts_with(&lower))
            .collect();
        let found = if by_id.len() == 1 {
            by_id
        } else if by_id.len() > 1 {
            return Err(Error::new(
                "AMBIGUOUS_COMMUNITY",
                format!("{} communities start with {selector}", by_id.len()),
                4,
            ));
        } else {
            let named: Vec<usize> = eligible
                .iter()
                .copied()
                .filter(|c| {
                    summarise(service, &graph, &clusters, *c, 1)["name"]
                        .as_str()
                        .is_some_and(|n| n.to_lowercase() == lower)
                })
                .collect();
            if named.is_empty() {
                return Err(Error::new("COMMUNITY_NOT_FOUND", selector, 3));
            }
            if named.len() > 1 {
                return Err(Error::new(
                    "AMBIGUOUS_COMMUNITY",
                    format!(
                        "{} communities are named {selector}; use a community id",
                        named.len()
                    ),
                    4,
                ));
            }
            named
        };
        let c = found[0];
        let mut members: Vec<u32> = symbol_members(service, &graph, &clusters.members[c]).collect();
        members.sort_by(|a, b| {
            let (x, y) = (
                graph.symbol(&service.snapshot, *a),
                graph.symbol(&service.snapshot, *b),
            );
            (&x.file_path, x.span.start_line, &x.symbol_id).cmp(&(
                &y.file_path,
                y.span.start_line,
                &y.symbol_id,
            ))
        });
        let more = members.len() > offset.saturating_add(limit);
        let items: Vec<Value> = members
            .iter()
            .skip(offset)
            .take(limit)
            .map(|u| {
                let s = graph.symbol(&service.snapshot, *u);
                json!({"symbol_id":s.symbol_id,"name":s.name,"qualified_name":s.qualified_name,"kind":s.kind,"file_path":s.file_path,"line":s.span.start_line})
            })
            .collect();
        let cursor =
            more.then(|| crate::contracts::cursor(service, "communities", args, offset + limit));
        return Ok((
            json!({"mode":"detail","community":summarise(service,&graph,&clusters,c,10),"summary":summary,"items":items,"total_members":members.len(),"warnings":warnings,"partial":partial,"truncated":more}),
            cursor,
        ));
    }
    let more = eligible.len() > offset.saturating_add(limit);
    let items: Vec<Value> = eligible
        .iter()
        .skip(offset)
        .take(limit)
        .map(|c| summarise(service, &graph, &clusters, *c, 5))
        .collect();
    let cursor =
        more.then(|| crate::contracts::cursor(service, "communities", args, offset + limit));
    Ok((
        json!({"mode":"list","summary":summary,"items":items,"warnings":warnings,"partial":partial,"truncated":false}),
        cursor,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn graph(edges: &[(u32, u32, f32)], n: usize) -> (Vec<u32>, Vec<u32>, Vec<f32>) {
        let mut rows: Vec<Vec<(u32, f32)>> = vec![vec![]; n];
        for (a, b, w) in edges {
            rows[*a as usize].push((*b, *w));
            rows[*b as usize].push((*a, *w));
        }
        let (mut off, mut to, mut w) = (vec![0u32], vec![], vec![]);
        for mut r in rows {
            r.sort_by_key(|x| x.0);
            for (v, x) in r {
                to.push(v);
                w.push(x);
            }
            off.push(to.len() as u32);
        }
        (off, to, w)
    }
    fn two_cliques() -> (Vec<u32>, Vec<u32>, Vec<f32>) {
        let mut edges = vec![];
        for base in [0u32, 5] {
            for a in 0..5 {
                for b in a + 1..5 {
                    edges.push((base + a, base + b, 1.0));
                }
            }
        }
        edges.push((4, 5, 0.5)); // a weak bridge
        graph(&edges, 10)
    }
    fn control() -> RequestControl {
        RequestControl::new(std::time::Duration::from_secs(10)).unwrap()
    }
    #[test]
    fn two_dense_groups_joined_by_a_weak_edge_separate() {
        let (off, to, w) = two_cliques();
        let (comm, count, _) = louvain(&off, &to, &w, 1.0, &control()).unwrap();
        assert_eq!(count, 2, "{comm:?}");
        assert!(comm[..5].iter().all(|c| *c == comm[0]));
        assert!(comm[5..].iter().all(|c| *c == comm[5]));
        assert_ne!(comm[0], comm[5]);
    }
    #[test]
    fn clustering_is_deterministic() {
        let (off, to, w) = two_cliques();
        let first = louvain(&off, &to, &w, 1.0, &control()).unwrap();
        for _ in 0..5 {
            assert_eq!(louvain(&off, &to, &w, 1.0, &control()).unwrap(), first);
        }
    }
    #[test]
    fn isolated_nodes_stay_alone_and_an_empty_graph_is_fine() {
        let (off, to, w) = graph(&[(0, 1, 1.0)], 4);
        let (comm, count, _) = louvain(&off, &to, &w, 1.0, &control()).unwrap();
        assert_eq!(comm[0], comm[1]);
        assert_eq!(count, 3);
        let (off, to, w) = graph(&[], 3);
        assert_eq!(louvain(&off, &to, &w, 1.0, &control()).unwrap().1, 3);
    }
    #[test]
    fn cancellation_is_honoured() {
        let (off, to, w) = two_cliques();
        let c = control();
        c.cancel();
        assert!(louvain(&off, &to, &w, 1.0, &c).is_err());
    }
}
