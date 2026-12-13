# Kortex desktop

Build with the workspace Rust toolchain and the Tauri 2 native prerequisites (WebKitGTK 4.1 and GTK3 development packages on Linux, Xcode command-line tools on macOS, MSVC build tools and WebView2 on Windows). Native build, not cross-compilation:

```sh
cargo build --release --locked -p kortex-cli -p kortex-viewer
```

Keep both executables in the same directory. `kortex view [path]` or `kortex --repo ID view` opens the selected registered project. Run `kortex index .` first. The CLI waits for the desktop window to close. The standalone viewer lists registered projects. No server, token, web build, external graph tool or downloaded frontend assets are required. The viewer can read all projects in the local registry. Only open trusted local indexes.

The initial atlas is a deterministic page of up to 180 symbols and 900 internal edges, not the entire dependency graph. Use a path prefix and Enter to narrow to a module. Press `/` to search across the project's index, click for a hash-checked source preview (60 lines, 500 characters per line, basic keyword and string highlighting), or double-click to focus across page boundaries. Drag nodes or the background, scroll to zoom, or use Fit. Filter edges by relationship. Impact walks upstream. To trace, select the caller, choose Trace from here, select a target and choose Trace to selection. Traversals use the selected hop limit. A missing path is not proof of independence.

The visible viewer checks registry generations every five seconds. Refresh after edits to reassess freshness; reindex or run `kortex watch .` separately to publish changes. The viewer reads the local snapshot; this can be memory intensive on large projects. WebGL draws links when available, with a Canvas fallback.

On Linux with WebKitWebDriver and a graphical session, run `python crates/kortex-viewer/smoke.py target/release` to exercise an isolated real index and the application webview. Windows and macOS still require native runtime validation.
