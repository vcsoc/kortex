#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use kortex_analysis::Service;
use kortex_core::{Error, Result};
use kortex_storage::registry::Registry;
use serde_json::{Value, json};
use std::{collections::HashSet, path::Path};

#[tauri::command]
fn projects() -> std::result::Result<Value, String> {
    let rows = Registry::open()
        .and_then(|r| r.list())
        .map_err(|e| e.to_string())?;
    Ok(json!({"rows":rows,"initial":std::env::args().nth(1)}))
}

// Only registry IDs cross the webview boundary. Never accept a source path from JS.
fn read(repo: &str, op: &str, args: Value) -> Result<Value> {
    let (_, root, _) = Registry::open()?
        .list()?
        .into_iter()
        .find(|r| r.0 == repo)
        .ok_or_else(|| Error::new("REPO_NOT_FOUND", "Select an indexed project", 3))?;
    let service = Service::open_registered(repo, Path::new(&root), None)?;
    let graph = &service.snapshot;
    if args["generation_id"]
        .as_str()
        .is_some_and(|g| g != graph.generation_id)
    {
        return Err(Error::new(
            "INDEX_CHANGED",
            "Graph changed. Refresh the project.",
            7,
        ));
    }
    match op {
        "overview" => {
            let offset = args["offset"].as_u64().unwrap_or(0) as usize;
            let prefix = args["prefix"].as_str().unwrap_or("");
            let mut symbols = graph
                .symbols()
                .filter(|s| s.file_path.starts_with(prefix))
                .skip(offset);
            let nodes:Vec<_>=symbols.by_ref().take(180).map(|s|json!({"symbol_id":s.symbol_id,"name":s.name,"kind":s.kind,"file_path":s.file_path,"span":s.span})).collect();
            let ids: HashSet<_> = nodes
                .iter()
                .filter_map(|s| s["symbol_id"].as_str())
                .collect();
            let mut edges = graph.edges.iter().filter(|e| {
                ids.contains(e.source_id.as_str())
                    && e.target_id.as_deref().is_some_and(|id| ids.contains(id))
            });
            let links:Vec<_>=edges.by_ref().take(900).map(|e|json!({"source_id":e.source_id,"target_id":e.target_id,"kind":e.kind,"confidence":e.confidence})).collect();
            Ok(
                json!({"generation_id":graph.generation_id,"index_status":service.freshness()?,"files":graph.files.len(),"symbols":graph.symbols().count(),"relationships":graph.edges.len(),"more":symbols.next().is_some(),"truncated":edges.next().is_some(),"nodes":nodes,"edges":links,"diagnostics":graph.diagnostics.len()+graph.files.iter().map(|f|f.diagnostics.len()).sum::<usize>()}),
            )
        }
        "source" => {
            let symbol = service.lookup(kortex_analysis::string(&args, "symbol")?)?;
            let file = graph
                .files
                .iter()
                .find(|f| f.path == symbol.file_path)
                .ok_or_else(|| Error::new("NOT_FOUND", "Indexed file missing", 3))?;
            let content = kortex_repo::read_confined(
                &service.root,
                &file.path,
                service.config.repository.max_file_size_bytes,
            )?;
            if kortex_core::hash(&content) != file.content_hash {
                return Err(Error::new(
                    "STALE",
                    "Source changed. Reindex to inspect it.",
                    5,
                ));
            }
            let start = symbol.span.start_line.saturating_sub(4);
            let lines: Vec<_> = content
                .lines()
                .skip(start)
                .take(60)
                .map(|l| l.chars().take(500).collect::<String>())
                .collect();
            Ok(json!({"symbol":symbol,"first":start+1,"lines":lines}))
        }
        "query" | "graph" | "impact" | "trace" => service.execute(op, &args),
        _ => Err(Error::new(
            "INVALID_USAGE",
            "Unsupported viewer operation",
            2,
        )),
    }
}

#[tauri::command]
async fn inspect(repo: String, op: String, args: Value) -> std::result::Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || read(&repo, &op, args).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![projects, inspect])
        .run(tauri::generate_context!())
        .expect("Kortex desktop startup failed");
}
