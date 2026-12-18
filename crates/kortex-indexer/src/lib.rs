//! Full/incremental indexing with cached facts and atomic generation publication.
mod resources;
use kortex_config::Config;
use kortex_core::{Error, PARSER_VERSION, ParsedFile, Result, Snapshot, id, public_path};
use kortex_storage::Store;
use rayon::prelude::*;
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

pub use kortex_core::SKIPPED_DIAGNOSTIC;
/// Bounded number of relationship-resolution retries after shedding low-priority files.
const MAX_RESOLUTION_ATTEMPTS: usize = 32;

#[derive(Default)]
pub struct Options {
    pub full: bool,
    pub dry_run: bool,
    pub verify: bool,
    /// Fail the whole index on any resource limit instead of excluding the files that do
    /// not fit. The default excludes them deterministically and reports a partial index.
    pub strict_limits: bool,
    /// Keep function-local bindings (parameters, variables inside functions) and their
    /// relationships in the graph. Off by default: they are resolution inputs, not graph content.
    /// Resolver tests turn it on to check how each use binds.
    pub keep_locals: bool,
}
/// What the indexer is doing, for a progress display. `done`/`total` count the unit named in `detail`.
#[derive(Debug, Clone)]
pub enum Event {
    /// A new phase starts (`discover`, `parse`, `resolve`, `verify`, `save`).
    Phase { phase: &'static str, detail: String },
    /// Progress inside a phase.
    Step {
        phase: &'static str,
        done: usize,
        total: usize,
    },
}
pub struct Report {
    pub snapshot: Snapshot,
    /// Files new since the previous index, changed since it, and no longer present.
    pub added: usize,
    pub changed: usize,
    pub deleted: usize,
    pub parsed: usize,
    pub reused: usize,
    pub committed: bool,
    /// Discovered files excluded from the graph because resource limits were reached.
    pub skipped: usize,
}

/// Admission priority: primary source first, then tests/examples, then vendored or
/// generated code. Lower ranks are admitted first and shed last. Path order breaks ties.
pub fn admission_rank(path: &str) -> u8 {
    let lower = path.to_ascii_lowercase();
    let segments: Vec<&str> = lower.split('/').collect();
    let (directories, name) = segments.split_at(segments.len().saturating_sub(1));
    let name = name.first().copied().unwrap_or_default();
    let vendored = directories.iter().any(|s| {
        matches!(
            *s,
            "vendor"
                | "vendored"
                | "third_party"
                | "third-party"
                | "thirdparty"
                | "external"
                | "extern"
                | "deps"
                | "generated"
                | "__generated__"
                | "gen"
                | "testdata"
                | "fixtures"
                | "__fixtures__"
                | "__snapshots__"
                | "__mocks__"
        )
    }) || [
        ".min.",
        ".generated.",
        ".g.",
        "_pb2.",
        ".pb.",
        "_generated.",
    ]
    .iter()
    .any(|marker| name.contains(marker));
    if vendored {
        return 2;
    }
    let tests = directories.iter().any(|s| {
        matches!(
            *s,
            "test"
                | "tests"
                | "__tests__"
                | "spec"
                | "specs"
                | "e2e"
                | "testing"
                | "bench"
                | "benches"
                | "benchmarks"
                | "examples"
                | "mocks"
        )
    }) || name.starts_with("test_")
        || ["_test.", "_tests.", ".test.", ".spec.", "_spec."]
            .iter()
            .any(|marker| name.contains(marker));
    u8::from(tests)
}

fn skipped_file(file: &ParsedFile, reason: &str) -> ParsedFile {
    ParsedFile {
        path: file.path.clone(),
        language: file.language.clone(),
        content_hash: file.content_hash.clone(),
        size_bytes: file.size_bytes,
        symbols: vec![],
        references: vec![],
        imports: vec![],
        import_scopes: vec![],
        import_spans: vec![],
        diagnostics: vec![format!("{SKIPPED_DIAGNOSTIC}: {reason}")],
    }
}
/// Marks a file left out on purpose because it is machine output, not source anyone reads.
pub const GENERATED_DIAGNOSTIC: &str = "generated file not indexed";

/// A JavaScript/TypeScript file that is a minified or bundled build artefact: long lines carrying
/// thousands of one-letter bindings that only add noise (in one real repository 29% of all symbols
/// came from such bundles). Judged from the text alone, never executed.
pub fn looks_minified(language: &str, source: &str) -> bool {
    if !matches!(language, "javascript" | "typescript") || source.len() < 8 * 1024 {
        return false;
    }
    let mut lines = 0usize;
    let mut longest = 0usize;
    for line in source.split('\n') {
        lines += 1;
        longest = longest.max(line.len());
    }
    longest > 2_000 && source.len() / lines.max(1) > 200
}
fn is_skipped(file: &ParsedFile) -> bool {
    file.diagnostics
        .iter()
        .any(|d| d.starts_with(SKIPPED_DIAGNOSTIC))
}
enum Work<'a> {
    Cached(&'a ParsedFile),
    Parsed(Box<ParsedFile>),
}
pub fn index(path: &Path, config: &Config, options: &Options) -> Result<Report> {
    config.validate()?;
    let base = kortex_repo::root(path)?;
    let root = config.resolved_root(&base)?;
    index_at_root(&root, config, options)
}
/// Index an already selected effective root. Does not expand to a Git ancestor or relocate twice.
pub fn index_at_root(path: &Path, config: &Config, options: &Options) -> Result<Report> {
    index_at_root_with_progress(path, config, options, &|_| {})
}
/// As [`index_at_root`], reporting what it is doing so a caller can show progress.
pub fn index_at_root_with_progress(
    path: &Path,
    config: &Config,
    options: &Options,
    progress: &(dyn Fn(Event) + Sync),
) -> Result<Report> {
    let control = kortex_core::RequestControl::new(std::time::Duration::from_secs(24 * 60 * 60))?;
    index_selected(path, config, options, None, &control, progress)
}

/// Index using policy authority explicitly supplied by the SDK caller.
/// Callers must reacquire external policy bytes before each invocation; an
/// attestation is not itself a durable freshness token.
pub fn index_at_root_authorized(
    path: &Path,
    config: &Config,
    options: &Options,
    inputs: &kortex_repo::PolicyInputs,
    control: &kortex_core::RequestControl,
) -> Result<Report> {
    index_selected(path, config, options, Some(inputs), control, &|_| {})
}
fn index_selected(
    path: &Path,
    config: &Config,
    options: &Options,
    inputs: Option<&kortex_repo::PolicyInputs>,
    control: &kortex_core::RequestControl,
    progress: &(dyn Fn(Event) + Sync),
) -> Result<Report> {
    config.validate()?;
    let root = path.canonicalize()?;
    if !root.is_dir() || root.to_str().is_none() {
        return Err(Error::new(
            "PATH_REFUSED",
            "effective root must be a UTF-8 directory",
            8,
        ));
    }
    // Establish policy authority before creating or opening an index.
    let discover = || -> Result<_> {
        match inputs {
            Some(inputs) => {
                kortex_repo::discover_authorized_profiled(&root, config, inputs, control)
                    .map(|(inventory, _, policy)| (inventory, Some(policy.digest)))
            }
            None => kortex_repo::discover_with_control(&root, config, control)
                .map(|inventory| (inventory, None)),
        }
    };
    progress(Event::Phase {
        phase: "discover",
        detail: "Scanning files".into(),
    });
    let (inventory, policy) = discover()?;
    progress(Event::Step {
        phase: "discover",
        done: inventory.files.len(),
        total: inventory.files.len(),
    });
    let directory = Store::directory_for(&root, &config.index.storage)?;
    let mut store = if !options.dry_run || directory.join("index.db").exists() {
        Some(Store::open_with_storage(
            &root,
            &config.index.storage,
            !options.dry_run,
        )?)
    } else {
        None
    };
    let lock = if options.dry_run {
        None
    } else {
        Some(
            store
                .as_ref()
                .ok_or_else(|| Error::new("STORAGE_ERROR", "missing store", 6))?
                .writer_lock()?,
        )
    };
    let old = store.as_ref().and_then(|s| s.load().ok());
    // What changed since the previous index (by content hash), for the summary.
    let (mut added, mut changed, mut deleted) = (0usize, 0usize, 0usize);
    if let Some(o) = &old {
        let before: std::collections::BTreeMap<&str, &str> = o
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.content_hash.as_str()))
            .collect();
        let now: std::collections::BTreeSet<&str> =
            inventory.files.iter().map(|f| f.path.as_str()).collect();
        for f in &inventory.files {
            match before.get(f.path.as_str()) {
                None => added += 1,
                Some(h) if *h != f.content_hash => changed += 1,
                _ => {}
            }
        }
        deleted = before.keys().filter(|p| !now.contains(**p)).count();
    } else {
        added = inventory.files.len();
    }
    let config_hash = config.fingerprint()?;
    let repo_id = id(&["repository", &public_path(&root)]);
    let cached: std::collections::BTreeMap<_, _> = old
        .as_ref()
        .filter(|o| {
            !options.full
                && config.index.mode != "full"
                && o.config_hash == config_hash
                && o.grammar_hash == PARSER_VERSION
                && o.repo_id == repo_id
        })
        .into_iter()
        // Previously excluded files are never reused as facts: retry them every run.
        .flat_map(|o| {
            o.files
                .iter()
                .filter(|f| !is_skipped(f))
                .map(|f| (f.path.as_str(), f))
        })
        .collect();
    let cpus = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .min(8);
    let workers = if config.index.workers == 0 {
        cpus
    } else {
        config.index.workers.min(cpus).max(1)
    };
    let pool = rayon::ThreadPoolBuilder::new()
        // Recursive emitters run only after AST depth admission, on a declared stack.
        .stack_size(8 * 1024 * 1024)
        .num_threads(workers)
        .build()
        .map_err(|e| Error::new("WORKER_POOL", e.to_string(), 1))?;
    let admission = resources::Admission::new(&config.index.resources);
    let output_limits = admission.output_limits();
    let parse_limits = kortex_parse::ParseLimits {
        max_ast_nodes: config.index.resources.max_file_ast_nodes,
        max_ast_depth: config.index.resources.max_file_ast_depth,
    };
    // Deterministic admission order, independent of worker scheduling: parse a bounded batch
    // in parallel, then admit sequentially. Files are stored back in inventory order.
    let mut order: Vec<usize> = (0..inventory.files.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&inventory.files[a].path, &inventory.files[b].path);
        (admission_rank(a), a).cmp(&(admission_rank(b), b))
    });
    let mut slots: Vec<Option<ParsedFile>> = vec![None; inventory.files.len()];
    // Function-local bindings of reused files: put back before resolution (see `Snapshot::locals`).
    let mut restored_locals = std::collections::BTreeMap::new();
    let mut admitted_bytes = vec![0usize; inventory.files.len()];
    let (mut parsed, mut reused, mut skipped) = (0usize, 0usize, 0usize);
    let total_files = inventory.files.len();
    progress(Event::Phase {
        phase: "parse",
        detail: format!("Parsing {total_files} files ({workers} workers)"),
    });
    for batch in order.chunks(workers * 8) {
        let results: Vec<Result<Work>> = pool.install(|| {
            batch
                .par_iter()
                .map(|&i| -> Result<Work> {
                    let file = &inventory.files[i];
                    let language = kortex_repo::language(&file.path).unwrap_or("");
                    if looks_minified(language, &file.source) {
                        let empty = ParsedFile {
                            path: file.path.clone(),
                            language: language.to_owned(),
                            content_hash: file.content_hash.clone(),
                            size_bytes: file.source.len(),
                            symbols: vec![],
                            references: vec![],
                            imports: vec![],
                            import_scopes: vec![],
                            import_spans: vec![],
                            diagnostics: vec![format!(
                                "{GENERATED_DIAGNOSTIC}: minified or bundled build output"
                            )],
                        };
                        return Ok(Work::Parsed(Box::new(empty)));
                    }
                    if let Some(f) = cached
                        .get(file.path.as_str())
                        .filter(|f| f.content_hash == file.content_hash)
                    {
                        return Ok(Work::Cached(f));
                    }
                    kortex_parse::parse_bounded_with_output_limits(
                        &repo_id,
                        &file.path,
                        kortex_repo::language(&file.path)
                            .ok_or_else(|| Error::new("UNSUPPORTED_LANGUAGE", &file.path, 7))?,
                        &file.source,
                        &parse_limits,
                        &output_limits,
                    )
                    .map(|f| Work::Parsed(Box::new(f)))
                })
                .collect()
        });
        for (&i, result) in batch.iter().zip(results) {
            let file = &inventory.files[i];
            // Cached facts are admitted by reference before cloning.
            let outcome = result.and_then(|work| {
                let bytes = admission.admit(match &work {
                    Work::Cached(f) => f,
                    Work::Parsed(f) => f,
                })?;
                Ok((work, bytes))
            });
            match outcome {
                Ok((Work::Cached(f), bytes)) => {
                    if let Some(moved) = old.as_ref().and_then(|o| o.locals.get(&f.path)) {
                        restored_locals.insert(f.path.clone(), moved.clone());
                    }
                    slots[i] = Some(f.clone());
                    admitted_bytes[i] = bytes;
                    reused += 1;
                }
                Ok((Work::Parsed(f), bytes)) => {
                    slots[i] = Some(*f);
                    admitted_bytes[i] = bytes;
                    parsed += 1;
                }
                Err(error) if !options.strict_limits && error.code == "RESOURCE_LIMIT" => {
                    let language = kortex_repo::language(&file.path).unwrap_or_default();
                    slots[i] = Some(skipped_file(
                        &ParsedFile {
                            path: file.path.clone(),
                            language: language.into(),
                            content_hash: file.content_hash.clone(),
                            size_bytes: file.source.len(),
                            symbols: vec![],
                            references: vec![],
                            imports: vec![],
                            import_scopes: vec![],
                            import_spans: vec![],
                            diagnostics: vec![],
                        },
                        &error.message,
                    ));
                    skipped += 1;
                    parsed += 1;
                }
                Err(error) => return Err(error),
            }
        }
        progress(Event::Step {
            phase: "parse",
            done: parsed + reused,
            total: total_files,
        });
    }
    progress(Event::Step {
        phase: "parse",
        done: total_files,
        total: total_files,
    });
    let files = slots
        .into_iter()
        .map(|f| f.ok_or_else(|| Error::new("INTERNAL_STATE", "unadmitted file slot", 1)))
        .collect::<Result<Vec<_>>>()?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| Error::new("CLOCK_ERROR", e.to_string(), 1))?
        .as_nanos()
        .to_string();
    let mut snapshot = Snapshot {
        repo_id,
        root: public_path(&root),
        generation_id: id(&["generation", &timestamp, &std::process::id().to_string()]),
        git_head: kortex_repo::head(&root),
        config_hash,
        grammar_hash: PARSER_VERSION.into(),
        resolution_hash: kortex_repo::inputs::resolution_fingerprint(&root),
        files,
        edges: vec![],
        diagnostics: inventory.diagnostics,
        locals: restored_locals,
        memo: Default::default(),
    };
    snapshot.restore_locals();
    let go_manifest =
        kortex_repo::read_confined(&root, "go.mod", config.repository.max_file_size_bytes)
            .unwrap_or_default();
    let go_module = go_manifest
        .lines()
        .find_map(|l| l.trim().strip_prefix("module "))
        .map(|m| m.trim().trim_matches('"'));
    let mut context = kortex_languages::ResolutionContext {
        go_module: go_module.map(str::to_owned),
        ..Default::default()
    };
    // Module resolution inputs: every tsconfig/jsconfig (with `extends`) and workspace package
    // manifest the index contains, so aliases and monorepo packages resolve to repository files.
    {
        let max = config.repository.max_file_size_bytes;
        let read = |path: &str| kortex_repo::read_confined(&root, path, max).ok();
        let mut configs = 0usize;
        let manifests: Vec<(String, String)> = snapshot
            .files
            .iter()
            .filter(|f| f.language == "json")
            .filter_map(|f| {
                let (dir, name) = f.path.rsplit_once('/').unwrap_or(("", &f.path));
                matches!(name, "tsconfig.json" | "jsconfig.json" | "package.json")
                    .then(|| (dir.to_owned(), name.to_owned()))
            })
            .collect();
        for (dir, name) in manifests {
            configs += 1;
            if configs > 1000 {
                snapshot
                    .diagnostics
                    .push("module-resolution manifests beyond 1000 ignored".into());
                break;
            }
            let path = if dir.is_empty() {
                name.clone()
            } else {
                format!("{dir}/{name}")
            };
            let Some(source) = read(&path) else { continue };
            if name == "package.json" {
                context.add_package_json(&dir, &source);
            } else if let Err(error) = context.add_tsconfig(&dir, &source, &read) {
                snapshot
                    .diagnostics
                    .push(format!("{path}: alias configuration ignored: {error}"));
            }
        }
    }
    // Safe fallback: cached immutable parse facts are reused, but ALL resolution is rebuilt.
    // No dependent graph is retained, so manifest/import/export edits cannot leave stale edges.
    let limits = &config.index.resources;
    let resolution_limits = kortex_languages::ResolutionLimits {
        max_edges: limits.max_edges,
        max_candidate_memberships: limits.max_candidate_memberships,
        max_edge_bytes: limits.max_edge_bytes,
        max_imports: limits.max_imports,
        max_fact_bytes: limits.max_parsed_bytes,
    };
    progress(Event::Phase {
        phase: "resolve",
        detail: "Resolving calls, imports and references".into(),
    });
    let mut attempts = 0;
    snapshot.edges = loop {
        match kortex_languages::resolve_bounded_with_context(
            &snapshot,
            &context,
            &resolution_limits,
        ) {
            Ok(edges) => break edges,
            Err(error)
                if !options.strict_limits
                    && error.code == "RESOURCE_LIMIT"
                    && attempts < MAX_RESOLUTION_ATTEMPTS =>
            {
                attempts += 1;
                // Shed roughly a tenth of the admitted facts, lowest priority first, and retry.
                let total: usize = admitted_bytes.iter().sum();
                if total == 0 {
                    return Err(error);
                }
                let target = (total / 10).max(1);
                let mut removed = 0;
                for &i in order.iter().rev() {
                    if removed >= target {
                        break;
                    }
                    if admitted_bytes[i] == 0 {
                        continue;
                    }
                    removed += admitted_bytes[i];
                    admitted_bytes[i] = 0;
                    snapshot.files[i] = skipped_file(
                        &snapshot.files[i],
                        &format!("relationship budget exceeded ({})", error.message),
                    );
                    skipped += 1;
                }
            }
            Err(error) => return Err(error),
        }
    };
    // Resolution is done: keep the graph to declarations and module-level variables.
    let (local_count, local_edges) = if options.keep_locals {
        (0, 0)
    } else {
        snapshot.split_locals()
    };
    kortex_core::trace_note(&format!(
        "locals: {local_count} function-local bindings and {local_edges} relationships left out of the graph"
    ));
    if skipped > 0 {
        // First, so bounded diagnostic views always show it.
        snapshot.diagnostics.insert(0, format!(
            "{SKIPPED_DIAGNOSTIC}: {skipped} of {} files were excluded because the repository exceeds index resource limits; results are partial. Tests, examples, vendored and generated code are excluded first; add repository.exclude patterns to choose what is indexed",
            snapshot.files.len()
        ));
    }
    progress(Event::Phase {
        phase: "verify",
        detail: format!(
            "Checking nothing changed during indexing ({} relationships)",
            snapshot.edges.len()
        ),
    });
    // Re-evaluate selected policy and the full inventory even without --verify:
    // source-only checks cannot detect newly included or excluded paths.
    let (fresh, fresh_policy) = discover()?;
    let before: Vec<_> = snapshot
        .files
        .iter()
        .map(|f| (&f.path, &f.content_hash))
        .collect();
    let after: Vec<_> = fresh
        .files
        .iter()
        .map(|f| (&f.path, &f.content_hash))
        .collect();
    if policy != fresh_policy || before != after {
        return Err(Error::new(
            "FILES_CHANGED",
            "repository or ignore policy changed during indexing; retry",
            7,
        ));
    }
    if snapshot.resolution_hash != kortex_repo::inputs::resolution_fingerprint(&root) {
        return Err(Error::new(
            "FILES_CHANGED",
            "resolution inputs changed during indexing; retry",
            7,
        ));
    }
    if let (Some(store), Some(lock)) = (&mut store, &lock) {
        progress(Event::Phase {
            phase: "save",
            detail: format!(
                "Saving {} symbols and {} relationships",
                snapshot.symbols().count(),
                snapshot.edges.len()
            ),
        });
        store.commit(&snapshot, lock)?;
        if let Some(origin) = &config.origin {
            kortex_storage::registry::Registry::open()?.register_with_selection(
                &snapshot,
                &kortex_storage::registry::RepositorySelection {
                    invocation_root: origin.invocation_root.clone(),
                    explicit_config: origin.explicit_config.clone(),
                    effective_root: root.clone(),
                },
            )?;
        }
    }
    Ok(Report {
        snapshot,
        added,
        changed,
        deleted,
        parsed,
        reused,
        committed: !options.dry_run,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn persistence_resolution_incremental_and_full_equivalence() {
        let d = tempfile::tempdir().unwrap();
        let c = Config::default();
        fs::create_dir(d.path().join("src")).unwrap();
        fs::write(
            d.path().join("src/lib.rs"),
            "mod auth; use crate::auth::check; fn entry() { check(); missing(); }",
        )
        .unwrap();
        fs::write(d.path().join("src/auth.rs"), "pub fn check() {}").unwrap();
        let first = index(d.path(), &c, &Options::default()).unwrap();
        assert_eq!(first.parsed, 2);
        let calls: Vec<_> = first
            .snapshot
            .edges
            .iter()
            .filter(|e| e.kind == "CALLS")
            .collect();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls.iter().filter(|e| e.resolution == "exact").count(), 1);
        assert_eq!(
            calls
                .iter()
                .filter(|e| matches!(e.resolution.as_str(), "unresolved" | "dynamic" | "external"))
                .count(),
            1
        );
        let second = index(d.path(), &c, &Options::default()).unwrap();
        assert_eq!(second.reused, 2);
        fs::write(d.path().join("src/auth.rs"), "pub fn check() { check(); }").unwrap();
        let incremental = index(
            d.path(),
            &c,
            &Options {
                verify: true,
                ..Options::default()
            },
        )
        .unwrap();
        assert_eq!(incremental.parsed, 1);
        let full = index(
            d.path(),
            &c,
            &Options {
                full: true,
                verify: true,
                ..Options::default()
            },
        )
        .unwrap();
        assert_eq!(incremental.snapshot.files, full.snapshot.files);
        assert_eq!(incremental.snapshot.edges, full.snapshot.edges);
        let s = Store::open(d.path(), false).unwrap();
        assert_eq!(s.load().unwrap().generation_id, full.snapshot.generation_id);
        assert!(
            !s.keyword(&full.snapshot.generation_id, "check", 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            s.keyword(&first.snapshot.generation_id, "check", 10)
                .unwrap()
                .is_empty()
        );
    }
    #[test]
    fn ambiguity_and_shadowing_are_not_guessed() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.py"),"def check(): pass\ndef check(): pass\ndef entry(): check()\ndef shadow(check): check()\n").unwrap();
        fs::write(
            d.path().join("other.py"),
            "def missing(): pass\ndef other(): unrelated()\n",
        )
        .unwrap();
        let r = index(d.path(), &Config::default(), &Options::default()).unwrap();
        assert_eq!(
            r.snapshot
                .edges
                .iter()
                .filter(|e| e.resolution == "ambiguous")
                .count(),
            1
        );
        assert_eq!(
            r.snapshot
                .edges
                .iter()
                .filter(|e| matches!(e.resolution.as_str(), "unresolved" | "dynamic" | "external"))
                .count(),
            2
        );
        assert!(
            r.snapshot
                .edges
                .iter()
                .filter(|e| e.resolution == "ambiguous")
                .all(|e| e.target_id.is_none() && e.candidates.len() == 2)
        );
    }
    #[test]
    fn dry_run_does_not_create_index() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.rs"), "fn x(){}").unwrap();
        let r = index(
            d.path(),
            &Config::default(),
            &Options {
                dry_run: true,
                ..Options::default()
            },
        )
        .unwrap();
        assert!(!r.committed);
        assert!(!d.path().join(".kortex").exists());
    }
    #[test]
    fn cross_file_four_languages() {
        for (main, source, dependency, body) in [
            (
                "main.py",
                "from auth import check\ndef entry(): check()\n",
                "auth.py",
                "def check(): pass\n",
            ),
            (
                "main.ts",
                "import {check} from './auth'; function entry(){check();}",
                "auth.ts",
                "export function check(){}",
            ),
            (
                "main.js",
                "import {check} from './auth.js'; function entry(){check();}",
                "auth.js",
                "export function check(){}",
            ),
            (
                "main.go",
                "package main\nimport \"app/auth\"\nfunc entry(){auth.Check()}",
                "auth/auth.go",
                "package auth\nfunc Check(){}",
            ),
        ] {
            let d = tempfile::tempdir().unwrap();
            if let Some(p) = Path::new(dependency).parent() {
                fs::create_dir_all(d.path().join(p)).unwrap();
            }
            fs::write(d.path().join(main), source).unwrap();
            fs::write(d.path().join(dependency), body).unwrap();
            fs::write(d.path().join("go.mod"), "module app\n").unwrap();
            let r = index(d.path(), &Config::default(), &Options::default()).unwrap();
            assert_eq!(
                r.snapshot
                    .edges
                    .iter()
                    .filter(|e| e.kind == "CALLS" && e.resolution == "exact")
                    .count(),
                1,
                "{main}: {:?}",
                r.snapshot.edges
            );
        }
    }
}

#[cfg(test)]
mod minified_tests {
    use super::looks_minified;

    #[test]
    fn bundles_are_recognised_and_ordinary_source_is_not() {
        let bundle = format!("var a=1;{}\n", "function f(){return a}".repeat(400));
        assert!(looks_minified("javascript", &bundle));
        assert!(looks_minified("typescript", &bundle));
        assert!(
            !looks_minified("python", &bundle),
            "only JS/TS bundles are judged"
        );
        let ordinary = "const value = compute(input);\nexport default value;\n".repeat(400);
        assert!(!looks_minified("javascript", &ordinary));
        assert!(
            !looks_minified("javascript", "var a=1;"),
            "tiny files are never bundles"
        );
        // A long data line inside an otherwise normal file is not a bundle.
        let mixed = format!(
            "{}const x = \"{}\";\n",
            "let y = 1;\n".repeat(2000),
            "z".repeat(2500)
        );
        assert!(!looks_minified("javascript", &mixed));
    }
}
