# Graph and JSON schema v1.0 (development)

Symbols expose `symbol_id` (logical identity), `symbol_revision_id` (content revision), repo, kind, language, name/qualified name, relative path, signature, visibility, attributes, hash, optional doc comment and lexical owner. All public paths use `/`. Line/columns are 1-based UTF-8 byte coordinates, not UTF-16 editor offsets. Byte spans are zero-based half-open Tree-sitter offsets.

Repository IDs hash canonical local root with a domain tag. Symbol IDs hash delimited repo/language/path/kind/qualified-name/ordinal fields. Moving or renaming can change identity; continuity aliases are not yet implemented. Generation IDs are unique publication identifiers, not content hashes.

Implemented edge kinds: DECLARES, IMPORTS, CALLS, REFERENCES, USES_TYPE, INHERITS, IMPLEMENTS, READS, WRITES, EXPORTS, CONTAINS and DEPENDS_ON (derived), plus the documentation/configuration kinds below. Edges include source/optional target, source span, resolution, confidence, resolver version, evidence, and explicit candidate IDs. Ambiguous and unresolved edges have no guessed target. Traversal excludes unresolved/candidate edges; ambiguous counts are informational. Confidence is a heuristic and paths aggregate minimum edge confidence.

Responses from analysis services contain `schema_version`, `request_id`, `repo_id`, `generation_id`, `index_status`, `partial`, `truncated`, `warnings`, `data`, `page.next_cursor`, `timing_ms`. Repository listing/index commands have specialized envelopes. Errors use `{schema_version:"1.0",error:{code,message,exit_code}}`. MCP wraps these in text and structuredContent according to the SDK protocol.

Runtime MCP tool input schemas are returned by tools/list and `kortex_mcp::schema`. Output schemas currently constrain only the envelope; complete operation-specific stable output schemas remain a release gate. CLI/shared-Service query cursors remain numeric offsets, so reindexing between pages can change results. MCP query cursors pin repository/generation/query; registry cursors pin returned metadata and reject stale tokens. Graph exports are bounded; do not interpret absent truncated relationships as proof of no dependencies.

Storage schema version 1 lives in kortex-storage and includes schema_migrations, repositories, generations, files, nodes, edges, aliases (reserved), index_state and generation-filtered FTS5. Newer schema versions are refused rather than overwritten. Existing v1 indexes are disposable and rebuildable; configuration is separate and must not be deleted for recovery.

## Documentation and configuration graph (0.1.6)

Additional node kinds: `doc_section` (attributes `level`, `anchor`, `page`), `doc_requirement` (`requirement_id`, `normative` = `must`/`should`/`defined`, `text`), `config_key` (`value_kind` only; values are never stored), `table`, `view`, `column`, `index`. File nodes of documents carry `format`, `title` and `pages`.

| Edge | Direction | Meaning |
|---|---|---|
| DOCUMENTS | doc section → code/file | Inline code, path or link in prose names the target |
| SPECIFIES | doc requirement → code/file | The same evidence occurring inside a requirement |
| MENTIONS | doc section → code | Weaker prose-token evidence; only kept when it resolves to at most five symbols |
| LINKS_TO | doc → file/section | Relative link, with `#anchor` resolved to a section or `#L10` to the innermost symbol |
| CONFIGURES | config key → file | A path-like string value naming an indexed file; a directory resolves to its manifest or README |
| REFERENCES | doc → requirement | A requirement identifier written outside its definition |
| SATISFIES / VERIFIES | code/test → requirement | A requirement identifier in a doc comment or in the symbol/test name (word-bounded, `VERIFIES` when the symbol is a test) |

File-level `DOCUMENTS`, `LINKS_TO` and `CONFIGURES` edges are derived from section-level evidence so coarse graph views connect documents to files. SQL adds `READS` (FROM/JOIN), `WRITES` (INSERT/UPDATE/DELETE) and foreign-key `REFERENCES` between tables.

Evidence tiers use the existing resolution field: `exact` (path, anchor, requirement identifier or uniquely matching qualified name), `inferred` (a simple name matched exactly one symbol), `ambiguous` (candidates listed, at most 25), `unresolved` (kept for `DOCUMENTS`, `SPECIFIES`, `LINKS_TO` and `CONFIGURES` so drift can be reported). Documentation edges are not code dependencies: default `impact`, `trace` and architecture `check` traversals do not follow them. `docs`, `drift`, and the `documentation`/`affected_documents` fields of `context`, `impact` and `changes` report them explicitly; `graph` exports include them.
