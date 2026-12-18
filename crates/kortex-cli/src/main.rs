//! Native Kortex command line. Machine stdout contains JSON/protocol traffic only.
mod explore;
mod http;
mod indexing;
mod init;
mod output;
mod progress;
mod setup;
use clap::{Args, CommandFactory, Parser, Subcommand};
use http::serve_http;
use kortex_analysis::{ReadService, Service, error_json, resolve_selection};
use kortex_config::Config;
use kortex_core::{Error, RequestControl, Result};
use kortex_storage::{Store, registry::Registry};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Parser)]
#[command(
    name = "kortex",
    version,
    about = "Local-first code intelligence",
    arg_required_else_help = true
)]
struct Cli {
    /// Print the complete structured result as JSON (for scripts and tools) instead of tables.
    #[arg(long, global = true)]
    json: bool,
    /// Project to use: its folder or a repository id (default: the current folder).
    #[arg(long, global = true)]
    repo: Option<String>,
    /// Use this configuration file instead of the project's .kortex.toml.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Fail instead of answering from an index that is out of date.
    #[arg(long, global = true)]
    require_fresh: bool,
    /// Ask about this exact index generation.
    #[arg(long, global = true)]
    generation_id: Option<String>,
    /// Give up after this many milliseconds (default 30000, at most 600000).
    #[arg(long, global = true, value_parser = clap::value_parser!(u64).range(1..=600000))]
    timeout_ms: Option<u64>,
    /// Most symbols a graph walk may visit (at most 10000).
    #[arg(long, global = true)]
    max_nodes: Option<usize>,
    /// Largest answer to produce, in bytes (longer lists are shortened and flagged).
    #[arg(long, global = true)]
    max_response_bytes: Option<usize>,
    #[command(subcommand)]
    command: Command,
}
#[derive(Args)]
struct IndexArgs {
    #[arg(default_value = ".")]
    path: PathBuf,
    /// Explicit version-1 workspace manifest; repository paths resolve relative to it.
    #[arg(long, conflicts_with = "path")]
    workspace: Option<PathBuf>,
    #[arg(long, conflicts_with = "incremental")]
    full: bool,
    #[arg(long)]
    incremental: bool,
    #[arg(long)]
    index_only: bool,
    #[arg(long)]
    dry_run: bool,
    #[arg(long)]
    verify: bool,
    /// Fail on any resource limit instead of excluding files that do not fit (partial index).
    #[arg(long)]
    strict_limits: bool,
    #[arg(long)]
    include_hidden: bool,
    #[arg(long)]
    follow_symlinks: bool,
    #[arg(long)]
    max_file_size: Option<u64>,
    #[arg(long)]
    max_files: Option<usize>,
    #[arg(long)]
    include: Vec<String>,
    #[arg(long)]
    exclude: Vec<String>,
    #[arg(long, value_delimiter = ',')]
    languages: Vec<String>,
    /// Do not build the search-by-meaning index (the embedded model is not run).
    #[arg(long)]
    no_meaning: bool,
    /// Afterwards rewrite the index file without its free pages (needs spare disk space about the
    /// size of the live data). Indexes created by this version stay compact by themselves.
    #[arg(long)]
    compact: bool,
}
const CHECK_EXAMPLE: &str = r#"Example (rules.json): forbid the ui folder from depending on db code
  {"rules":[{"id":"ui-not-db","kind":"forbid_dependency",
             "from":{"path":"ui/**"},"to":{"path":"db/**"},"edge_kinds":["CALLS","IMPORTS"]}]}
  kortex check --rules-file rules.json
Exit codes: 0 passed, 10 a violation was proven, 7 not proven (evidence incomplete)."#;
const TRACE_EXAMPLE: &str = "Example: kortex trace --from login --to hash_password";
const CONTEXT_EXAMPLE: &str =
    "Example: kortex context require_auth   (or path:name such as src/auth.py:require_auth)";
#[derive(Subcommand)]
enum Command {
    /// Set up a project: write .kortex.toml and agent instructions, then build the first index.
    Init {
        /// Project folder.
        #[arg(default_value = ".")]
        path: PathBuf,
    },
    /// Build or refresh the code graph (and the search-by-meaning index) for a project.
    #[command(alias = "analyze")]
    Index(IndexArgs),
    /// Connect local agent harnesses to Kortex (default: detect installed clients).
    Setup(setup::Options),
    /// Keep the index up to date: re-index whenever files change.
    Watch {
        /// Project folder.
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Wait this long after the last change before re-indexing (50 to 60000 ms).
        #[arg(long)]
        debounce_ms: Option<u64>,
    },
    /// Show what is indexed (files, symbols, relationships) and whether the index is current.
    Status {
        /// Project folder (default: the current one).
        path: Option<PathBuf>,
    },
    /// Explore the indexed graph in the desktop app (browser explorer if the app is unavailable).
    View {
        #[arg(default_value = ".", conflicts_with = "repo")]
        path: PathBuf,
        /// Use the browser explorer instead of the desktop app.
        #[arg(long)]
        browser: bool,
        /// Start the browser explorer and print its URL without launching a browser.
        #[arg(long)]
        no_open: bool,
        /// Loopback port for the browser explorer (default: any free port).
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
    /// Write a Markdown report of the whole project (overview, architecture diagram, areas, risks).
    Report {
        #[arg(default_value = ".", conflicts_with = "repo")]
        path: PathBuf,
        /// Write the report to this file instead of printing it.
        #[arg(long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Validate a selected registered graph; automatic browser handoff is not yet available.
    Dashboard {
        #[arg(default_value = ".", conflicts_with = "repo")]
        path: PathBuf,
        /// Inspect the selected graph without starting a service or opening a browser.
        #[arg(long)]
        check: bool,
    },
    /// List the projects Kortex knows about, or forget one.
    Repos {
        #[command(subcommand)]
        command: Repos,
    },
    /// Find symbols by name, path, concept or meaning ("authentication" finds requireAuth).
    Query {
        /// What to look for: a name, a path fragment or a description in plain words.
        text: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        language: Option<String>,
        #[arg(long)]
        kind: Option<String>,
        #[arg(long)]
        path_prefix: Option<String>,
        /// Skip the meaning layer and the determined concept layer (names and paths only).
        #[arg(long)]
        no_meaning: bool,
    },
    /// Everything around one symbol: where it is defined, who calls it, what it calls and uses.
    #[command(after_help = CONTEXT_EXAMPLE)]
    Context {
        /// Symbol name, path:name, qualified name or id.
        symbol: String,
    },
    /// What would be affected by changing a symbol (callers and their callers, tests, documents).
    Impact {
        /// Symbol name, path:name, qualified name or id.
        symbol: String,
        #[arg(long,default_value="upstream",value_parser=["upstream","downstream","both"])]
        direction: String,
        #[arg(long, default_value_t = 3)]
        depth: usize,
        /// Also look for the same name in another project (its folder or repository id; repeatable).
        /// The match is by name, so check the files it lists.
        #[arg(long, value_name = "PROJECT")]
        also: Vec<String>,
    },
    /// Find a proven chain of calls between two symbols.
    #[command(after_help = TRACE_EXAMPLE)]
    Trace {
        /// Where the chain starts.
        #[arg(long)]
        from: String,
        /// Where it should end.
        #[arg(long)]
        to: String,
        #[arg(long, default_value_t = 10)]
        depth: usize,
    },
    /// Map a git diff to the symbols it changes and what they affect (default: working tree changes).
    Changes {
        /// Compare against this revision (for example HEAD~3).
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        head: Option<String>,
        #[arg(long, conflicts_with = "unstaged")]
        staged: bool,
        #[arg(long)]
        unstaged: bool,
    },
    /// The neighbourhood of a symbol as a table, JSON, Graphviz dot or GraphML.
    Graph {
        /// Symbol name, path:name, qualified name or id.
        symbol: String,
        #[arg(long, default_value_t = 2)]
        depth: usize,
        /// table (default for people), json, dot or graphml.
        #[arg(long,default_value="table",value_parser=["table","json","dot","graphml"])]
        format: String,
    },
    /// Discover framework-evidenced routes and bounded process/test associations.
    Routes {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long, value_parser = ["fastapi", "flask", "express", "nestjs"])]
        framework: Option<String>,
        #[arg(long)]
        path_prefix: Option<String>,
        #[arg(long)]
        include_processes: bool,
    },
    /// Execution flows: entry points (routes, main, exported functions nothing calls) and the
    /// resolved call chains they reach, with the files and communities each one crosses.
    Flows {
        /// Follow only this entry symbol (name, path:name, qualified name or id).
        #[arg(long)]
        entry: Option<String>,
        /// Only flows from this kind of entry point.
        #[arg(long, value_parser = ["route", "main", "exported", "test"])]
        kind: Option<String>,
        /// Also start flows from test functions and follow calls into test files.
        #[arg(long)]
        include_tests: bool,
        /// Call depth to follow (1..10).
        #[arg(long, default_value_t = 6)]
        depth: usize,
        /// Most steps kept per flow (1..500).
        #[arg(long, default_value_t = 40)]
        max_steps: usize,
        /// Fewest steps a flow must have to be listed (default 3, or 1 with --entry).
        #[arg(long)]
        min_steps: Option<usize>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Communities: groups of symbols that call, reference and import each other far more than
    /// the rest of the code. Give a community id (prefix) or name for its members.
    Communities {
        /// Community id (or unique id prefix) or exact name; omit to list communities.
        community: Option<String>,
        /// Smallest community to list (symbols, files not counted).
        #[arg(long, default_value_t = 3)]
        min_size: usize,
        /// Also cluster test files (left out by default).
        #[arg(long)]
        include_tests: bool,
        /// Clustering resolution (0.1..20): higher gives smaller, tighter communities.
        #[arg(long)]
        resolution: Option<f64>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Show documents and requirements describing a symbol, or inventory indexed documents.
    Docs {
        /// Symbol to document; omit for a document inventory.
        symbol: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        path_prefix: Option<String>,
    },
    /// Report documentation/code drift: broken links, stale references, unmet requirements.
    Drift {
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        path_prefix: Option<String>,
        /// Restrict to finding kinds (repeatable).
        #[arg(long = "kind")]
        kinds: Vec<String>,
    },
    /// Evaluate architecture rules (for example "ui must not call db"); proven violations exit 10.
    #[command(after_help = CHECK_EXAMPLE)]
    Check {
        /// Rules as a JSON object: {"rules":[...]} with optional "rules_version" and "max_violations".
        #[arg(long, conflicts_with = "rules_file")]
        rules_json: Option<String>,
        /// Read the same JSON from a file (at most 64 KiB).
        #[arg(long, value_name = "FILE")]
        rules_file: Option<PathBuf>,
        /// Find import cycles between files (a shortcut for a `forbid_cycles` rule over every file).
        #[arg(long, conflicts_with_all = ["rules_json", "rules_file"])]
        cycles: bool,
    },
    /// Run the MCP server on standard input/output so AI tools can query the graph.
    Mcp {
        #[arg(long,default_value="stdio",value_parser=["stdio"])]
        transport: String,
    },
    /// Run the local HTTP API (loopback only, bearer token), or the MCP server with --mcp.
    Serve {
        /// Alias for `mcp --transport stdio`; never starts an HTTP listener.
        #[arg(long, value_parser = ["stdio"], conflicts_with_all = ["host", "port", "auth_token_env", "allow_repo", "cors_origin", "web_assets"])]
        mcp: Option<String>,
        /// Numeric IP; trusted config or 127.0.0.1 by default.
        #[arg(long)]
        host: Option<String>,
        /// Trusted config or 7337 by default.
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        auth_token_env: Option<String>,
        /// Explicit registered repository IDs authorized for this bearer principal.
        #[arg(long)]
        allow_repo: Vec<String>,
        /// Exact browser origins permitted to call the API (default: none).
        #[arg(long)]
        cors_origin: Vec<String>,
        /// Explicit owner-supplied prebuilt web directory, loopback-only; never downloaded.
        #[arg(long)]
        web_assets: Option<PathBuf>,
    },
    /// Show or validate the effective configuration.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
    /// Health check of the index: integrity, freshness, size, coverage and search readiness.
    Doctor {
        /// Rebuild the index from scratch, preserving the old one as a backup.
        #[arg(long)]
        repair: bool,
    },
    /// Print a shell completion script (bash, zsh, fish, powershell, elvish).
    Completion { shell: clap_complete::Shell },
    /// Show the version and what is built in.
    Version,
}
#[derive(Subcommand)]
enum Repos {
    /// List registered projects with their index state.
    List {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        cursor: Option<String>,
    },
    /// Forget a project (and optionally delete its index).
    Remove {
        /// Repository id from `kortex repos list`.
        repo_id: String,
        #[arg(long)]
        delete_index: bool,
        #[arg(long)]
        yes: bool,
    },
}
#[derive(Subcommand)]
enum ConfigCommand {
    /// Print every effective setting.
    Show,
    /// Check that the configuration is valid.
    Validate,
    /// Show where the repository, user and registry configuration live.
    Path,
}
/// The desktop app: `KORTEX_VIEWER` (authoritative when set), else beside this executable, else `PATH`.
fn find_viewer() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("KORTEX_VIEWER") {
        let explicit = PathBuf::from(explicit);
        return explicit.is_file().then_some(explicit);
    }
    let name = format!("kortex-viewer{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe().ok()?.with_file_name(&name);
    if beside.is_file() {
        return Some(beside);
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(&name))
        .find(|p| p.is_file())
}
fn main() {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            if e.use_stderr() && !protocol_requested() && std::env::args_os().any(|a| a == "--json")
            {
                println!(
                    "{}",
                    error_json(&Error::new("INVALID_USAGE", e.to_string(), 2))
                );
            } else {
                let _ = e.print();
            }
            std::process::exit(e.exit_code());
        }
    };
    let json = cli.json;
    let protocol = matches!(
        &cli.command,
        Command::Mcp { .. } | Command::Serve { mcp: Some(_), .. }
    );
    if let Err(e) = run(cli) {
        if json && !protocol {
            println!("{}", error_json(&e));
        } else {
            eprintln!("{}", output::error_text(e.code, &e.message));
        }
        std::process::exit(e.exit);
    }
}
// Even parse failures in stdio mode must not contaminate protocol stdout.
fn protocol_requested() -> bool {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let value_flags = [
            "--repo",
            "--config",
            "--generation-id",
            "--timeout-ms",
            "--max-nodes",
            "--max-response-bytes",
        ];
        if value_flags.iter().any(|flag| args[i] == *flag) {
            i += 2;
        } else if args[i] == "--json"
            || args[i] == "--require-fresh"
            || value_flags
                .iter()
                .any(|flag| args[i].to_string_lossy().starts_with(&format!("{flag}=")))
        {
            i += 1;
        } else if args[i].to_string_lossy().starts_with('-') {
            // Even an unknown global flag before the stdio command must not turn
            // its parse error into JSON on protocol stdout.
            i += 1;
        } else {
            return args[i] == "mcp"
                || (args[i] == "serve"
                    && args[i + 1..]
                        .iter()
                        .any(|a| a == "--mcp" || a.to_string_lossy().starts_with("--mcp=")));
        }
    }
    false
}
fn emit(value: Value, json_output: bool) {
    emit_named(value, json_output, &output::Names::default());
}
/// Commands without an analysis envelope (version, config, repos remove...): a table or facts
/// block for people, the value itself for `--json`.
fn emit_view(kind: &str, value: Value, json_output: bool) {
    if json_output {
        println!("{value}");
    } else if let Some(view) = output::render_view(kind, &value, &output::Theme::detect()) {
        println!("{view}");
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
    }
}
/// Look up the symbols an edge list refers to, so tables can show names instead of ids.
fn resolve_names(service: &ReadService, control: &RequestControl, result: &Value) -> output::Names {
    let mut names = output::Names::default();
    for id in output::wanted_ids(result) {
        if let Ok(Some(symbol)) = service.get_symbol(&id, control) {
            names.0.insert(
                id,
                output::Brief::of(&serde_json::to_value(&symbol).unwrap_or_default()),
            );
        }
    }
    names
}
fn emit_named(value: Value, json_output: bool, names: &output::Names) {
    if json_output {
        println!("{value}");
    } else if let Some(view) = output::render(&value, names, &output::Theme::detect()) {
        println!("{view}");
    } else {
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "serialization failed".into())
        );
    }
}
fn run(cli: Cli) -> Result<()> {
    let output = cli.json;
    match cli.command {
        Command::Version => emit_view(
            "version",
            json!({"schema_version":"1.0","version":env!("CARGO_PKG_VERSION"),"index_format_version":1,"release_status":"source-available; see LICENSE","embedded_model":"all-MiniLM-L6-v2 (Apache-2.0), used for search by meaning"}),
            output,
        ),
        Command::Completion { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "kortex", &mut std::io::stdout())
        }
        Command::View {
            path,
            browser,
            no_open,
            port,
        } => {
            let selector = cli
                .repo
                .as_deref()
                .or_else(|| path.to_str())
                .ok_or_else(|| Error::new("PATH_REFUSED", "Expected UTF-8 project path", 8))?;
            let (root, _) = resolve_selection(Some(selector), cli.config.as_deref())?;
            let id = kortex_core::id(&["repository", &kortex_core::public_path(&root)]);
            ReadService::open_registered(&id, &root, cli.config.as_deref())?;
            // Indexes from before the overview projection get it added once (derived data only);
            // from then on opening a project reads a few thousand rows, not the whole graph.
            let started = std::time::Instant::now();
            if kortex_analysis::ensure_graph_overview(&id, &root, cli.config.as_deref())? {
                eprintln!(
                    "Added the graph overview to this index ({:.1}s, one time).",
                    started.elapsed().as_secs_f64()
                );
            }
            // Search by meaning needs its index (one time for indexes made before it existed).
            if let Ok(config) = kortex_config::Config::load(&root, cli.config.as_deref())
                && let Ok(effective) = config.resolved_root(&root)
                && !kortex_analysis::meaning::meaning_complete(&effective, &config).unwrap_or(true)
            {
                eprintln!("Building the search-by-meaning index for this project (one time)...");
                let bar = progress::Progress::new(true, true);
                let built = indexing::ensure_meaning(&effective, &config, Some(&bar));
                bar.finish();
                if let Err(error) = built {
                    eprintln!("Meaning index not built: {error}");
                }
            }
            // The desktop app is the primary explorer. If it is not installed or cannot start
            // (no WebKitGTK/WebView2, no display), fall back to the same view in a browser.
            let mut fallback = None;
            if !browser && !no_open {
                match find_viewer() {
                    Some(viewer) => match std::process::Command::new(&viewer).arg(&id).status() {
                        Ok(status) if status.success() => {
                            if output {
                                emit(json!({"repo_id":id,"closed":true}), true);
                            }
                            return Ok(());
                        }
                        Ok(status) => {
                            fallback = Some(format!("the desktop app exited with {status}"))
                        }
                        Err(e) => {
                            fallback = Some(format!("cannot launch {}: {e}", viewer.display()))
                        }
                    },
                    None => {
                        fallback = Some("the desktop app (kortex-viewer) is not installed".into())
                    }
                }
            }
            if let Some(reason) = fallback {
                eprintln!("{reason}; opening the browser explorer instead.");
            }
            let view = kortex_analysis::open_graph_view(&id, &root, cli.config.as_deref())?;
            explore::run(view, port, !no_open, output)?;
        }
        Command::Report { path, output: file } => {
            let selector = cli
                .repo
                .as_deref()
                .or_else(|| path.to_str())
                .ok_or_else(|| Error::new("PATH_REFUSED", "Expected UTF-8 project path", 8))?;
            let (root, _) = resolve_selection(Some(selector), cli.config.as_deref())?;
            let id = kortex_core::id(&["repository", &kortex_core::public_path(&root)]);
            ReadService::open_registered(&id, &root, cli.config.as_deref())?;
            kortex_analysis::ensure_graph_overview(&id, &root, cli.config.as_deref())?;
            let view = kortex_analysis::open_graph_view(&id, &root, cli.config.as_deref())?;
            let markdown = view.report()?;
            match file {
                Some(file) => {
                    std::fs::write(&file, &markdown).map_err(|e| {
                        Error::new(
                            "WRITE_FAILED",
                            format!("cannot write {}: {e}", file.display()),
                            8,
                        )
                    })?;
                    if output {
                        println!(
                            "{}",
                            json!({"written":file.display().to_string(),"bytes":markdown.len()})
                        );
                    } else {
                        println!(
                            "Report written to {} ({} bytes)",
                            file.display(),
                            markdown.len()
                        );
                    }
                }
                None if output => println!("{}", json!({"markdown":markdown})),
                None => print!("{markdown}"),
            }
        }
        Command::Dashboard { path, check } => {
            if cli.repo.is_some() {
                return Err(Error::new(
                    "INVALID_USAGE",
                    "dashboard selects a path, not --repo",
                    2,
                ));
            }
            let path = path
                .to_str()
                .ok_or_else(|| Error::new("PATH_REFUSED", "repository path must be UTF-8", 8))?;
            let (root, _) = resolve_selection(Some(path), cli.config.as_deref())?;
            let repo_id = kortex_core::id(&["repository", &kortex_core::public_path(&root)]);
            let service = ReadService::open_registered(&repo_id, &root, cli.config.as_deref())?;
            let control = RequestControl::new(std::time::Duration::from_secs(30))?;
            let status = service.execute_with_control("status", &json!({}), &control)?;
            if check {
                emit(status, output);
            } else {
                return Err(Error::new(
                    "DASHBOARD_UNAVAILABLE",
                    "secure automatic browser handoff is not implemented; no service was started. Use dashboard --check to inspect the selected graph, or see web/README.md for explicit authenticated setup",
                    2,
                ));
            }
        }
        Command::Init { path } => {
            let root = kortex_repo::root(&path)?;
            let config_path = cli
                .config
                .clone()
                .unwrap_or_else(|| root.join(".kortex.toml"));
            let config = toml::to_string_pretty(&Config::default())
                .map_err(|e| Error::new("INVALID_CONFIG", e.to_string(), 2))?;
            use std::io::Write;
            let config_status = match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&config_path)
            {
                Ok(mut file) => {
                    file.write_all(config.as_bytes())?;
                    "created"
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => "existing",
                Err(error) => return Err(error.into()),
            };
            let agents_status = init::install(&root, output)?;
            let index = indexing::init_index(&root, cli.config.as_deref()).map_err(|error| {
                Error::new(error.code, format!("Initialization wrote or preserved configuration and agent instructions, but indexing failed: {}. Retry init after resolving the error.", error.message), error.exit)
            })?;
            emit_view(
                "init",
                json!({"config_path":config_path,"config_status":config_status,"agents_path":root.join("AGENTS.md"),"agents_status":agents_status,"index":index,"note":"Source ignore files were not modified. Keep index data private."}),
                output,
            );
        }
        Command::Setup(options) => setup::run(options, output)?,
        Command::Index(args) => {
            let (report, exit) = indexing::run(args, cli.config.as_deref(), !output)?;
            if output {
                emit(report, true);
            }
            if exit != 0 {
                std::process::exit(exit);
            }
        }
        Command::Watch { path, debounce_ms } => {
            let base = kortex_repo::root(&path)?;
            let config = Config::load(&base, cli.config.as_deref())?;
            let root = config.resolved_root(&base)?;
            let debounce_ms = debounce_ms.unwrap_or(config.index.watch_debounce_ms);
            if !(50..=60000).contains(&debounce_ms) {
                return Err(Error::new(
                    "INVALID_CONFIG",
                    "debounce must be at least 50ms",
                    2,
                ));
            }
            let running = Arc::new(AtomicBool::new(true));
            let signal = running.clone();
            ctrlc::set_handler(move || signal.store(false, Ordering::SeqCst))
                .map_err(|e| Error::new("SIGNAL_ERROR", e.to_string(), 1))?;
            let events = kortex_repo::watch::Events::new(&root)?;
            let first =
                kortex_indexer::index_at_root(&root, &config, &kortex_indexer::Options::default())?;
            if !output {
                println!(
                    "\n  Kortex  watching {}\n  Re-indexes when files change (waits {debounce_ms} ms after the last change). Press Ctrl+C to stop.\n  Index ready: generation {}.\n",
                    root.display(),
                    &first.snapshot.generation_id[..8.min(first.snapshot.generation_id.len())]
                );
            } else {
                emit(
                    json!({"watching":root,"generation_id":first.snapshot.generation_id,"strategy":"native events with reconciliation","interval_ms":debounce_ms}),
                    output,
                );
            }
            while running.load(Ordering::SeqCst) {
                events.wait(std::time::Duration::from_millis(debounce_ms))?;
                if !running.load(Ordering::SeqCst) {
                    break;
                }
                let c = Config::load(&base, cli.config.as_deref())?;
                if c.resolved_root(&base)? != root {
                    return Err(Error::new(
                        "WATCH_ROOT_CHANGED",
                        "configured root changed; restart the watcher explicitly",
                        2,
                    ));
                }
                let service = Service::open_at_root(&root, c.clone())?;
                if service.freshness()? == "stale" {
                    match kortex_indexer::index_at_root(
                        &root,
                        &c,
                        &kortex_indexer::Options {
                            verify: true,
                            ..Default::default()
                        },
                    ) {
                        Ok(r) if !output => {
                            println!(
                                "  re-indexed: {} parsed, {} reused, {} skipped (generation {})",
                                r.parsed,
                                r.reused,
                                r.skipped,
                                &r.snapshot.generation_id[..8.min(r.snapshot.generation_id.len())]
                            );
                        }
                        Ok(r) => {
                            emit(
                                json!({"generation_id":r.snapshot.generation_id,"parsed":r.parsed,"reused":r.reused,"skipped_files":r.skipped,"partial":r.skipped > 0}),
                                output,
                            );
                        }
                        Err(e) => eprintln!("watch: {e}; retrying on next scan"),
                    }
                }
            }
        }
        Command::Repos { command } => match command {
            Repos::List { limit, cursor } => {
                if cursor
                    .as_ref()
                    .is_some_and(|s| !s.starts_with("kr1.") || s.len() > 512)
                {
                    return Err(Error::new(
                        "INVALID_CURSOR",
                        "expected shared pinned registry cursor",
                        2,
                    ));
                }
                emit(
                    kortex_analysis::list_repos_page(&json!({"limit":limit,"cursor":cursor}))?,
                    output,
                );
            }
            Repos::Remove {
                repo_id,
                delete_index,
                yes,
            } => {
                let registry = Registry::open()?;
                let row = registry
                    .list()?
                    .into_iter()
                    .find(|r| r.0 == repo_id)
                    .ok_or_else(|| Error::new("REPO_NOT_FOUND", &repo_id, 3))?;
                if delete_index {
                    if !yes {
                        return Err(Error::new(
                            "CONFIRMATION_REQUIRED",
                            "--delete-index requires --yes",
                            8,
                        ));
                    }
                    let root = Path::new(&row.1);
                    let store =
                        Service::open_registered(&repo_id, root, cli.config.as_deref())?.store;
                    let _lock = store.writer_lock()?;
                    let directory = store.directory.clone();
                    drop(store);
                    for name in ["index.db", "index.db-wal", "index.db-shm"] {
                        let p = directory.join(name);
                        if p.exists() {
                            if p.symlink_metadata()?.file_type().is_symlink() {
                                return Err(Error::new(
                                    "PATH_REFUSED",
                                    "index member is a symlink",
                                    8,
                                ));
                            }
                            std::fs::remove_file(p)?;
                        }
                    }
                }
                registry.remove(&repo_id)?;
                emit_view(
                    "removed",
                    json!({"removed":repo_id,"index_deleted":delete_index}),
                    output,
                );
            }
        },
        Command::Config { command } => {
            let selector = cli.repo.as_deref().unwrap_or(".");
            let (root, config) = resolve_selection(Some(selector), cli.config.as_deref())?;
            match command {
                ConfigCommand::Show => {
                    emit_view("config_show", serde_json::to_value(config)?, output)
                }
                ConfigCommand::Validate => {
                    emit_view("config_validate", json!({"valid":true}), output)
                }
                ConfigCommand::Path => emit_view(
                    "config_path",
                    json!({"repository":config.origin.as_ref().map_or_else(|| root.join(".kortex.toml"), |origin| origin.explicit_config.clone().unwrap_or_else(|| origin.invocation_root.join(".kortex.toml"))),"user":kortex_config::user_config_path(),"registry":Registry::path()?}),
                    output,
                ),
            }
        }
        Command::Mcp { .. } => kortex_mcp::serve(cli.repo.as_deref(), cli.config.as_deref())?,
        Command::Serve { mcp: Some(_), .. } => {
            kortex_mcp::serve(cli.repo.as_deref(), cli.config.as_deref())?
        }
        Command::Serve {
            host,
            port,
            auth_token_env,
            allow_repo,
            cors_origin,
            web_assets,
            ..
        } => {
            serve_http(
                host,
                port,
                auth_token_env,
                allow_repo,
                cors_origin,
                cli.config.as_deref(),
                web_assets.as_deref(),
            )?;
        }
        Command::Doctor { repair } => {
            let (root, c) = resolve_selection(cli.repo.as_deref(), cli.config.as_deref())?;
            let mut preservation = None;
            if repair {
                let report = Store::repair(&root, &c.index.storage)?;
                preservation = Some(
                    json!({"backup_directory":report.backup_directory,"preserved_files":report.preserved_files}),
                );
                kortex_indexer::index_at_root(
                    &root,
                    &c,
                    &kortex_indexer::Options {
                        full: true,
                        verify: true,
                        ..Default::default()
                    },
                )?;
            }
            // Status from recorded metadata within the normal request deadline, then the
            // full integrity check, which is explicit diagnosis and not request-bounded.
            let service = ReadService::open_at_root(&root, c.clone())?;
            let mut status = service.execute("status", &json!({}))?;
            drop(service);
            let store = Store::open_with_storage(&root, &c.index.storage, false)?;
            status["data"]["integrity"] = json!(store.integrity()?);
            status["data"]["integrity_check"] = json!("full");
            if let Some(preservation) = preservation {
                status["repair"] = preservation;
            }
            // Facts about the index file itself, for the checks table.
            let meaning = store
                .meaning_status(kortex_analysis::meaning::MODEL_KEY)
                .unwrap_or_default();
            let index_file = store.directory.join("index.db");
            status["doctor"] = json!({
                "path": index_file,
                "size_bytes": std::fs::metadata(&index_file).map(|m| m.len()).unwrap_or(0),
                "reclaimable_bytes": store.reclaimable_bytes().unwrap_or(0),
                "meaning_cards": meaning.cards,
                "meaning_vectors": meaning.vectors,
                "meaning_missing": meaning.missing_vectors,
                "registry": Registry::path().ok(),
            });
            emit_view("doctor", status, output);
        }
        command => {
            let mut also_projects: Vec<String> = vec![];
            let (op, mut args, format, path) = match command {
                Command::Status { path } => ("status", json!({}), None, path),
                Command::Query {
                    text,
                    limit,
                    cursor,
                    language,
                    kind,
                    path_prefix,
                    no_meaning,
                } => {
                    if cursor
                        .as_ref()
                        .is_some_and(|s| !s.starts_with("kx1.") || s.len() > 512)
                    {
                        return Err(Error::new(
                            "INVALID_CURSOR",
                            "expected shared generation-pinned cursor",
                            2,
                        ));
                    }
                    let mut args = json!({"text":text,"limit":limit});
                    if no_meaning {
                        args["meaning"] = json!(false);
                    }
                    for (key, value) in [
                        ("cursor", cursor),
                        ("language", language),
                        ("kind", kind),
                        ("path_prefix", path_prefix),
                    ] {
                        if let Some(value) = value {
                            args[key] = json!(value);
                        }
                    }
                    ("query", args, None, None)
                }
                Command::Context { symbol } => ("context", json!({"symbol":symbol}), None, None),
                Command::Impact {
                    symbol,
                    direction,
                    depth,
                    also,
                } => {
                    also_projects = also;
                    (
                        "impact",
                        json!({"symbol":symbol,"direction":direction,"depth":depth}),
                        None,
                        None,
                    )
                }
                Command::Trace { from, to, depth } => (
                    "trace",
                    json!({"from":from,"to":to,"depth":depth}),
                    None,
                    None,
                ),
                Command::Changes {
                    base,
                    head,
                    staged,
                    unstaged,
                } => {
                    let mut args = json!({"staged":staged,"unstaged":unstaged});
                    if let Some(base) = base {
                        args["base"] = json!(base);
                    }
                    if let Some(head) = head {
                        args["head"] = json!(head);
                    }
                    ("changes", args, None, None)
                }
                Command::Graph {
                    symbol,
                    depth,
                    format,
                } => (
                    "graph",
                    json!({"symbol":symbol,"depth":depth}),
                    Some(format),
                    None,
                ),
                Command::Routes {
                    limit,
                    cursor,
                    framework,
                    path_prefix,
                    include_processes,
                } => {
                    if cursor
                        .as_ref()
                        .is_some_and(|s| !s.starts_with("kx1.") || s.len() > 512)
                    {
                        return Err(Error::new(
                            "INVALID_CURSOR",
                            "expected shared generation-pinned cursor",
                            2,
                        ));
                    }
                    let mut args = json!({"limit":limit,"include_processes":include_processes});
                    for (key, value) in [
                        ("cursor", cursor),
                        ("framework", framework),
                        ("path_prefix", path_prefix),
                    ] {
                        if let Some(value) = value {
                            args[key] = json!(value);
                        }
                    }
                    ("routes", args, None, None)
                }
                Command::Flows {
                    entry,
                    kind,
                    include_tests,
                    depth,
                    max_steps,
                    min_steps,
                    limit,
                    cursor,
                } => {
                    let mut args = json!({"limit":limit,"include_tests":include_tests,"depth":depth,"max_steps":max_steps});
                    for (key, value) in [("entry", entry), ("kind", kind), ("cursor", cursor)] {
                        if let Some(value) = value {
                            if key == "cursor" && (!value.starts_with("kx1.") || value.len() > 512)
                            {
                                return Err(Error::new(
                                    "INVALID_CURSOR",
                                    "expected shared generation-pinned cursor",
                                    2,
                                ));
                            }
                            args[key] = json!(value);
                        }
                    }
                    if let Some(min_steps) = min_steps {
                        args["min_steps"] = json!(min_steps);
                    }
                    ("flows", args, None, None)
                }
                Command::Communities {
                    community,
                    min_size,
                    include_tests,
                    resolution,
                    limit,
                    cursor,
                } => {
                    let mut args =
                        json!({"limit":limit,"min_size":min_size,"include_tests":include_tests});
                    if let Some(resolution) = resolution {
                        args["resolution"] = json!(resolution);
                    }
                    for (key, value) in [("community", community), ("cursor", cursor)] {
                        if let Some(value) = value {
                            if key == "cursor" && (!value.starts_with("kx1.") || value.len() > 512)
                            {
                                return Err(Error::new(
                                    "INVALID_CURSOR",
                                    "expected shared generation-pinned cursor",
                                    2,
                                ));
                            }
                            args[key] = json!(value);
                        }
                    }
                    ("communities", args, None, None)
                }
                Command::Docs {
                    symbol,
                    limit,
                    cursor,
                    path_prefix,
                } => {
                    let mut args = json!({"limit":limit});
                    for (key, value) in [
                        ("symbol", symbol),
                        ("cursor", cursor),
                        ("path_prefix", path_prefix),
                    ] {
                        if let Some(value) = value {
                            if key == "cursor" && (!value.starts_with("kx1.") || value.len() > 512)
                            {
                                return Err(Error::new(
                                    "INVALID_CURSOR",
                                    "expected shared generation-pinned cursor",
                                    2,
                                ));
                            }
                            args[key] = json!(value);
                        }
                    }
                    ("docs", args, None, None)
                }
                Command::Drift {
                    limit,
                    cursor,
                    path_prefix,
                    kinds,
                } => {
                    let mut args = json!({"limit":limit});
                    if !kinds.is_empty() {
                        args["kinds"] = json!(kinds);
                    }
                    for (key, value) in [("cursor", cursor), ("path_prefix", path_prefix)] {
                        if let Some(value) = value {
                            if key == "cursor" && (!value.starts_with("kx1.") || value.len() > 512)
                            {
                                return Err(Error::new(
                                    "INVALID_CURSOR",
                                    "expected shared generation-pinned cursor",
                                    2,
                                ));
                            }
                            args[key] = json!(value);
                        }
                    }
                    ("drift", args, None, None)
                }
                Command::Check {
                    rules_json,
                    rules_file,
                    cycles,
                } => {
                    if cycles {
                        let rules = json!({"rules_version":"1.0","max_violations":100,"rules":[{
                            "id":"no-import-cycles","kind":"forbid_cycles",
                            "from":{"path":"**"},"to":{"path":"**"},"edge_kinds":["IMPORTS"]}]});
                        ("check", rules, None, None)
                    } else {
                        let rules_json = match (rules_json, rules_file) {
                            (Some(json), _) => json,
                            (None, Some(file)) => {
                                let meta = std::fs::metadata(&file)?;
                                if meta.len() > 65536 {
                                    return Err(Error::new(
                                        "INVALID_INPUT",
                                        "rules file exceeds 64 KiB",
                                        2,
                                    ));
                                }
                                std::fs::read_to_string(&file)?
                            }
                            (None, None) => {
                                return Err(Error::new(
                                    "INVALID_USAGE",
                                    "give --rules-json or --rules-file",
                                    2,
                                ));
                            }
                        };
                        if rules_json.len() > 65536 {
                            return Err(Error::new(
                                "INVALID_INPUT",
                                "rules JSON exceeds 64 KiB",
                                2,
                            ));
                        }
                        ("check", serde_json::from_str(&rules_json)?, None, None)
                    }
                }
                _ => return Err(Error::new("INVALID_COMMAND", "unexpected command", 2)),
            };
            if cli.require_fresh {
                args["require_fresh"] = json!(true);
            }
            if let Some(generation) = cli.generation_id {
                args["generation_id"] = json!(generation);
            }
            if let Some(timeout) = cli.timeout_ms {
                args["timeout_ms"] = json!(timeout);
            }
            if let Some(budget) = cli.max_response_bytes {
                args["max_response_bytes"] = json!(budget);
            }
            if let Some(nodes) = cli.max_nodes {
                args["max_nodes"] = json!(nodes);
            }
            let control = RequestControl::new(std::time::Duration::from_millis(
                cli.timeout_ms.unwrap_or(60_000),
            ))?;
            let signal = control.clone();
            ctrlc::set_handler(move || signal.cancel())
                .map_err(|e| Error::new("SIGNAL_ERROR", e.to_string(), 1))?;
            control.check()?;
            let selector = path
                .as_ref()
                .map(|path| {
                    path.to_str().ok_or_else(|| {
                        Error::new("PATH_REFUSED", "repository path must be UTF-8", 8)
                    })
                })
                .transpose()?
                .or(cli.repo.as_deref());
            let service = ReadService::open_selected(selector, cli.config.as_deref())?;
            let mut result = service.execute_with_control(op, &args, &control)?;
            if op == "impact" && !also_projects.is_empty() {
                result["data"]["other_repositories"] =
                    impact_elsewhere(&also_projects, &args, cli.config.as_deref(), &control);
            }
            let check_exit = if op == "check" {
                result["data"]["exit_code"].as_i64().unwrap_or(7) as i32
            } else {
                0
            };
            match format.as_deref() {
                Some("dot") => print!("{}", kortex_analysis::dot(&result["data"])),
                Some("graphml") => print!("{}", graphml(&result["data"])),
                Some("json") => emit(result, true),
                _ => {
                    let names = if output {
                        output::Names::default()
                    } else {
                        resolve_names(&service, &control, &result)
                    };
                    emit_named(result, output, &names)
                }
            }
            // The process is about to end: freeing millions of small allocations one by one would
            // add seconds on a large index and the operating system reclaims them at once anyway.
            if check_exit != 0 {
                std::process::exit(check_exit);
            }
            std::mem::forget(service);
        }
    }
    Ok(())
}
/// The same impact question asked of other projects. They are matched by name only (nothing links a
/// symbol in one project to a symbol in another), so each answer says so and names its files.
fn impact_elsewhere(
    projects: &[String],
    args: &Value,
    config: Option<&Path>,
    control: &kortex_core::RequestControl,
) -> Value {
    let mut out = vec![];
    for project in projects {
        let entry = (|| -> Result<Value> {
            let service = ReadService::open_selected(Some(project.as_str()), config)?;
            let result = service.execute_with_control("impact", args, control)?;
            let data = &result["data"];
            Ok(json!({
                "project": project,
                "found": true,
                "target": data["target"],
                "risk": data["risk"],
                "risk_score": data["risk_score"],
                "files": data["files"],
                "affected_files": data["affected_files"].as_array().map(|f| f.iter().take(50).cloned().collect::<Vec<_>>()),
                "note": "matched by name; nothing links symbols across projects",
            }))
        })();
        out.push(entry.unwrap_or_else(|error| {
            json!({"project": project, "found": false, "error": error.code, "message": error.message})
        }));
    }
    json!(out)
}
fn graphml(graph: &Value) -> String {
    fn escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<graphml xmlns=\"http://graphml.graphdrawing.org/xmlns\"><key id=\"name\" for=\"node\" attr.name=\"name\" attr.type=\"string\"/><graph edgedefault=\"directed\">\n",
    );
    if let Some(nodes) = graph["nodes"].as_array() {
        for n in nodes {
            out.push_str(&format!(
                "<node id=\"{}\"><data key=\"name\">{}</data></node>\n",
                escape(n["symbol_id"].as_str().unwrap_or("")),
                escape(n["qualified_name"].as_str().unwrap_or(""))
            ));
        }
    }
    if let Some(edges) = graph["edges"].as_array() {
        for e in edges {
            if let Some(t) = e["target_id"].as_str() {
                out.push_str(&format!(
                    "<edge source=\"{}\" target=\"{}\"/>\n",
                    escape(e["source_id"].as_str().unwrap_or("")),
                    escape(t)
                ));
            }
        }
    }
    out.push_str("</graph></graphml>\n");
    out
}
