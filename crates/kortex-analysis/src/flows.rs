//! Execution flows: from an entry point (framework route, `main`, an exported function nothing in
//! the index calls) follow resolved CALLS edges breadth-first within explicit bounds.
//!
//! A flow is evidence of what the *resolved* call graph reaches, never a claim about everything
//! that runs: unresolved and ambiguous calls end a branch and are counted on the flow.
use crate::codegraph::{CodeGraph, code_graph};
use crate::communities::{clusters, label};
use crate::{Service, boolean, number, risk};
use kortex_core::{Error, RequestControl, Result, id};
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Route,
    Main,
    Exported,
    Test,
    Selected,
}
impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Route => "route",
            Kind::Main => "main",
            Kind::Exported => "exported",
            Kind::Test => "test",
            Kind::Selected => "selected",
        }
    }
}
struct Entry {
    node: u32,
    kind: Kind,
    /// "GET /path" labels of the routes this handler serves.
    routes: Vec<String>,
}
/// (node, depth, position of the calling edge; None for the entry itself)
type Step = (u32, u32, Option<u32>);
struct Flow {
    entry: usize,
    /// (node, depth, calling edge position)
    steps: Vec<Step>,
    depth_reached: u32,
    files: usize,
    communities: Vec<u32>,
    unresolved: u32,
    truncated: bool,
}

const MAX_ENTRIES: usize = 30_000;

fn is_callable(kind: &str) -> bool {
    matches!(kind, "function" | "method" | "constructor")
}

fn entries(
    service: &Service,
    graph: &CodeGraph,
    include_tests: bool,
    control: &RequestControl,
) -> Result<(Vec<Entry>, bool)> {
    let snapshot = &service.snapshot;
    let mut found: std::collections::BTreeMap<u32, Entry> = Default::default();
    // Framework routes: the handler is the entry; several routes may share one handler.
    let plan = crate::intelligence::plan(service, control)?;
    for r in &plan.routes {
        let symbol = &snapshot.files[r.file].symbols[r.handler];
        let Some(&node) = graph.index.get(&symbol.symbol_id) else {
            continue;
        };
        if !include_tests && risk::is_test_path(&symbol.file_path) {
            continue;
        }
        let entry = found.entry(node).or_insert(Entry {
            node,
            kind: Kind::Route,
            routes: vec![],
        });
        entry.routes.push(format!("{} {}", r.http_method, r.path));
    }
    let mut capped = false;
    for node in 0..graph.len() as u32 {
        if node % 8192 == 0 {
            control.check()?;
        }
        if found.contains_key(&node) {
            continue;
        }
        let symbol = graph.symbol(snapshot, node);
        let test = include_tests && symbol.kind == "test";
        if !(is_callable(&symbol.kind) || test)
            || (!include_tests && risk::is_test_path(&symbol.file_path))
        {
            continue;
        }
        let kind = if test {
            if graph.call_off[node as usize + 1] == graph.call_off[node as usize] {
                continue;
            }
            Kind::Test
        } else if symbol.name == "main" {
            Kind::Main
        } else if (symbol.attributes["exported"] == true || symbol.visibility == "public")
            && graph.callers[node as usize] == 0
            && graph.referrers[node as usize] == 0
            && graph.call_off[node as usize + 1] > graph.call_off[node as usize]
        {
            Kind::Exported
        } else {
            continue;
        };
        if found.len() >= MAX_ENTRIES {
            capped = true;
            break;
        }
        found.insert(
            node,
            Entry {
                node,
                kind,
                routes: vec![],
            },
        );
    }
    Ok((found.into_values().collect(), capped))
}

struct Bounds {
    depth: u32,
    max_steps: usize,
    include_tests: bool,
}
/// Breadth-first over resolved CALLS; `seen` is a reusable stamp array.
fn follow(
    service: &Service,
    graph: &CodeGraph,
    start: u32,
    bounds: &Bounds,
    seen: &mut [u32],
    stamp: u32,
) -> (Vec<Step>, bool, u32) {
    let snapshot = &service.snapshot;
    let mut steps = vec![(start, 0u32, None)];
    seen[start as usize] = stamp;
    let mut head = 0;
    let mut truncated = false;
    let mut unresolved = 0;
    while head < steps.len() {
        let (node, depth, _) = steps[head];
        head += 1;
        unresolved += graph.unresolved_calls[node as usize];
        if depth >= bounds.depth {
            // Cut by the depth bound, not by the graph: say so if there is more to follow.
            if graph.call_off[node as usize + 1] > graph.call_off[node as usize] {
                truncated |= graph.calls(node).any(|(to, _)| seen[to as usize] != stamp);
            }
            continue;
        }
        for (to, edge) in graph.calls(node) {
            if seen[to as usize] == stamp {
                continue;
            }
            if !bounds.include_tests && risk::is_test_path(&graph.symbol(snapshot, to).file_path) {
                continue;
            }
            if steps.len() >= bounds.max_steps {
                truncated = true;
                continue;
            }
            seen[to as usize] = stamp;
            steps.push((to, depth + 1, Some(edge)));
        }
    }
    (steps, truncated, unresolved)
}

fn step_json(service: &Service, graph: &CodeGraph, step: &Step) -> Value {
    let s = graph.symbol(&service.snapshot, step.0);
    let mut v = json!({"symbol_id":s.symbol_id,"name":s.name,"kind":s.kind,"file_path":s.file_path,"line":s.span.start_line,"depth":step.1});
    match step.2.map(|e| &service.snapshot.edges[e as usize]) {
        Some(e) => {
            v["resolution"] = json!(e.resolution);
            v["confidence"] = json!(e.confidence);
            v["edge_id"] = json!(e.id);
        }
        None => {
            v["resolution"] = Value::Null;
            v["confidence"] = Value::Null;
        }
    }
    v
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
    let include_tests = boolean(args, "include_tests", false)?;
    let bounds = Bounds {
        depth: number(args, "depth", 6)? as u32,
        max_steps: number(args, "max_steps", 40)?,
        include_tests,
    };
    let explicit = args.get("entry").and_then(Value::as_str);
    let min_steps = number(args, "min_steps", if explicit.is_some() { 1 } else { 3 })?;
    let kind_filter = args.get("kind").and_then(Value::as_str);
    let offset = crate::contracts::cursor_offset(service, "flows", args)?;
    let snapshot = &service.snapshot;
    let graph = code_graph(snapshot, include_tests, control)?;
    let (mut candidates, capped) = if let Some(selector) = explicit {
        let symbol = service.lookup_with_control(selector, control)?;
        let node = *graph
            .index
            .get(&symbol.symbol_id)
            .ok_or_else(|| Error::new("SYMBOL_NOT_FOUND", selector, 3))?;
        (
            vec![Entry {
                node,
                kind: Kind::Selected,
                routes: vec![],
            }],
            false,
        )
    } else {
        entries(service, &graph, include_tests, control)?
    };
    if let Some(kind) = kind_filter.filter(|_| explicit.is_none()) {
        candidates.retain(|e| e.kind.name() == kind);
    }
    let clusters = clusters(
        service,
        crate::communities::resolution(args)?,
        include_tests,
        control,
    )?;
    let mut seen = vec![0u32; graph.len()];
    let mut flows: Vec<Flow> = vec![];
    for (i, entry) in candidates.iter().enumerate() {
        if i % 256 == 0 {
            control.check()?;
        }
        let (steps, truncated, unresolved) = follow(
            service,
            &graph,
            entry.node,
            &bounds,
            &mut seen,
            i as u32 + 1,
        );
        if steps.len() < min_steps {
            continue;
        }
        let files: BTreeSet<u32> = steps.iter().map(|s| graph.nodes[s.0 as usize].0).collect();
        let communities: BTreeSet<u32> = steps.iter().map(|s| clusters.of[s.0 as usize]).collect();
        flows.push(Flow {
            entry: i,
            depth_reached: steps.iter().map(|s| s.1).max().unwrap_or(0),
            steps,
            files: files.len(),
            communities: communities.into_iter().collect(),
            unresolved,
            truncated,
        });
    }
    // Most-crossing and longest first; the entry kind and symbol id make the order total.
    flows.sort_by(|a, b| {
        b.communities
            .len()
            .cmp(&a.communities.len())
            .then(b.files.cmp(&a.files))
            .then(b.steps.len().cmp(&a.steps.len()))
            .then(candidates[a.entry].kind.cmp(&candidates[b.entry].kind))
            .then_with(|| {
                graph
                    .symbol(snapshot, candidates[a.entry].node)
                    .symbol_id
                    .cmp(&graph.symbol(snapshot, candidates[b.entry].node).symbol_id)
            })
    });
    control.check()?;
    let more = flows.len() > offset.saturating_add(limit);
    let mut items = vec![];
    for flow in flows.iter().skip(offset).take(limit) {
        control.check()?;
        let entry = &candidates[flow.entry];
        let symbol = graph.symbol(snapshot, entry.node);
        let name = match (entry.routes.first(), entry.kind) {
            (Some(route), _) => format!("{route} → {}", symbol.name),
            (None, Kind::Main) => format!("main ({})", symbol.file_path),
            _ => symbol.qualified_name.clone(),
        };
        let mut files: Vec<&str> = flow
            .steps
            .iter()
            .map(|s| graph.symbol(snapshot, s.0).file_path.as_str())
            .collect();
        files.sort_unstable();
        files.dedup();
        let weakest = flow
            .steps
            .iter()
            .filter_map(|s| s.2)
            .map(|e| snapshot.edges[e as usize].confidence)
            .fold(1.0f64, f64::min);
        let mut item = json!({
            "flow_id":id(&[&snapshot.repo_id,"flow-v1",&symbol.symbol_id]),
            "name":name,
            "entry_kind":entry.kind.name(),
            "entry":{"symbol_id":symbol.symbol_id,"name":symbol.name,"qualified_name":symbol.qualified_name,"kind":symbol.kind,"file_path":symbol.file_path,"line":symbol.span.start_line},
            "step_count":flow.steps.len(),
            "depth":flow.depth_reached,
            "file_count":flow.files,
            "files":files.iter().take(12).collect::<Vec<_>>(),
            "community_count":flow.communities.len(),
            "communities":flow.communities.iter().take(8).map(|c|label(service,&graph,&clusters,*c as usize)).collect::<Vec<_>>(),
            "steps":flow.steps.iter().map(|s|step_json(service,&graph,s)).collect::<Vec<_>>(),
            "weakest_confidence":weakest,
            "unresolved_calls":flow.unresolved,
            "partial":flow.unresolved>0,
            "truncated":flow.truncated,
        });
        if !entry.routes.is_empty() {
            item["routes"] = json!(entry.routes);
        }
        items.push(item);
    }
    let mut warnings: Vec<String> = vec![];
    let unresolved = graph.stats.calls_total - graph.stats.calls_resolved;
    if unresolved * 2 > graph.stats.calls_total.max(1) {
        warnings.push(format!(
            "{unresolved} of {} calls are unresolved or ambiguous; flows follow resolved calls only",
            graph.stats.calls_total
        ));
    }
    if capped {
        warnings.push(format!(
            "entry discovery stopped at {MAX_ENTRIES} entries; use --kind or --entry"
        ));
    }
    let count = |k: &str| candidates.iter().filter(|e| e.kind.name() == k).count();
    let summary = json!({"entries_considered":candidates.len(),"flows_total":flows.len(),"by_entry_kind":{"route":count("route"),"main":count("main"),"exported":count("exported"),"test":count("test")},"depth":bounds.depth,"max_steps":bounds.max_steps,"min_steps":min_steps,"include_tests":include_tests,"calls_total":graph.stats.calls_total,"calls_resolved":graph.stats.calls_resolved,"entry_discovery_capped":capped});
    let cursor = more.then(|| crate::contracts::cursor(service, "flows", args, offset + limit));
    let partial = capped || unresolved * 2 > graph.stats.calls_total.max(1);
    Ok((
        json!({"summary":summary,"items":items,"warnings":warnings,"partial":partial,"truncated":capped}),
        cursor,
    ))
}
