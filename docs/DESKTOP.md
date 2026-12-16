# Graph explorer

`kortex view [path]` opens the indexed graph in your browser. It works the same on Windows, macOS and Linux, needs no native toolkit, no installed companion binary, no Node build and no network: Kortex starts a small server bound to `127.0.0.1` and opens the default browser at a URL that contains a private session token. Run `kortex index .` first.

The whole graph is never sent to the browser. The page starts with a practical overview (the top-level modules, or the files of a small project) and loads everything else on demand from the in-memory index:

- double-click a folder to replace it with its subfolders and files; double-click an opened group to collapse it;
- **Show symbols** on a file loads its declarations; **Show neighbours** on any node loads its strongest callers/callees/imports/documentation links (the 60 most connected, with the total reported);
- search (`/`) covers every file, folder and symbol in the graph; choosing a result opens the folders on the way to it and selects it, so deep symbols are one step away;
- links between whatever is visible are recomputed from the full graph and aggregated onto the visible representative of each endpoint, so a collapsed module shows its real dependencies on the rest; toggle relationship kinds (calls, imports, documents, requirements…) in the header;
- the details panel shows signature, doc comment, incoming/outgoing relationship counts, documents and requirements that reference the symbol, and a hash-checked 60-line source preview.

Each request takes milliseconds after the index is loaded once (about 3 s and 1.6 GB for an 85,000-symbol, 490,000-edge project). `kortex view --no-open` prints the URL without launching a browser (for SSH port forwarding or another browser); `--json` prints it as one JSON line; `--port N` fixes the port. The server stops when the tab is closed (no heartbeat for two minutes), after 15 minutes without the page being opened, or on Ctrl-C.

Security: loopback only; every request needs the session token; the Host header must be the loopback address and port (DNS-rebinding defence); a cross-origin `Origin` is refused; responses are `no-store`, `nosniff`, unframed, and the page runs under a Content-Security-Policy that forbids any network access except to the server itself. Source-derived text is rendered with `textContent`, never as HTML. The server only reads the index. Only open trusted local indexes.

## Optional native desktop viewer

`kortex view --native` launches the separate Tauri viewer, `kortex-viewer`, from beside `kortex` or `PATH`. It is optional and is not part of the packaged installer; the browser explorer above replaces it everywhere. Build it only where the Tauri 2 prerequisites exist (WebKitGTK 4.1 and GTK3 development packages on Linux, Xcode command-line tools on macOS, MSVC build tools and WebView2 on Windows), natively rather than cross-compiled:

```sh
cargo build --release --locked -p kortex-cli -p kortex-viewer
```

The native viewer shows an initial page of 180 symbols and 900 edges and re-reads the project snapshot for each request, which is slow and memory intensive on large projects. Windows and macOS native runtime validation is still pending.

Native viewer behaviour: The initial atlas is a deterministic page of up to 180 symbols and 900 internal edges, not the entire dependency graph. Use a path prefix and Enter to narrow to a module. Press `/` to search across the project's index, click for a hash-checked source preview (60 lines, 500 characters per line, basic keyword and string highlighting), or double-click to focus across page boundaries. Drag nodes or the background, scroll to zoom, or use Fit. Filter edges by relationship. Impact walks upstream. To trace, select the caller, choose Trace from here, select a target and choose Trace to selection. Traversals use the selected hop limit. A missing path is not proof of independence.

The visible viewer checks registry generations every five seconds. Refresh after edits to reassess freshness; reindex or run `kortex watch .` separately to publish changes. The viewer reads the local snapshot; this can be memory intensive on large projects. WebGL draws links when available, with a Canvas fallback.

On Linux with WebKitWebDriver and a graphical session, run `python crates/kortex-viewer/smoke.py target/release` to exercise an isolated real index and the application webview. Windows and macOS still require native runtime validation.
