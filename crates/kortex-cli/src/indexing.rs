//! CLI indexing orchestration; discovery/storage remain owned by shared crates.
use crate::IndexArgs;
use kortex_config::Config;
use kortex_core::Result;
use kortex_storage::Store;
use serde_json::{Value, json};
use std::path::Path;
pub(crate) fn init_index(base: &Path, config_path: Option<&Path>) -> Result<Value> {
    let config = Config::load(base, config_path)?;
    let root = config.resolved_root(base)?;
    match kortex_analysis::ReadService::open_at_root(&root, config.clone()) {
        Ok(service) => Ok(
            json!({"status":"existing","repo_id":service.metadata().repo_id,"generation_id":service.metadata().generation_id}),
        ),
        Err(error) if error.code == "INDEX_NOT_FOUND" => {
            let report = kortex_indexer::index_at_root(
                &root,
                &config,
                &kortex_indexer::Options {
                    verify: true,
                    ..Default::default()
                },
            )?;
            Ok(
                json!({"status":"created","repo_id":report.snapshot.repo_id,"generation_id":report.snapshot.generation_id,"files":report.snapshot.files.len(),"skipped_files":report.skipped,"partial":report.skipped > 0,"symbols":report.snapshot.symbols().count(),"diagnostics":report.snapshot.diagnostics}),
            )
        }
        Err(error) => Err(error),
    }
}

fn one(path: &Path, args: &IndexArgs, config_path: Option<&Path>, human: bool) -> Result<Value> {
    let start = std::time::Instant::now();
    let base = kortex_repo::root(path)?;
    let mut config = Config::load(&base, config_path)?;
    if args.incremental {
        config.index.mode = "incremental".into();
    }
    if args.include_hidden {
        config.repository.include_hidden = true;
    }
    if args.follow_symlinks {
        config.repository.follow_symlinks = true;
    }
    if let Some(n) = args.max_file_size {
        config.repository.max_file_size_bytes = n;
    }
    if let Some(n) = args.max_files {
        config.repository.max_files = n;
    }
    config.repository.include.extend(args.include.clone());
    config.repository.exclude.extend(args.exclude.clone());
    if !args.languages.is_empty() {
        config.repository.languages = args.languages.clone();
    }
    config.validate()?;
    let root = config.resolved_root(&base)?;
    let with_meaning = !args.no_meaning && !args.dry_run;
    let bar = human.then(|| crate::progress::Progress::new(with_meaning, false));
    if human {
        eprintln!();
        eprintln!("  Kortex Indexer ({})", env!("CARGO_PKG_VERSION"));
        eprintln!("  {}", root.display().to_string().escape_debug());
        eprintln!();
    }
    let indexed = kortex_indexer::index_at_root_with_progress(
        &root,
        &config,
        &kortex_indexer::Options {
            full: args.full,
            dry_run: args.dry_run,
            verify: args.verify,
            strict_limits: args.strict_limits,
            keep_locals: false,
        },
        &|event| {
            if let Some(bar) = &bar {
                bar.event(event);
            }
        },
    );
    if indexed.is_err()
        && let Some(bar) = &bar
    {
        bar.finish();
    }
    let r = indexed?;
    // Search by meaning: cards, the deterministic term index and vectors from the embedded model.
    // Derived data, cached by text hash, so re-indexing only embeds what changed.
    let meaning = if r.committed && !args.no_meaning {
        match ensure_meaning(&root, &config, bar.as_deref()) {
            Ok(v) => v,
            Err(error) => {
                if human {
                    eprintln!("Meaning index not built: {error}");
                }
                json!({"error": error.to_string()})
            }
        }
    } else {
        Value::Null
    };
    // Optional compaction, and a hint when a lot of the file is free space.
    let mut compacted = Value::Null;
    let mut reclaimable = 0u64;
    if r.committed {
        match Store::open_with_storage(&root, &config.index.storage, true).and_then(|mut store| {
            if args.compact {
                if let Some(bar) = &bar {
                    bar.phase(
                        "compact",
                        "Compacting the index file (rewrites it; this can take a while)",
                    );
                }
                let lock = store.writer_lock()?;
                let (before, after) = store.compact(&lock)?;
                Ok((json!({"bytes_before": before, "bytes_after": after}), 0))
            } else {
                Ok((Value::Null, store.reclaim_free_pages()?))
            }
        }) {
            Ok((c, free)) => {
                compacted = c;
                reclaimable = free;
            }
            Err(error) => {
                if human {
                    eprintln!("Index not compacted: {error}");
                }
            }
        }
    }
    if let Some(bar) = &bar {
        bar.finish();
    }
    let diagnostics = r.snapshot.diagnostics.len()
        + r.snapshot
            .files
            .iter()
            .map(|f| f.diagnostics.len())
            .sum::<usize>();
    if human {
        let s = &r.snapshot;
        let languages = s
            .files
            .iter()
            .map(|f| f.language.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
            .join(", ");
        println!("Kortex  |  {}", root.display().to_string().escape_debug());
        println!(
            "Languages     {}",
            if languages.is_empty() {
                "none"
            } else {
                &languages
            }
        );
        println!(
            "Files         {} ({} parsed, {} reused)",
            s.files.len(),
            r.parsed,
            r.reused
        );
        if r.added + r.changed + r.deleted > 0 && r.reused > 0 {
            println!(
                "Changes       {} changed, {} added, {} deleted; {} unchanged files reused",
                r.changed, r.added, r.deleted, r.reused
            );
        } else if r.reused > 0 {
            println!("Changes       none; all {} files reused", r.reused);
        }
        println!(
            "Graph         {} symbols, {} relationships",
            s.symbols().count(),
            s.edges.len()
        );
        let calls = call_resolution(s);
        println!(
            "Calls         {} total: {} resolved, {} ambiguous, {} external, {} dynamic, {} unresolved",
            calls["total"],
            calls["exact"].as_u64().unwrap_or(0) + calls["inferred"].as_u64().unwrap_or(0),
            calls["ambiguous"],
            calls["external"],
            calls["dynamic"],
            calls["unresolved"]
        );
        if args.verify {
            println!("Verified      file inventory and source hashes");
        }
        if meaning["vectors"].is_number() {
            println!(
                "Meaning       {} cards, {} vectors ({} embedded now, {}s)",
                meaning["cards"], meaning["vectors"], meaning["embedded_now"], meaning["seconds"]
            );
        }
        println!("Diagnostics   {diagnostics}");
        for d in s
            .diagnostics
            .iter()
            .chain(s.files.iter().flat_map(|f| &f.diagnostics))
            .take(5)
        {
            println!("  - {}", d.escape_debug());
        }
        if diagnostics > 5 {
            println!("  ... {} more", diagnostics - 5);
        }
        let seconds = start.elapsed().as_secs_f64();
        println!();
        if r.committed {
            println!("  Repository indexed successfully ({seconds:.1}s)");
            println!();
            println!(
                "  {} files | {} symbols | {} relationships{}",
                s.files.len(),
                s.symbols().count(),
                s.edges.len(),
                meaning["vectors"]
                    .as_u64()
                    .map(|v| format!(" | {v} meaning vectors"))
                    .unwrap_or_default()
            );
        } else {
            println!("  Dry run complete - not saved ({seconds:.1}s)");
        }
        println!("  {}", root.display().to_string().escape_debug());
        let mb = |b: u64| b as f64 / 1_048_576.0;
        if let (Some(before), Some(after)) = (
            compacted["bytes_before"].as_u64(),
            compacted["bytes_after"].as_u64(),
        ) {
            println!(
                "  Index file compacted: {:.0} MB -> {:.0} MB",
                mb(before),
                mb(after)
            );
        } else if reclaimable > 256 * 1_048_576 {
            println!(
                "  {:.0} MB of the index file is free space; run `kortex index --compact` to give it back.",
                mb(reclaimable)
            );
        }
    }
    Ok(
        json!({"schema_version":"1.0","repo_id":r.snapshot.repo_id,"generation_id":r.snapshot.generation_id,"committed":r.committed,"files":r.snapshot.files.len(),"symbols":r.snapshot.symbols().count(),"edges":r.snapshot.edges.len(),"call_resolution":call_resolution(&r.snapshot),"meaning":meaning,"compacted":compacted,"reclaimable_bytes":reclaimable,"parsed":r.parsed,"reused":r.reused,"skipped_files":r.skipped,"partial":r.skipped > 0,"diagnostic_count":diagnostics,"diagnostics":r.snapshot.diagnostics}),
    )
}
pub(crate) fn run(
    args: IndexArgs,
    config_path: Option<&Path>,
    human: bool,
) -> Result<(Value, i32)> {
    let Some(manifest) = args.workspace.as_deref() else {
        return Ok((one(&args.path, &args, config_path, human)?, 0));
    };
    let roots = kortex_repo::workspace::load(manifest)?;
    let mut items = Vec::new();
    let mut partial = false;
    for root in roots {
        match one(&root, &args, config_path, human) {
            Ok(report) => items.push(json!({"root":root,"result":report})),
            Err(error) => {
                partial = true;
                if human {
                    eprintln!(
                        "{}: {}",
                        root.display().to_string().escape_debug(),
                        error.to_string().escape_debug()
                    );
                }
                items.push(json!({"root":root,"result":kortex_analysis::error_json(&error)}));
            }
        }
    }
    Ok((
        json!({"schema_version":"1.0","workspace":manifest,"partial":partial,"items":items}),
        if partial { 7 } else { 0 },
    ))
}

/// How every CALLS edge ended: resolved to repository code (`exact`/`inferred`), several
/// candidates (`ambiguous`), provably outside the repository (`external`), a local value whose
/// type is not declared (`dynamic`: needs type inference) or no match at all (`unresolved`).
pub(crate) fn call_resolution(snapshot: &kortex_core::Snapshot) -> serde_json::Value {
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for e in snapshot.edges.iter().filter(|e| e.kind == "CALLS") {
        *counts.entry(e.resolution.as_str()).or_default() += 1;
    }
    let total: usize = counts.values().sum();
    let mut out = serde_json::json!({"total": total});
    for k in [
        "exact",
        "inferred",
        "ambiguous",
        "external",
        "dynamic",
        "unresolved",
    ] {
        out[k] = serde_json::json!(counts.get(k).copied().unwrap_or(0));
    }
    out
}

/// Build or complete the meaning index, feeding the progress bar when there is one.
pub(crate) fn ensure_meaning(
    root: &Path,
    config: &Config,
    bar: Option<&crate::progress::Progress>,
) -> Result<Value> {
    if let Some(bar) = bar {
        bar.phase("terms", "Building the word and concept index for search");
    }
    let mut started = false;
    let mut progress = |done: usize, total: usize| {
        if let Some(bar) = bar
            && total > 0
        {
            if !started {
                started = true;
                bar.phase(
                    "embed",
                    &format!("Embedding {total} symbols with the bundled model"),
                );
            }
            bar.step("embed", done, total);
        }
    };
    kortex_analysis::meaning::build_meaning(root, config, &mut progress)
}
