# Language support 0.1.8

Programming languages and structured configuration use Tree-sitter grammars; Godot text resources and documentation use bounded in-process readers. Files are read as bounded UTF-8 text without executing repository code or installing dependencies. Syntax errors yield partial facts/diagnostics instead of parser crashes. AST depth and parse deadlines are bounded.

| Family | Extensions | Verified fixtures |
|---|---|---|
| GDScript | gd | Classes, functions, signals, member variables, direct calls, literal loads and named bases |
| Godot text | tscn, tres, project.godot | External resources, scene nodes, script connections and project autoloads |
| Rust | rs | Functions, structs/enums/traits/modules, use aliases, local and module-qualified calls, impl qualified names, syntax errors |
| Python | py, pyi | Functions/classes, imports/aliases/relative modules, nested lexical owners, local binding/import shadowing, calls, duplicate ambiguity |
| TypeScript/JavaScript | ts, tsx, js, jsx, mjs, cjs | Functions/classes/interfaces/type aliases, arrow-function declarations, relative named/namespace/default ESM imports, export visibility and parameter shadowing |
| Go | go | Functions/type specs/method declarations, packages/import aliases, go.mod imports, same-directory functions, direct calls |
| Java | java | Packages, imports, classes/interfaces/enums/records, methods, calls, inheritance |
| C# | cs | Namespaces, using directives, types, methods, properties, invocations, inheritance |
| C / C++ | c, h, cc, cpp, cxx, hpp, hh, hxx | Functions, structs/classes/enums, local `#include` chains, calls; preprocessing is never executed |
| Ruby | rb, rake, gemspec | Modules/classes/methods, `require_relative`, calls |
| PHP | php, phtml | Namespaces, `use`, classes/traits/functions, calls |
| Kotlin | kt, kts | Packages, imports/aliases, classes/interfaces/objects/enums, functions (object and companion members resolve through the type name), properties, delegation specifiers, calls |
| Swift | swift | Classes/structs/enums/protocols, extensions (members qualify under the extended type), functions, initializers, conformance, calls; same-module globals |
| Scala | scala, sc | Packages, imports with selectors/renames, classes/traits/objects/enums, `def`/`val`/`var`, `extends`/`with`, calls |
| Lua | lua | Functions (`M.run` qualifies as `M::run`), `require`/`dofile` imports resolved to repository files, local calls |
| Bash | sh, bash, zsh | Functions, variables, literal `source`/`.` and `./script` imports, calls to functions defined in sourced files |
| Dart | dart | Imports (relative and `package:` mapped to `lib/`), classes/mixins/enums/extensions, methods, constructors, `extends`/`implements`, calls, alias-qualified calls |
| Zig | zig | `@import` files, structs/enums/unions, functions, fields, calls, alias-qualified calls |
| SQL | sql | Tables, views, columns, indexes, functions; `READS` from FROM/JOIN, `WRITES` from INSERT/UPDATE/DELETE, foreign-key `REFERENCES` |
| JSON / YAML / TOML | json, yaml, yml, toml | Key structure as `config_key` symbols and path-like string values as `CONFIGURES` references. **Scalar values are never stored**, so credentials in configuration do not enter the graph. Lockfiles (`*-lock.json`, `*.lock`, `Cargo.lock`) and Kortex state are skipped |
| Markdown | md, markdown, mdx, mkd | Heading sections, normative requirements, code-span/path/link references (front matter ignored, fenced code ignored) |
| reStructuredText | rst | Adornment-derived heading levels, Sphinx role references, literal blocks ignored |
| AsciiDoc | adoc, asciidoc, asc | `=` headings, `link:`/`xref:` links, listing blocks ignored |
| Plain text | txt, text | Underlined and numbered headings (`2.3 Interfaces`), requirements. Build inputs (`requirements*.txt`, `CMakeLists.txt`, `robots.txt`) are skipped |
| HTML / XHTML | html, htm, xhtml | Converted to headings, lists, tables, links and code; script/style stripped |
| Office, OpenDocument, e-book, RTF, PDF | docx, docm, dotx, odt, ott, odp, ods, pptx, xlsx, epub, rtf, pdf, doc | Text extracted in-process (never by external converters). DOCX/ODT/PPTX headings, lists and links are kept, PDF pages become page-numbered sections. Legacy `.doc` is best-effort |

Index from the project root. If using a language allowlist, include both `gdscript` and `godot`. Godot links are static evidence, not engine evaluation. Simple one-line Godot 4 records and literal paths are supported; UID-only resources, binary assets, dynamic receivers, inherited scene overrides and computed paths require manual verification.

A .cjs extension selects the JavaScript grammar, not a promise of CommonJS resolution. Implemented relationships include declarations, imports, direct calls, identifier/property references and named type uses. Common locals/parameters, named fields/properties and Go struct/interface kinds are extracted with conservative lexical/type-value resolution. Exhaustive declaration/reference coverage, type propagation, inheritance/traits/interfaces/receivers, CommonJS, tsconfig aliases, Rust cfg/macros/glob/reexports, Python star/dynamic imports and richer package layouts are incomplete. Unsupported calls remain unresolved; dynamic receiver dispatch is not guessed from name matches. Inline module and framework semantics require additional fixtures. Test recognition currently uses test_ naming and Rust test attributes, not framework-complete discovery.

Go dependency resolution uses only locally indexed files under the declared go.mod module; it never fetches absent dependencies. ESM resolution is limited to confined relative paths. Rust external crates are not invented as local dependencies. Embedding retrieval remains unimplemented P1 scope.

Small original fixture assertions pass; broad labeled precision/recall, relevance ranking and real-world language coverage gates are not yet complete. Consult TEST_RESULTS.md rather than interpreting this table as compiler-grade support.

## Documentation and configuration knowledge

Documents are indexed as `doc_section` (heading hierarchy, page numbers for PDFs) and `doc_requirement` symbols. A requirement is a list item, table row or paragraph that begins with an identifier such as `REQ-12`/`FR-3`, or contains an uppercase `MUST`, `MUST NOT`, `SHALL`, `SHOULD` or `REQUIRED`. References are explicit evidence only: inline code, Markdown/AsciiDoc/RST links, repository paths (with optional `:line` or `#L10`), requirement identifiers, and—as weaker `MENTIONS`—snake_case, CamelCase, `a::b` and `name()` tokens in prose. Fenced code is not scanned. Nothing is fuzzy-matched.

Resolution only uses indexed files and symbols (see [GRAPH_SCHEMA.md](GRAPH_SCHEMA.md) for edge kinds and evidence tiers). Links to files that exist but have no grammar (for example `LICENSE`) are not reported as broken. Unresolved weak evidence (`MENTIONS`, extension-less path guesses, paths into build output such as `target/`, home-directory configuration paths) is dropped rather than reported.

Binary documents are converted to text during discovery with fixed limits (32 MiB input, 64 MiB uncompressed archive data, 2,000 archive entries, 2,000 PDF pages, 4 MiB text). Encrypted PDFs are refused and corrupt documents become per-file diagnostics. The content hash is of the extracted text. Known limits: DOCX headers/footers/footnotes and PPTX hyperlinks are not extracted; XLSX is capped at 10,000 rows by 256 columns per sheet; RTF assumes cp1252; scanned (image-only) PDFs contain no text.

## Call resolution and what stays undecided

See [GRAPH_SCHEMA.md](GRAPH_SCHEMA.md) for the outcomes. What Kortex still cannot decide without a type checker is reported as `dynamic`, not guessed: values whose type comes from inference (callback parameters like `route => route.fulfill()`, hook results such as `const qc = useQueryClient()`, destructured test fixtures, generic call results such as `module.get<Svc>(Svc)`), and calls through interfaces whose implementation is chosen at runtime. These need real type inference (an optional future TypeScript language-service pass would be the way to close them).

## Known grammar limits

Kotlin: the grammar mis-parses a one-line class body that follows a primary constructor (`class C(val x: Int) { fun f() {} }`); multi-line bodies parse correctly. Facts from the affected declaration are partial and flagged with a syntax diagnostic. SQL dialect-specific syntax, dynamic SQL, shell expansion and `PATH` lookup, Lua `require` results bound to local variables, Swift/Dart/Scala type inference and receiver typing are not evaluated; calls through such receivers remain unresolved rather than guessed. Only the new languages' declarations, imports, direct calls, inheritance and named type uses are modelled; value references and test discovery are not.
