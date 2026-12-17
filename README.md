# Kortex

**Understand the code. Trace the connections. Change with confidence.**

Kortex is an independently implemented, local-first Rust code intelligence engine: a native CLI, embeddable workspace libraries, persistent SQLite knowledge graph and read-only MCP stdio server. Indexing requires no account, LLM, embedding service, package install or source execution.

## Development status

Version 0.1.6 is functional development software, **not a completed P0 production release**. The authoritative requirements are in [KORTEX_SPECIFICATION.md](KORTEX_SPECIFICATION.md). See [implementation and remaining gates](docs/IMPLEMENTATION_PLAN.md) and [executed tests](docs/TEST_RESULTS.md). No affiliation with GitNexus and no restricted implementation code copied.

Implemented and locally tested:

- Real Tree-sitter Rust, Python, TypeScript/JavaScript and Go parsers, source spans, lexical/import facts, richer declarations, conservative calls, identifier references and named type uses.
- SQLite WAL/FTS5 with atomic committed generations, advisory writer locks, read-only pinned readers and tested process-crash rollback.
- Exact/prefix/path/keyword search, cited context, bounded graph export, upstream/downstream impact, shortest dependency trace and Git hunk mapping.
- Cached-fact incremental updates and native file events with debounce/reconciliation for edits, atomic saves, renames and deletions.
- Ten MCP tools and three resources, generation-pinned MCP cursors and response budgets, verified with an actual rmcp SDK client.
- 97 passing local tests; measured line coverage of 90.92% overall and 92.30% for repository/storage sources.
- Strict TOML/environment policy, confined discovery, offline defaults, automated regression tests and gated release-preparation scripts.

Not complete: comprehensive references/type/trait/receiver inference, all language/module constructs, large-scale quality/performance gates, platform release validation and security/provenance approval. Desktop runtime validation currently covers Linux only. Unsupported behavior is not represented by synthetic success.

## Search by meaning

`kortex query "authentication"` finds `requireAuth`, `JwtAuthGuard` and the login code even though no name contains the word, and says why. Results come in two layers:

- **Determined** (no model): identifiers split into words (`requireAuth` is `require` + `auth`), stemming, a small reviewable concept lexicon (`authentication` ~ `auth`, `login`, `session`, `token`...), doc comments, and the headings of documents and requirements that describe a symbol. Every hit lists its reasons.
- **Meaning**: an embedding model, **MiniLM-L6 (Apache-2.0, about 45 MB) compiled into the `kortex` binary** and run on the CPU: no download, no network, no Python. Vectors only rank results; they never create graph edges, and only hashes of their source text are stored.

`kortex index` builds it (about 16 s for an 88,000-symbol project, then only changed symbols). The same two groups appear in `kortex query`, the MCP `query` tool (`data.layers`), the HTTP API and the explorer's search. `--no-meaning` skips it. The model loads (about 100 MB) only when a query needs it.

## Install (one line)

macOS and Linux:

```sh
curl -fsSL https://raw.githubusercontent.com/vcsoc/kortex/main/install.sh | sh
```

Windows (PowerShell):

```powershell
powershell -c "irm https://raw.githubusercontent.com/vcsoc/kortex/main/install.ps1 | iex"
```

The installer picks the build for your computer from the latest GitHub Release, verifies its SHA-256, installs `kortex` and the desktop explorer `kortex-viewer`, adds them to your PATH and registers Kortex with the AI coding tools it finds (`kortex setup`; existing settings are backed up). Run it again to upgrade. Options: `--version vX.Y.Z`, `--dir`, `--no-setup`, `--no-modify-path`, `--no-viewer`, `--uninstall` (Windows: environment variables, see the top of `install.ps1`). Read the script before piping it to a shell: it is short.

## Open your project

With both binaries installed, run these from your repository:

```sh
kortex index . --verify
kortex view
kortex setup --dry-run
kortex setup
```

See [native desktop build and navigation](docs/DESKTOP.md) and [agent setup and rollback](docs/HARNESSES.md). Use `--json` for automation.

## Build and use

Prerequisites: Rust 1.99.1, native C compiler/build tools, trusted Git on PATH. Dependencies may need network during the first build; indexing is offline.

```sh
cargo build --release --locked -p kortex-cli
./target/release/kortex --help
./target/release/kortex index /path/to/repository --verify --json
./target/release/kortex --repo /path/to/repository query check --json
./target/release/kortex --repo /path/to/repository context src/auth.py:check --json
./target/release/kortex --repo /path/to/repository impact src/auth.py:check --depth 3 --json
./target/release/kortex --repo /path/to/repository mcp
```

Windows binary: `target\release\kortex.exe`. Local Linux and macOS evidence is scoped to specific builds; Windows remains unverified. See [Getting started](docs/GETTING_STARTED.md), [CLI](docs/CLI.md), [MCP](docs/MCP.md), [configuration](docs/CONFIGURATION.md), [architecture](docs/ARCHITECTURE.md) and [language support](docs/LANGUAGE_SUPPORT.md).

## Verify

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --locked
python3 benches/smoke.py
python3 packaging/sbom.py
```

The benchmark is deliberately a small smoke workload, not proof of reference-scale performance. [Security](docs/SECURITY.md), [privacy](docs/PRIVACY.md), [recovery](docs/TROUBLESHOOTING.md) and [dependency provenance](docs/DEPENDENCIES.md) document current safeguards and outstanding acceptance gates.

## License and releases

Kortex is source-available under the [LICENSE](LICENSE) (see [LICENSE_PENDING.md](LICENSE_PENDING.md)). Releases are built by `.github/workflows/release-public.yml` and install with the one-line commands above once the owner has approved publication. Workspace crates are `publish = false` (nothing goes to crates.io). Third-party materials retain their own licenses.
