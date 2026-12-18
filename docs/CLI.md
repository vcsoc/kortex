# CLI 0.1.9

Use `kortex index . [--verify]` for a human summary, `kortex view [path]` for the [lazy-loading graph explorer](DESKTOP.md) (desktop app, browser fallback), `kortex report [path] [--output FILE]` for a Markdown project report (overview, Mermaid architecture graph, areas, entry points, riskiest symbols, dependencies, docs, tests, index details; stdout or file, `--json` wraps it as `{"markdown":...}`), and `kortex setup [--dry-run]` for [agent integrations](HARNESSES.md).

Run `kortex --help` and `kortex COMMAND --help` for the actual Clap contract. Global `--repo PATH|ID`, `--config PATH`, and `--json` work before or after subcommands. Without `--repo`, the nearest indexed current-directory ancestor is used; otherwise a single registered repository can be selected. Multiple registry entries require explicit selection.

| Command | Shipped behavior |
|---|---|
| init [path] | Create default TOML and versioned `AGENTS.md` instructions if absent, then build a verified index if no committed index exists; never change Git ignore files |
| index/analyze [path] | Discover, parse/cache, resolve and atomically commit |
| watch [path] | Native events, default 500 ms debounce, two-second reconciliation; Ctrl-C shutdown |
| status [path], doctor | Freshness, graph counts, `skipped_files`, exact diagnostic counts with the first 100 diagnostics of each kind, and SQLite integrity (`status`: quick check bounded by the request deadline, reported as `deferred` if it cannot finish; `doctor`: full check, not deadline-bounded) |
| doctor --repair | Full rebuild of readable index; corruption recovery is manual |
| repos list | Registered repositories, paths, generations and freshness |
| repos remove ID | Unregister; `--delete-index --yes` deletes validated index DB files only |
| query TEXT | Exact/prefix/path/FTS ranking; `--limit 1..500`, `--cursor N` |
| context SELECTOR | Declaration, owner, incoming/outgoing calls, direct tests |
| impact SELECTOR | `--direction upstream|downstream|both`, depth 0..10 |
| trace --from A --to B | Shortest dependency path within node/depth policy |
| changes | Read-only Git hunks to indexed symbols and likely dependents |
| graph SELECTOR | Bounded neighborhood; `--format json|dot|graphml` |
| routes | Framework routes with handlers, consumers, tests and optional bounded processes (`--framework fastapi\|flask\|express\|nestjs`, `--path-prefix`, `--include-processes`, `--limit 1..2000`, `--cursor`). Supports FastAPI `FastAPI`/`APIRouter(prefix=)` + `include_router`, Flask `Flask`/`Blueprint(url_prefix=)` + `register_blueprint` and `route(methods=[...])`, Express `app`/`express.Router()` + `app.use('/p', router)`, NestJS `@Controller(prefix)` + `@Get/@Post/...`. A route registered directly on an application, or on a router mounted in the same file with literal prefixes, is `exact`; routers mounted across modules (resolved by import name), never-mounted routers (reported router-relative with `mounted: false`) and NestJS controllers with a declared version are `inferred`, with a `notes` explanation. Dynamic paths and method lists are never guessed |
| flows | Execution flows: entry points (`route` handlers, `main`, exported functions nothing in the index calls; tests with `--include-tests`) followed breadth-first along resolved CALLS edges. Each flow lists ordered steps (symbol, location, depth, edge resolution and confidence), files and communities crossed, `unresolved_calls` and `truncated`. `--entry SYMBOL` follows one symbol, `--kind route\|main\|exported\|test`, `--depth 1..10` (6), `--max-steps` per flow (40), `--min-steps` (3), `--limit`, `--cursor`. Ordered by communities crossed, files, steps. Only exact/inferred calls are followed; a warning appears when most calls are unresolved |
| communities [ID\|NAME] | Symbols clustered by resolved calls, references, imports, inheritance and containment (deterministic Louvain over the per-snapshot graph; hubs damped). Lists id, name, size (significant symbols), files, cohesion (share of connection weight kept inside), top symbols/files and linked communities; `--min-size N` (3), `--resolution R` (0.1..20, default 2: higher gives smaller communities), `--include-tests`, `--limit`, `--cursor`. With an id prefix or exact name it lists that community's members |
| docs [SYMBOL] | Documents and requirements that describe a symbol (`--path-prefix`, `--limit`, `--cursor`); with no symbol, an inventory of indexed documents |
| drift | Documentation/code differences: `broken_link`, `stale_reference`, `requirement_target_missing`, `unimplemented_requirement`, `unverified_requirement`, `undocumented_symbol`, `ambiguous_reference`, `unmatched_code_span`, `config_path_missing`. `--kind K` (repeatable), `--path-prefix`, `--limit`. Heuristic kinds are labelled; unresolved text is evidence, not proof a document is wrong |
| mcp | SDK stdio transport; not an HTTP service |
| config show/validate/path | Effective config, validation, config/registry paths |
| completion SHELL | bash, zsh, fish, powershell, elvish via clap_complete |
| version | Version/index format and development status |
| serve | `--mcp stdio` aliases the read-only stdio server; plain HTTP remains NOT_IMPLEMENTED P1 |

`init` resolves the selected configuration and builds a verified index when that selection has no committed index. An existing committed index is left unchanged, not automatically refreshed; run `index --verify` to refresh it. Indexing writes private index and registry data and may fail after config or instructions have been created; resolve the error and retry. Only the currently selected configuration and storage are checked, so indexes under other configurations are not detected. `init` preserves an existing config and all `AGENTS.md` content outside the Kortex markers. It creates the file or appends the section when missing. Older section versions prompt on an interactive terminal; only `y` or `yes` approves replacement. JSON and non-interactive invocations leave older sections untouched and report `agents_status: update_declined`; newer versions are also left untouched. Malformed or duplicate markers are refused. The version is a Kortex instruction-content revision, not the Kortex application version. This does not configure an MCP client or install a Pi slash command.

Selectors: symbol ID, exact qualified name, name (ambiguous names error), `path:name`, or `path:line`. Coordinates are 1-based UTF-8 bytes. No rename or source editing operation exists.

Index flags: `--full`/`--incremental`, `--verify` (re-scan inventory), `--strict-limits` (fail on any resource limit instead of excluding files that do not fit; by default excluded files are reported via `skipped_files`, `partial` and a diagnostic, see RESOURCE_BOUNDARIES.md), `--dry-run` (no index/registry write), `--index-only` (normal behavior, no post-index remote work), `--include`, `--exclude`, `--include-hidden`, `--follow-symlinks`, `--max-file-size`, `--max-files`, `--languages rust,python,typescript,javascript,go,kotlin,swift,scala,lua,bash,dart,zig,sql,json,yaml,toml,markdown,rst,asciidoc,text,html,document`. Default exclusions cannot be overridden to scan `.git`/`.kortex`/build/vendor caches. Changing discovery flags changes the config fingerprint; use a persistent TOML config for consistent freshness checks.

`changes --unstaged` (also default) compares worktree to staging; `--staged` compares staging to HEAD; `--base REF [--head REF]` selects revisions. Git is invoked with explicit arguments, external diff/text conversion disabled. Indexed citations may refer to older spans; heed staleness warnings.

Exit codes: 0 success; 2 usage/config; 3 missing repo/index/symbol; 4 ambiguity; 5 explicitly required freshness failure (MCP/API); 6 storage/corruption; 7 partial/limits/content changed; 8 security refusal; 9 timeout/cancellation; 1 unexpected I/O/application failure. Architecture violations exit 10. Human output includes summaries or pretty JSON; `--json` is single-line machine output. Watch emits JSON Lines. MCP stdout is protocol-only.


## Search by meaning

`kortex query <text>` returns the ranked `items` plus `data.layers`: `determined` (words, stems, concepts, doc comments and linked documents, each with `why`), `meaning` (embedded-model hits with `similarity`) and `notes` (for example when the meaning index has not been built). Layers are first-page only. `--no-meaning` returns names and paths only. `kortex index` builds the meaning index (`--no-meaning` skips it); `kortex view` builds it once for older indexes. JSON of `kortex index --json` has a `meaning` object (cards, vectors, embedded_now, seconds).


## Progress while indexing

`kortex index` shows what it is doing on stderr: a header with the version and project, then a progress bar with the current phase and counts (scanning files, parsing N files with the worker count, resolving calls/imports/references, checking nothing changed, saving symbols and relationships, building the word and concept index, embedding symbols with the bundled model). In a terminal the bar redraws on one line with a spinner and elapsed time; when stderr is piped or redirected it prints one plain line per phase (`[ 50%] Resolving ...`). The summary on stdout ends with `Repository indexed successfully (N s)`, the file, symbol, relationship and meaning-vector totals, and what changed since the previous index (`N changed, N added, N deleted; N unchanged files reused`). `--json` stays silent and unchanged apart from the `meaning` object. Library users get the same phases from `kortex_indexer::index_at_root_with_progress`.


## Reading the output

Every command prints for people by default and for programs with `--json`.

- **Tables** have a header row and a rule under it, align numbers to the right, and shorten the widest cells (file paths keep their end, with `…` at the start) to fit your terminal. Set `COLUMNS` to force a width. Colour is used only on a terminal and never with `NO_COLOR` set.
- **Names, not ids:** `context`, `impact`, `trace`, `changes`, `graph` and `check` look up the symbols behind each relationship, so callers, callees and violations show names and `file:line` locations.
- **Footers** say when the answer is partial (some files skipped or parser warnings), when a list was truncated, and give the `--cursor` for the next page.
- **Failures** print `error: CODE  message` followed by a `hint:` with the next thing to try (`kortex query ...`, `kortex index`, `--timeout-ms`...).
- `kortex graph` prints a table by default; `--format json|dot|graphml` selects an export.
- `kortex check --cycles` finds import cycles between files (strongly connected groups over resolved IMPORTS edges) and prints a concrete closed path of real edges for each; the same is available as a `forbid_cycles` rule (`"kind":"forbid_cycles"`, `from.path` selecting the files) next to `forbid_dependency` in `--rules-json`.
- `kortex impact SYMBOL --also OTHER_PROJECT` (repeatable) asks the same question of other projects. The match is by name only, because nothing links symbols across projects; each project answers with its risk, dependent files and where the name is defined, or says it was not found.
- `kortex query` leads with **Best matches**: the words layer, the meaning layer and the name/path list fused by reciprocal rank, with test and documentation files ranked lower unless the query asks for them (`data.layers.best`, each entry says which layers found it).
- `kortex check` takes rules inline (`--rules-json`) or from a file (`--rules-file rules.json`); `kortex check --help` shows an example. It exits 0 when it passes, 10 when a violation is proven and 7 when the evidence is incomplete.
- `kortex doctor` prints a checks table: integrity, freshness, index file size and free space, search-by-meaning readiness, coverage and registry. A passing quick integrity check is remembered while the index file is untouched, so `status` stays fast on very large indexes.
