# Graph explorer

`kortex view [path]` opens the indexed project in the **desktop app** (`kortex-viewer`, Tauri). It loads lazily from the SQLite index and never materialises the graph, so memory stays flat and every interaction is milliseconds on very large projects. Run `kortex index .` first. Indexes written before 0.1.6 get a small derived overview added once, automatically (about 5 s for a 85,000-symbol / 490,000-edge project; new indexes include it).

If the desktop app is not installed or cannot start (no WebKitGTK/WebView2, no display, SSH), `kortex view` says why and opens the same explorer in your browser instead, served from a loopback-only local server inside `kortex` (see below). `kortex view --browser` forces that mode, `--no-open` prints its URL without launching a browser, `--json` prints it as one JSON line, `--port N` fixes the port. `KORTEX_VIEWER=/path/to/kortex-viewer` selects a specific app build (an unset or missing path means none). The packaged installer installs `kortex-viewer` beside `kortex` when the archive contains it.

## How it stays small and fast

- **Overview projection.** Publishing an index also writes one row per file and one aggregated row per (file, file, relationship kind): a few thousand rows for a large project. Opening the explorer reads only that (about 10 ms for 2,200 files / 30,000 file relationships) and builds the folder tree in memory (a few MB).
- **Lazy loading.** The first screen starts at the top of the module tree and keeps opening the folder with the most *code* relationships until about 90 nodes are shown (140 at most for athena), so real code structure is visible immediately; the links between them are delivered with the page, so no round trip is needed. Double-click a folder to replace it with its contents; **Show symbols** on a file loads its declarations; **Show neighbours** on any node loads its strongest relationships (at most 60, with the total reported). Search covers every file, folder and symbol; choosing a result opens the folders on the way to it and selects it.
- **Aggregated links.** Relationships among whatever is visible are computed from the overview (folders/files) plus bounded indexed lookups (individually shown symbols, cached per symbol), then aggregated onto the visible representative of each endpoint, so a collapsed module shows its real dependencies. Toggle relationship kinds in the header.
- **Bounded SQL.** Symbol-level reads are index seeks with row limits (never a `GROUP BY` over a hub's whole fan-in); degree counts are capped at 500; search scans a compact column-only projection and the OS page cache is warmed for it in the background when a project opens. Details show signature, doc comment, relationship counts, documents and requirements that reference the symbol, and a hash-checked 60-line source preview.
- **Memory.** The viewer process holds the overview, one pinned read-only SQLite connection with a 16 MiB page cache and small per-symbol caches. Measured on a 2 GB index (2,219 files, 85,145 symbols, 491,351 relationships): about 16 MB resident when opened and 34 MB after heavy exploration, against 1.6 GB for loading the full snapshot.

## Layout

The window title bar shows the project (`Kortex / Graph explorer · athena`). The top bar holds the ☰ menu, the 3D and auto-rotate buttons and the Docs links toggle; the relationship pills sit in the row below. The right-hand panel has two tabs: **Details** (the selected node) and **Explore** (index summary, search box and results, Projects, Reset view and Fit). Selecting a node switches to Details; searching switches to Explore.

## Search, lines and the radial menu

- The search box is docked at the top of the right-hand panel on every tab. Each result shows its file name. Clicking a result opens the folders on the way, flies the graph to the node (it is always added to the graph if it was not drawn) and expands the result with its absolute path (copy button), type and language, size, last-modified time and connection counts by relationship type, incoming and outgoing. Clearing the box (or Esc) resets the graph to the full starting view and removes every highlight.
- With a node selected, clicking a line that leaves it moves the selection and the camera to the node at the other end. Hovering the line names the relationship and the target.
- Right-click a folder, file or symbol for a radial menu whose actions fit the item (open folder / show symbols, details, neighbours, hide added neighbours, focus, copy name / location / path, collapse parent, hide). Click anywhere else or press Esc to close it.

## Search by meaning, entry points, groups

- Search results are grouped: **Determined** (names, paths, word stems, concepts, doc comments and linked documents, each with a one-line reason) and **Meaning** (the embedded model, with a similarity percentage). Clicking either reveals the node in the graph.
- The first view keeps the main entry items bright (root files, first-level folders, top-level documents in documentation projects) with a gold halo and fades the rest; the *Show all* chip, a selection or a search ends it.
- Items from the same top-level folder share a soft coloured background, and the layout keeps them together and spaced apart. Switch it off with *Group areas* in the layer picker.
- Double-clicking an item opens it and centres it (or its contents) in the view with its nearest connected items around it.

## Relationships, screenshots, home

- The **relationships button** (bottom-left, above the layers button) opens the list of every kind of line (calls, imports, reads, writes, documents...). Each row explains itself (also as a tooltip); click a row to show or hide that kind; *All*, *None* and *Default* are shortcuts.
- The **camera button** in the toolbar saves a PNG of the graph exactly as drawn (`kortex-<project>-YYMMDD-HHmm.png`, spaces and symbols in the project name become `_`). The desktop app saves into your Downloads folder and never overwrites; the browser version downloads it.
- The **home button** (top-left of the graph) is lit while the main entry points are emphasised and dims as soon as you select something. Click it to return to the top level, framed, with the entry points highlighted. Pressing **Esc** repeatedly (or the Up button) always ends there.
- Every toolbar and pop-out control has a tooltip. Groups are detected from how items link to each other (folder paths when there are few links), each with its own soft colour from a calm green and purple palette; the legend lists every supported language and dims the ones not present.

## Going back up

**Esc**, the **Up one level** button (top-right of the graph, shown once something is open) and the **Up one level** item of the right-click menu each collapse the most recently opened folder or file back into its icon; if it sat inside another opened one you return to that level's focus. Esc first closes anything open (radial menu, legend, layers, tutorial, search text). With nothing left to close it clears a selection.

## Layers, focus and flow

- The **layer button** (bottom-left of the graph) slides up three layers: **1 Code**, **2 Documentation** and **3 External**. Untick a layer to hide it. External draws dotted lines to named outside things (packages, built-ins, test-framework globals) that your code reaches outside the repository, up to the 40 busiest. The panel closes on the button, a click anywhere else, or Esc.
- Opening a folder or file (double-click) **focuses** on it: only its contents and the items linked to them stay bright, and the camera frames them. Click empty space, press Esc or use the *Show all* chip to leave.
- With an item selected, one small dot slides slowly along each of its lines in the direction of the relationship (source to target); they stop with reduced-motion settings.

## Legend and relationship filters

- The **?** button in the bottom-right corner of the graph opens the legend (icons, letters, colours) in a temporary pop-out. It closes when you click the button again, click the graph or the panel, or press Esc.
- The relationship pills draw lines only for the chosen kinds. When the choice differs from the default, items that take part in a chosen relationship (folders: anything inside them) get a glowing ring in that kind's colour and the rest fade. The counts come from the real edges, including those inside a single file (most READS/WRITES), which have no line between two drawn items; the status bar says how many shown items take part. Indexes made before 0.1.6's `idx_edges_kind` index still work but the first lookup per kind is slower until reindexed.

## Zoom

In the desktop app **Ctrl/Cmd +**, **Ctrl/Cmd −** and **Ctrl/Cmd 0** zoom the whole interface (50–300%, remembered between launches; the status bar shows `Interface N%` when it is not 100%). This is separate from the graph's own zoom (scroll wheel, shown as `Zoom N%`). In a browser the browser's native zoom is used.

## Menu and tutorial

The ☰ button at the left of the top bar opens the application menu: **Tutorial**, Projects (desktop app), **Export to PDF**, **Create report**, Reload index, Reset view, Fit to screen, the 2D/3D switch, the docs-links toggle and a keyboard-shortcut list (arrow keys and Esc work inside the menu). **Tutorial** is a 14-step guided tour on a small built-in demo project (`demo-shop`: a few TypeScript files, documents, a requirement and a package manifest). It never touches your index: a demo graph answers the same protocol in memory, each step highlights the part of the window it explains (menu, header summary, canvas, side panel, relationship filters, docs toggle, search, 3D, fit/reset) and performs the action it describes (open a folder, show a file's symbols, select a symbol, show neighbours, turn on docs links, search, switch to 3D). Every step has **Previous**, **Next** and **End** buttons (also ←, → and Esc); the rest of the app is inert while the tour runs, and ending it restores your own graph, selection, filters, camera and 2D/3D mode exactly.

## Icons, colours and the status bar

Folders are folder icons (coloured by top-level area), files are file icons (coloured and tagged by language: `ts`, `py`, `rs`, `md`, `{}` for JSON…) and symbols are circles with a glyph that says what they are, in a colour per kind: ƒ function, m method, C class, S struct, E enum, I interface, T trait, t type alias, M module, # table, ✓ test, § doc section, R requirement, k config key. The **Legend** in the Explore tab lists every icon and colour. The graph opens in **3D** by default (the cube button or `3` switches to 2D). The status bar at the bottom shows the zoom level on the left, the last action in the middle and the Kortex version at the far right.

Rendering is flicker-free by construction: all drawing is coalesced into one animation frame, new nodes and links fade in, old and new link sets cross-fade, the camera eases when framing, the "loading" indicator only appears for slow calls and depth shading is smoothed. `crates/kortex-viewer/e2e/explorer.mjs` is a browser regression script for these properties (frame-by-frame paint checks, NaN guard, tutorial walk-through): `node crates/kortex-viewer/e2e/explorer.mjs <indexed-project>` with `CHROME` pointing at a Chrome/Chromium executable.

## 3D view and relationship filters

The cube button (or the `3` key) switches to a spatial 3D layout: the force simulation runs in three dimensions and the scene is drawn with perspective and depth shading (nearer is brighter and larger). Drag to rotate, shift-drag or right-drag to pan, scroll to zoom, and use the rotate button to auto-spin. Picking, search, expansion, details and filters work the same in 3D; toggling back flattens the layout to 2D.

Relationship kinds are coloured pills in their own row under the top bar: click a pill to switch that kind off (it dims and is struck through) or on again. Code relationships (calls, imports, references, type uses, reads, writes, inheritance) are shown by default; **Docs links** turns on documentation, requirement and configuration links (DOCUMENTS, SPECIFIES, MENTIONS, LINKS_TO, CONFIGURES, SATISFIES, VERIFIES). They are off by default because, between top-level folders, documentation links can outnumber code links many times over. Only **resolved** relationships are drawn. Kortex does not draw a connection it cannot prove (for example a call through a variable whose type is unknown); those appear as unresolved in `kortex graph`/`status` evidence, not in the picture, and the footer says "resolved only".

## Measured latency

Release build, Apple silicon, 2 GB athena index (single calls unless noted):

| Operation | Time |
|---|---|
| Open project (read overview, build tree) | 8–13 ms |
| First screen: metadata, starter nodes, their links | 0.2 ms after open |
| Open folder / list a file's symbols | 0.2–15 ms |
| Search (compact projection, cache warmed) | 16–18 ms |
| Symbol details with source preview | 0.5–5 ms |
| Neighbours of a symbol (typical / worst hub, cold) | 0.3–20 ms / up to about 100 ms |
| Links for 80 newly shown symbols / repeat | 54 ms / 2 ms |
| Desktop app: data ready on page (injected, no IPC) | no IPC round trip; page start to drawn first frame 53–67 ms |

The backend portion of the first view is about 10–13 ms. The remainder is WebKit's one-time canvas start-up (about 50 ms regardless of canvas size), so the window is created hidden, the first frame is drawn off-screen and the window is shown afterwards; it was on screen within 0.4 s of launching the process. `KORTEX_VIEWER_TIMING=1` makes the app print its own timings and any page errors to stderr. Extreme hubs (symbols with thousands of relationships) are the slowest interaction on a cold disk cache because their rows are scattered; typical symbols are well under 50 ms.

## Browser fallback

Same page, same protocol, no native toolkit. Security: loopback only; every request needs the per-session token in the URL; the Host header must be the loopback address and port (DNS-rebinding defence); a foreign `Origin` is refused; responses are `no-store`, `nosniff`, unframed; the page runs under a Content-Security-Policy that allows only its own scripts, styles and requests to the server; source-derived text is rendered with `textContent`, never as HTML. It stops when the tab is closed (no heartbeat for two minutes), after 15 minutes without the page being opened, or on Ctrl-C. The server only reads the index. Only open trusted local indexes.

## Building the desktop app

Native build with the Tauri 2 prerequisites (WebKitGTK 4.1 and GTK3 development packages on Linux, Xcode command-line tools on macOS, MSVC build tools and WebView2 on Windows); not cross-compiled:

```sh
cargo build --release --locked -p kortex-cli -p kortex-viewer
```

Keep both executables in the same directory. Windows and Linux native runtime validation of the app is still pending; the browser fallback is the cross-platform path. On Linux with WebKitWebDriver and a graphical session, `python crates/kortex-viewer/smoke.py target/release` exercises the real webview (it targets the previous interface and needs updating before it is used again).

## Export to PDF and Create report

Two entries in the ☰ menu (each has a tooltip):

- **Export to PDF** writes a PDF of the view as it is drawn now: a title block (project, date, index generation), the graph (a JPEG copy of the canvas, so exactly what you see), a legend of the node types and relationship colours present, the selected item's details and connections (when something is selected), then paginated lists of the visible nodes and relationships by name. The PDF is written by a small built-in generator (PDF 1.4, Helvetica/WinAnsi; characters outside Latin-1 print as `?`; lists are capped at 800 nodes and 1,000 relationships with a "... and N more" line). The desktop app saves `kortex-<project>-YYMMDD-HHmm.pdf` into Downloads (never overwriting) and shows the path in the status bar; the browser version downloads it.
- **Create report** saves `kortex-<project>-report-YYMMDD-HHmm.md`: a Markdown report of the whole project built from the index (overview and languages, a Mermaid architecture diagram plus the same data as a table, one section per major area, entry points and routes, most connected symbols, external dependencies, documentation, tests, index details). It uses SQL aggregates and the in-memory overview only, so it stays fast on very large indexes. The same text is served at `/api/report` and printed by [`kortex report`](CLI.md). Not available inside the tutorial demo.
