# Changelog

## 0.1.9 - Complete coverage, a smaller graph, routes, flows, communities, cycles, report and PDF export

Driven by a Kortex vs GitNexus comparison on a 13,000-file Python/TypeScript monorepo and a 2,200-file NestJS/React repository (reports under `bench/compare`).

- **Everything is indexed.** On the large repository 5,889 files (almost all tests) used to be dropped because relationships were measured in verbose JSON bytes and hit a 2 GiB cap; test coverage was 5%. Relationships are now smaller (32-hex ids, compact stored form) and the cap is 4 GiB, so all source files are indexed. Minified or bundled JavaScript/TypeScript build output (29% of that repository's symbols) is left out on purpose and listed as "generated file not indexed".
- **A much smaller graph and index.** Function-local bindings (parameters and variables inside functions) are resolution inputs, not graph content: they are no longer stored as symbols or relationships (about 37% of nodes and 46% of relationships on both test repositories) but are kept so an incremental index resolves exactly like a full one (`Snapshot::locals`, new test `locals_graph`). Symbol, file and relationship ids are 128 bits (32 hex) instead of 256; relationship rows keep only what the table columns do not already hold; each file's table row keeps a summary instead of a second copy of its facts. Athena index 1,654 MB -> 613 MB; see `docs/PERFORMANCE.md` for the large repository. Older indexes are rebuilt by the next `kortex index` (parser version bump).
- **Faster commands.** The snapshot is stored as independent compressed parts that load on all cores, and commands skip the function-local bindings they never use.
- **Routes.** FastAPI `APIRouter(prefix=)` and `include_router`, Flask `Blueprint`, Express `Router` with `app.use`, and NestJS controllers (`@Controller` plus `@Get`/`@Post`...); mounted paths are exact where established and `inferred` with `mounted:false` where not. 95.6% of a 1,024-decorator ground truth on the large repository and 99.9% on Athena. Route listing no longer reads every file: it chooses candidates from index facts and renders only the requested page.
- **New: `kortex flows` and `kortex communities`.** Execution flows follow resolved calls from routes, `main` and exported entry points; communities are deterministic Louvain clusters of the resolved graph with name, cohesion and neighbours. Also MCP tools and HTTP routes.
- **New: `kortex check --cycles`** finds import cycles between files and shows a concrete closed path; `forbid_cycles` is a rule kind. Python `from package import module` now links to the submodule's file. Per-call "dynamic callee" notes no longer mark every answer "partial".
- **New: `kortex report`** and the explorer's burger-menu **Create report** write a Markdown report of a project (overview, architecture graph as Mermaid and a table, areas, entry points and routes, most-connected symbols, external dependencies, docs, tests, index details); **Export to PDF** saves the current graph view with legend, details and lists (own PDF writer, no new dependency).
- **New: `kortex impact --also PROJECT`** asks the same question of other projects by name.
- **Search.** `query` returns `data.layers.best`: both layers fused so a word-and-meaning agreement ranks first; shown first in the table.
- **Honest wording.** Index-stale notice says what changed; `check` completeness ignores informational notes.

## 0.1.8 - Impact accuracy, explainable risk, faster loads

- Impact recall on a 12-symbol Athena battery rose from 44% to 95% of the files that truly use a symbol (a widely used decorator went from 4 of 39 files to 39 of 39). Two parser bugs: identifiers inside call arguments (`useClass: JwtAuthGuard`, `{ provide: X, useValue: Y }`) and inside decorators (`@UseGuards(JwtAuthGuard)`, `@TenantId()`) lost their REFERENCES; and an oversize answer trimmed the per-file list instead of the raw traversal. Parser version bumped, so `kortex index` re-parses once.
- `impact` now reports `affected_files` (direct/total/test/module per file), a `files` summary, `targets` (equally real declarations are merged), and an additive, explained risk: `risk_score` 0-100, `risk_factors` (reach, direct dependents, spread, tests, critical area, public surface, callers Kortex cannot see) and a new `critical` level. The "heuristic" label is gone from the output; the basis is shown instead.
- A name that matches several symbols no longer fails with AMBIGUOUS_SYMBOL: Kortex picks the production declaration with the most use, and says which others it passed over (`data.ambiguity`, shown as a note) so you can pick with `path:name`.
- Snapshots of 20,000+ items are stored as independent compressed parts written and read on all cores: loading the athena snapshot dropped from 0.75 s to 0.20 s, so each command is about 0.4 s faster. Older indexes still read; `kortex index` rewrites them.

## 0.1.7 - Search by meaning, explorer overhaul, one-line installers, large-repository fixes

- Search by meaning: Determined layer (identifier splitting, stemming, concept lexicon, doc comments, linked documents) plus Meaning layer from an embedded MiniLM-L6 model run in-process; `query` returns `data.layers`; `kortex index` builds the index; explorer groups results by layer. Explorer: group-area backgrounds and spread layout, entry-point highlighting on first load, double-click centres the item with its connections.
- Every command now prints readable tables (aligned columns, headers, terminal-width aware, colour on a terminal): status, query (with the Determined and Meaning layers), context, impact, trace, changes, graph, routes, docs, drift (repeats grouped), check, repos, doctor (a checks table), config, version, setup, init, watch. Symbols appear by name instead of id; errors carry hints; every subcommand and global option has help text; `check --rules-file`; `graph --format table`. A remembered passing integrity check makes `status` fast on huge indexes. Python imports of sibling modules (`from auth import x` inside `src/`) now resolve; re-run `kortex index` to pick it up (relationships are re-resolved from cached parse facts, so it is quick).
- Large repositories: graph traversals share one edge table per snapshot instead of rebuilding it per call, symbol lookup is a hash lookup, route discovery only parses files that import a supported framework, `changes`/`context`/`impact` no longer scan every edge (previously `routes` and `changes` timed out on a 3M-edge index); a response that exceeds its byte budget is shortened and flagged instead of failing; default request timeout 30 s with a 600 s ceiling (`--timeout-ms`); graph snapshots are stored compressed and new indexes return free pages to the filesystem (`kortex index --compact` rewrites older ones); `KORTEX_TRACE=1` prints step timings.
- `kortex index` shows live progress: version header, a phase-by-phase progress bar with counts (parse, resolve, save, word index, embeddings), plain phase lines when piped, a changed/added/deleted summary and a clear success line with totals.
- Explorer: relationships pop-out with explanations (replaces the top bar), camera button saving `kortex-<project>-YYMMDD-HHmm.png`, home button for the entry points (Esc always ends there), link-based groups each with their own calm green/purple colour, tooltips on every control, selected item's connections named half-faded, legend lists all supported languages; fixed the Up button showing when there was nothing to go up from.
- Explorer: Esc, an Up button and a radial-menu item go back up one level.
- Explorer: layer picker (code / documentation / external) with dotted links to named external packages (`/api/external`, `graph_external` projection); focus mode after opening a folder; sliding dots on the selected item's lines.
- One-line installers `install.sh` (macOS/Linux) and `install.ps1` (Windows) that download the matching GitHub Release archive, verify its SHA-256, install `kortex` and `kortex-viewer`, update PATH and run `kortex setup`; tag-triggered `release-public.yml` builds macOS (arm64, x86_64), Linux (x86_64, aarch64) and Windows (x86_64) archives with provenance attestation. Publishing needs the owner to set `KORTEX_PUBLIC_RELEASE_APPROVED=true` and push a `vX.Y.Z` tag.
- Explorer: graphs no longer scramble while loading (the layout settles off-screen, then nodes glide into place); icons are 30% smaller.
- Explorer: legend moved to a ? pop-out at the bottom right of the graph; relationship filters now highlight the items they apply to (halo) and fade the rest, using real edge counts including edges inside a file (`/api/activity`); new `idx_edges_kind` index makes that lookup fast.
- Explorer: search docked at the top of the right panel; results always show file names and clicking one flies to its node (adding it if needed) and expands path with copy button, type, size, modified time and connection counts (`info` block on `/api/node`); clearing the search resets the graph; clicking a line moves to the node at its other end; right-click radial menu with actions per item kind; tooltips fixed; Ctrl/Cmd +/−/0 interface zoom.

## 0.1.6 - Languages, documentation knowledge and drift

- Call resolution: new `external` (provably outside the repo, with its basis) and `dynamic` (untyped value) outcomes beside `unresolved` (nothing found); tsconfig `extends`/`paths` per directory and workspace-package imports; TypeScript/JavaScript typed receivers (constructor-injected services, `this`/`super`, `new` initialisers, inherited methods); JSX intrinsics are no longer references; the index report shows the CALLS split. On a large monorepo unresolved CALLS fell from 80,146 to 376 (0.4%). Parser version 11.

- `kortex view` opens the desktop app on a lazy, memory-lean `GraphView`: a precomputed per-file overview (written at publish; added once to older indexes) plus bounded indexed SQL, instead of loading the whole snapshot (athena: 16 MB resident vs 1.6 GB; open about 10 ms, interactions mostly under 20 ms). When the app is missing or cannot start, the same explorer opens in the browser from a loopback-only, token-protected local server. The installer now ships `kortex-viewer` beside `kortex`. The explorer has a 3D mode (cube button / `3`: spatial force layout, perspective, depth shading, rotate/pan/zoom/auto-spin), starts deep enough to show code structure, and shows code relationships by default with a **Docs links** toggle for documentation edges. Relationship filters are coloured toggle pills, the project name is in the window title bar, and the index summary, search, Projects, Reset and Fit live in an Explore tab of the right panel (Details is the other tab). Nodes use folder and file icons (language tags) and kind-specific glyph circles for symbols, with a legend; the explorer opens in 3D, repaints without flicker and has a status bar with zoom level and version; expanding a file in 3D no longer corrupts positions (NaN). A ☰ menu adds an interactive 14-step **Tutorial** on a built-in demo graph (highlighted regions, Previous/Next/End, your view restored on exit).

- Index Kotlin, Swift, Scala, Lua, Bash, Dart, Zig and SQL (declarations, imports, calls, inheritance, named type uses, table reads/writes and foreign keys) and JSON/YAML/TOML structure without storing values.
- Index documentation as data: Markdown, reStructuredText, AsciiDoc, plain text, HTML, DOCX/ODT/PPTX/XLSX/EPUB/RTF, PDF and legacy DOC through bounded in-process extraction with zip-bomb, page, size and encryption limits.
- Add `doc_section`, `doc_requirement` and `config_key` nodes and `DOCUMENTS`, `SPECIFIES`, `MENTIONS`, `LINKS_TO`, `CONFIGURES`, `SATISFIES` and `VERIFIES` edges with explicit evidence tiers.
- Add `docs` and `drift` over CLI, MCP and HTTP; report `documentation` in `context` and `affected_documents` in `impact` and `changes`.
- Behaviour changes: Markdown, text, JSON/YAML/TOML files (including `AGENTS.md`) are now indexed; Kortex's own `index-owner.json`, lockfiles and build-input text files are not. Parser version 8 invalidates cached facts.

## 0.1.5 - Agent integrations

- Add kortex setup, a native Pi extension, client-specific MCP configuration and portable stdio discovery.

## 0.1.4 - Desktop graph viewer

- Open local registered graphs in the Rust/Tauri desktop viewer with kortex view.

## 0.1.3 - Readable indexing

- Show project, languages, graph totals, parse reuse, verification, diagnostics and elapsed time. Keep --json stable.

## 0.1.2 - Index and dashboard foundations

- Integrate dashboard preflight, Go production/test separation, ASCII search fast paths and explicit SDK policy checks. Revalidate inventories before publishing.

## 0.1.1 - Godot indexing

- Index GDScript declarations, calls, signals, inheritance and resource loads. Link Godot text scenes, resources, project autoloads and explicit scene connections. Skip generated `.godot/` and `.import/` caches.

## 0.1.0 - Unreleased development

- Record the owner's closed-source/private policy: no public or third-party use grant, inherited proprietary notice, private frontend package, and unconditional public-packaging refusal with regression tests.
- Approve React + TypeScript + Cytoscape.js for the optional explorer; implementation remains under production acceptance testing.
- Establish the independent Rust workspace, pinned toolchain, native CLI and strict config.
- Add confined discovery, file hashing, real Tree-sitter Rust/Python/TS/JS/Go providers and conservative lexical/import call resolution.
- Add SQLite WAL generation persistence, FTS5 keyword search, cached facts, reader snapshot consistency and advisory writer locking.
- Add context, impact, trace, Git hunks, bounded graph exports and native debounce/reconciliation watch.
- Add actual rmcp SDK stdio tools/resources and executable SDK client tests.
- Add crash/rename/shadowing/confinement regression tests and development/release documentation.
- Raise aggregate resource ceilings 4x (2 GiB parsed/edge bytes) so large repositories index completely; store snapshots above 256 MiB in chunks below SQLite's value limit; serve `status` from recorded metadata with a deadline-bounded quick integrity check.
- `init`/`index`/`watch` no longer fail on repositories exceeding resource limits: files that do not fit are deterministically excluded (tests, examples, vendored and generated code first) and the index is reported as partial. `index --strict-limits` keeps the previous fail-closed behavior.

This is not a completed P0/P1 production build. See docs/PRODUCTION_READINESS.md and docs/IMPLEMENTATION_PLAN.md for semantic, configuration, security, platform and performance gates. The crew is implementing P1 languages, local hybrid retrieval, HTTP/explorer and route/architecture intelligence; active source is not acceptance evidence. P2 remains separately scoped. Public distribution is prohibited, not merely awaiting a release toggle.
