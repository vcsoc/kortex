"use strict";
// Burger menu and the guided tutorial. The tutorial never touches the real project: it swaps in a
// small built-in demo graph that answers the same protocol as the backend, walks through the
// features, and restores the user's view exactly when it ends.

// ================= burger menu =================
const menu = $("menu"), menuBtn = $("menuBtn");
function menuItems() {
  return [
    {label: "Tutorial", hint: "guided tour", run: () => startTutorial()},
    null,
    {label: "Projects…", hint: "", run: () => $("projects").click(), when: () => !!TAURI},
    {label: "Export to PDF", hint: "", tip: "Save a PDF of the view as it is drawn now: title page, the graph, a legend, the selected item and lists of the visible nodes and relationships (kortex-project-YYMMDD-HHmm.pdf in Downloads).", run: () => exportPdf()},
    {label: "Create report", hint: "", tip: "Write a Markdown report of the whole project: overview, architecture diagram, areas, entry points, riskiest symbols, dependencies, docs and tests (kortex-project-report-YYMMDD-HHmm.md in Downloads).", run: () => createReport(), when: () => !DEMO},
    null,
    {label: "Reload index", hint: "", run: () => REPO && load(REPO)},
    {label: "Reset view", hint: "", run: () => $("reset").click()},
    {label: "Fit to screen", hint: "", run: () => $("fit").click()},
    null,
    {label: mode3d ? "Switch to 2D" : "Switch to 3D", hint: "3", run: () => setMode3d(!mode3d)},
    {label: [...DOC_KINDS].some(k => enabled.has(k)) ? "Hide docs links" : "Show docs links", hint: "", run: () => $("docs").click()},
    null,
    {label: "Keyboard shortcuts", hint: "", run: () => showShortcuts()},
  ].filter(i => i === null || !i.when || i.when());
}
function openMenu() {
  menu.replaceChildren();
  for (const item of menuItems()) {
    if (item === null) { menu.append(document.createElement("hr")); continue; }
    const b = el("button"); b.setAttribute("role", "menuitem"); if (item.tip) b.dataset.tip = item.tip; b.append(el("span", item.label), el("kbd", item.hint));
    b.onclick = () => { closeMenu(); item.run(); }; menu.append(b);
  }
  menu.classList.remove("hidden"); menuBtn.setAttribute("aria-expanded", "true"); menu.querySelector("button")?.focus();
}
function closeMenu() { menu.classList.add("hidden"); menuBtn.setAttribute("aria-expanded", "false"); }
menuBtn.onclick = e => { e.stopPropagation(); menu.classList.contains("hidden") ? openMenu() : closeMenu(); };
document.addEventListener("click", e => { if (!menu.contains(e.target) && e.target !== menuBtn) closeMenu(); });
menu.addEventListener("keydown", e => {
  const items = [...menu.querySelectorAll("button")], i = items.indexOf(document.activeElement);
  if (e.key === "ArrowDown") { e.preventDefault(); items[(i + 1) % items.length].focus(); }
  else if (e.key === "ArrowUp") { e.preventDefault(); items[(i - 1 + items.length) % items.length].focus(); }
  else if (e.key === "Escape") { closeMenu(); menuBtn.focus(); }
});

// ================= demo graph (protocol-compatible, in memory) =================
const DEMO_KINDS = ["CALLS", "CONFIGURES", "DOCUMENTS", "IMPORTS", "MENTIONS", "REFERENCES", "SPECIFIES"];
// name, kind, signature, line, doc comment, source lines
const DEMO_FILES = {
  "src/api/orders.ts": {lang: "typescript", syms: [
    ["createOrder", "function", "export function createOrder(items: Item[]): Order", 12, "Creates an order for the signed-in user.", ["export function createOrder(items: Item[]): Order {", "  requireAuth();", "  const row = query(\"INSERT INTO orders ...\", items);", "  return toOrder(row);", "}"]],
    ["listOrders", "function", "export function listOrders(userId: string): Order[]", 30, "", ["export function listOrders(userId: string): Order[] {", "  return query(\"SELECT * FROM orders WHERE user_id = ?\", userId);", "}"]]]},
  "src/api/users.ts": {lang: "typescript", syms: [
    ["getUser", "function", "export function getUser(id: string): User", 8, "", ["export function getUser(id: string): User {", "  return query(\"SELECT * FROM users WHERE id = ?\", id)[0];", "}"]]]},
  "src/core/db.ts": {lang: "typescript", syms: [
    ["query", "function", "export function query(sql: string, ...args: unknown[]): Row[]", 20, "Runs a parameterised SQL statement.", ["export function query(sql: string, ...args: unknown[]): Row[] {", "  return connect().run(sql, args);", "}"]],
    ["connect", "function", "function connect(): Connection", 6, "", ["function connect(): Connection {", "  return pool.acquire();", "}"]]]},
  "src/core/auth.ts": {lang: "typescript", syms: [
    ["requireAuth", "function", "export function requireAuth(): void", 5, "Throws unless a user is signed in.", ["export function requireAuth(): void {", "  if (!getUser(session.id)) throw new Error('unauthorised');", "}"]]]},
  "src/ui/App.tsx": {lang: "typescript", syms: [
    ["App", "function", "export function App(): JSX.Element", 4, "", ["export function App() {", "  return <OrderList />;", "}"]]]},
  "src/ui/OrderList.tsx": {lang: "typescript", syms: [
    ["OrderList", "function", "export function OrderList(): JSX.Element", 9, "", ["export function OrderList() {", "  const orders = listOrders(currentUser.id);", "  return <ul>{orders.map(o => <li>{o.id}</li>)}</ul>;", "}"]]]},
  "tests/orders.test.ts": {lang: "typescript", syms: [
    ["test createOrder", "test", "test('createOrder stores an order')", 3, "", ["test('createOrder stores an order', () => {", "  expect(createOrder([item])).toBeDefined();", "});"]]]},
  "docs/ARCHITECTURE.md": {lang: "markdown", syms: [
    ["Architecture", "doc_section", "# Architecture", 1, "", ["# Architecture", "", "Orders are created by `createOrder`."]],
    ["Data flow", "doc_section", "## Data flow", 6, "", ["## Data flow", "", "Every query goes through `query`."]]]},
  "docs/REQUIREMENTS.md": {lang: "markdown", syms: [
    ["REQ-1 Orders require authentication", "doc_requirement", "REQ-1: creating an order MUST require authentication", 3, "", ["- **REQ-1**: Creating an order MUST require", "  authentication, see `requireAuth`."]]]},
  "README.md": {lang: "markdown", syms: [["Demo shop", "doc_section", "# Demo shop", 1, "", ["# Demo shop", "", "Entry point: the `App` component."]]]},
  "package.json": {lang: "json", syms: [["main", "config_key", "main", 2, "", ["{", "  \"main\": \"src/ui/App.tsx\"", "}"]]]},
};
// source symbol, target symbol, kind
const DEMO_EDGES = [
  ["createOrder", "requireAuth", "CALLS"], ["createOrder", "query", "CALLS"], ["listOrders", "query", "CALLS"],
  ["getUser", "query", "CALLS"], ["requireAuth", "getUser", "CALLS"], ["query", "connect", "CALLS"],
  ["OrderList", "listOrders", "CALLS"], ["App", "OrderList", "REFERENCES"], ["test createOrder", "createOrder", "CALLS"],
  ["Architecture", "createOrder", "DOCUMENTS"], ["Data flow", "query", "DOCUMENTS"],
  ["REQ-1 Orders require authentication", "requireAuth", "SPECIFIES"], ["Demo shop", "App", "MENTIONS"], ["main", "App", "CONFIGURES"],
];
// file imports that have no single symbol on either end
const DEMO_IMPORTS = [
  ["src/api/orders.ts", "src/core/db.ts"], ["src/api/orders.ts", "src/core/auth.ts"], ["src/api/users.ts", "src/core/db.ts"],
  ["src/core/auth.ts", "src/api/users.ts"], ["src/ui/OrderList.tsx", "src/api/orders.ts"], ["src/ui/App.tsx", "src/ui/OrderList.tsx"],
  ["tests/orders.test.ts", "src/api/orders.ts"],
];
const DEMO_MODEL = (() => {
  const files = Object.keys(DEMO_FILES), syms = new Map(), dirs = new Map([["", {path: "", subdirs: new Set(), files: []}]]);
  for (const f of files) {
    const parts = f.split("/"); let acc = "";
    for (const p of parts.slice(0, -1)) { const parent = acc; acc = acc ? acc + "/" + p : p; if (!dirs.has(acc)) dirs.set(acc, {path: acc, subdirs: new Set(), files: []}); dirs.get(parent).subdirs.add(acc); }
    dirs.get(acc).files.push(f);
    DEMO_FILES[f].syms.forEach(([name, kind, sig, line, doc, src]) => syms.set(name, {name, kind, sig, line, doc, src, file: f, lang: DEMO_FILES[f].lang}));
  }
  const kindIx = new Map(DEMO_KINDS.map((k, i) => [k, i]));
  const links = [...DEMO_EDGES.map(([a, b, k]) => ({a: syms.get(a).file, as: a, b: syms.get(b).file, bs: b, k})), ...DEMO_IMPORTS.map(([a, b]) => ({a, b, k: "IMPORTS"}))];
  const dirDeg = new Map(), fileDeg = new Map();
  for (const l of links) { for (const f of [l.a, l.b]) { fileDeg.set(f, (fileDeg.get(f) || 0) + 1); } }
  const inDirs = f => { const out = []; let p = f.split("/").slice(0, -1).join("/"); for (;;) { out.push(p); if (!p) break; p = p.split("/").slice(0, -1).join("/"); } return out; };
  for (const [f, d] of fileDeg) for (const dir of inDirs(f)) dirDeg.set(dir, (dirDeg.get(dir) || 0) + d);
  const symDeg = name => DEMO_EDGES.filter(e => e[0] === name || e[1] === name).length;
  const dirCount = d => { let n = 0, s = 0; for (const f of files) if (f === d.path || f.startsWith(d.path ? d.path + "/" : "")) { n++; s += DEMO_FILES[f].syms.length; } return [n, s]; };
  const dirNode = d => { const [n, s] = dirCount(d); const name = d.path.split("/").pop() || "/"; return {id: "d:" + d.path, t: "d", name, path: d.path, files: n, symbols: s, deg: dirDeg.get(d.path) || 0}; };
  const fileNode = f => ({id: "f:" + f, t: "f", name: f.split("/").pop(), path: f, lang: DEMO_FILES[f].lang, symbols: DEMO_FILES[f].syms.length, deg: fileDeg.get(f) || 0});
  const symNode = s => ({id: "s:demo:" + s.name, t: "s", name: s.name, qn: s.name, kind: s.kind, lang: s.lang, path: s.file, line: s.line, sig: s.sig, deg: symDeg(s.name)});
  const byId = id => { const t = id.slice(0, 2), r = id.slice(2); return t === "d:" ? ["d", dirs.get(r)] : t === "f:" ? ["f", DEMO_FILES[r] && r] : t === "s:" ? ["s", syms.get(r.replace(/^demo:/, ""))] : [null, null]; };
  return {files, syms, dirs, kindIx, links, dirNode, fileNode, symNode, byId, inDirs, symDeg};
})();

// Adds the file facts the real index reports (path, size, modified, connection counts) to a demo node answer.
async function demoApi(path, q, body) {
  const r = await demoApiRaw(path, q, body);
  if (path === "/api/node" && r && !r.info) {
    const p = r.path || (r.d && r.d.path) || q.id.replace(/^[dfs]:(demo:)?/, ""), sym = q.id.startsWith("s:");
    r.info = {path: p, absolute_path: "/home/you/demo-shop/" + p, kind: sym ? (r.kind || "function") : q.id.startsWith("d:") ? "folder" : "file", language: r.lang || "typescript", extension: "ts",
      size_bytes: 4812, modified_epoch: Math.floor(Date.now() / 1000) - 86400 * 3, line: sym ? r.line : null, qualified_name: sym ? (r.qn || r.name) : null, symbols: r.symbols,
      connections: {outgoing: r.outgoing || {}, incoming: r.incoming || {}, scope: "demo data"}};
  }
  return r;
}
async function demoApiRaw(path, q, body) {
  const D = DEMO_MODEL, meta = () => ({name: "demo-shop (tutorial)", generation: "demo0000", files: D.files.length, symbols: D.syms.size, relationships: D.links.length, edge_kinds: DEMO_KINDS, languages: {typescript: 7, markdown: 3, json: 1}});
  const start = () => { const r = D.dirs.get(""); return {nodes: [...[...r.subdirs].map(p => D.dirNode(D.dirs.get(p))), ...r.files.map(D.fileNode)], total: r.subdirs.size + r.files.length}; };
  const links = ids => {
    const vs = new Set(), vf = new Set(), vd = new Set();
    for (const id of ids) { const [t, v] = D.byId(id); if (t === "s" && v) vs.add(v.name); else if (t === "f" && v) vf.add(v); else if (t === "d" && v) vd.add(v.path); }
    const rep = (file, sym) => { if (sym && vs.has(sym)) return "s:demo:" + sym; if (vf.has(file)) return "f:" + file; for (const d of D.inDirs(file)) if (vd.has(d)) return "d:" + d; return null; };
    const agg = new Map();
    for (const l of D.links) { const a = rep(l.a, l.as), b = rep(l.b, l.bs); if (!a || !b || a === b) continue; const key = a + "\u0000" + b; const e = agg.get(key) || {a, b, n: 0, inferred: false, kinds: new Map()}; e.n++; e.kinds.set(D.kindIx.get(l.k), (e.kinds.get(D.kindIx.get(l.k)) || 0) + 1); agg.set(key, e); }
    return {edges: [...agg.values()].map(e => ({a: e.a, b: e.b, n: e.n, inferred: false, kinds: [...e.kinds]})), total: agg.size};
  };
  const [t, v] = q.id ? D.byId(q.id) : [null, null];
  switch (path) {
    case "/api/ping": return {ok: true, generation: "demo0000", current: "demo0000"};
    case "/api/meta": return meta();
    case "/api/start": return start();
    case "/api/open": { const s = start(); return {meta: meta(), start: s, links: links(s.nodes.map(n => n.id))}; }
    case "/api/children":
      if (t === "d") { const kids = [...v.subdirs].map(p => D.dirNode(D.dirs.get(p))).concat(v.files.map(D.fileNode)); return {shown: kids.length, total: kids.length, nodes: kids}; }
      if (t === "f") { const n = DEMO_FILES[v].syms.map(s => D.symNode(D.syms.get(s[0]))); return {shown: n.length, total: n.length, nodes: n}; }
      return {shown: 0, total: 0, nodes: []};
    case "/api/neighbors": {
      const w = new Map(), add = (node, n = 1, dir = "out") => { const e = w.get(node.id) || {node, n: 0, dir}; e.n += n; if (e.dir !== dir) e.dir = "both"; w.set(node.id, e); };
      if (t === "s") for (const [a, b] of DEMO_EDGES.map(e => [e[0], e[1]])) { if (a === v.name) add(D.symNode(D.syms.get(b)), 1, "out"); if (b === v.name) add(D.symNode(D.syms.get(a)), 1, "in"); }
      else if (t === "f") for (const l of D.links) { if (l.a === v && l.b !== v) add(D.fileNode(l.b)); if (l.b === v && l.a !== v) add(D.fileNode(l.a), 1, "in"); }
      else if (t === "d") { const inside = f => f === v.path || f.startsWith(v.path ? v.path + "/" : ""); const depth = v.path ? v.path.split("/").length : 0; const top = f => D.dirs.get(f.split("/").slice(0, depth + 1).slice(0, -1).join("/") || "") ; for (const l of D.links) { const ia = inside(l.a), ib = inside(l.b); if (ia === ib) continue; const other = ia ? l.b : l.a; const dp = other.split("/").slice(0, depth + 1)[depth]; const path = [...other.split("/").slice(0, depth), dp].filter(Boolean).join("/"); const dd = D.dirs.get(path); if (dd) add(D.dirNode(dd)); else add(D.fileNode(other)); } void top; }
      const nodes = [...w.values()].sort((x, y) => y.n - x.n).map(e => ({...e.node, weight: e.n, dir: e.dir}));
      return {nodes, total: nodes.length};
    }
    case "/api/search": {
      const s = (q.q || "").toLowerCase(), out = [];
      if (!s) return {nodes: []};
      for (const sy of D.syms.values()) if (sy.name.toLowerCase().includes(s) || sy.file.toLowerCase().includes(s)) out.push(D.symNode(sy));
      for (const f of D.files) if (f.toLowerCase().includes(s)) out.push(D.fileNode(f));
      return {nodes: out.slice(0, 40), total: out.length};
    }
    case "/api/locate": {
      const file = t === "s" ? v.file : t === "f" ? v : null, chain = [];
      const startDir = t === "d" ? v.path.split("/").slice(0, -1).join("/") : file.split("/").slice(0, -1).join("/");
      for (const d of [...D.inDirs(startDir + "/x")].reverse()) chain.push("d:" + d);
      if (t === "s") chain.push("f:" + file);
      return {open: chain};
    }
    case "/api/node": {
      if (t === "d") return D.dirNode(v);
      if (t === "f") return D.fileNode(v);
      if (t !== "s" || !v) throw new Error("unknown node");
      const out = {}, inn = {}, docs = [];
      for (const [a, b, k] of DEMO_EDGES) { if (a === v.name) out[k] = (out[k] || 0) + 1; if (b === v.name) { inn[k] = (inn[k] || 0) + 1; if (["DOCUMENTS", "SPECIFIES", "MENTIONS", "SATISFIES", "VERIFIES"].includes(k)) { const src = D.syms.get(a); docs.push({relationship: k, resolution: "exact", path: src.file, name: src.name, line: src.line}); } } }
      return {...D.symNode(v), outgoing: out, incoming: inn, doc_comment: v.doc || null, documented_by: docs, source: q.source === "1" ? {first: Math.max(1, v.line - 3), lines: v.src} : undefined};
    }
    case "/api/external": {
      const ids = (body && body.ids) || [], ck = META.edge_kinds.indexOf("CALLS"), out = {nodes: [], edges: []};
      for (const [id, label] of [["s:demo:createOrder", "package stripe"], ["f:src/api/orders.ts", "package express"]]) if (ids.includes(id) && ck >= 0) {
        const [group, name] = [label.split(" ")[0], label.split(" ")[1]]; if (!out.nodes.some(n => n.id === "x:" + label)) out.nodes.push({id: "x:" + label, t: "x", name, group, n: 3});
        out.edges.push({a: id, b: "x:" + label, n: 3, inferred: false, ext: true, kinds: [[ck, 3]]});
      }
      return out;
    }
    case "/api/links": return links((body && body.ids) || []);
    default: throw new Error("unknown endpoint");
  }
}

// ================= tutorial =================
const tour = {active: false, i: 0, token: 0, saved: null};
const $tour = $("tour"), $spot = $("tour-spot"), $card = $("tour-card");

function saveRealState() {
  tour.saved = {nodes, replaced, added, edges, sel, matches, cam: {...cam}, META, enabled: new Set(enabled), mode3d, rot: {...rot}, pivot: {...pivot}, spin, REPO,
    currentGeneration, title: projectTitle, meta: $("meta").textContent, note: $("note").textContent, detailFor, heat, search: $("q").value, banner: $("banner").style.display};
}
function setDemoScene() {
  DEMO_ACTIVE(true);
  nodes = new Map(); replaced = new Map(); added = new Map(); edges = []; sel = null; matches = new Set(); heat = 0; expandStack = []; updateUp(); entry.on = false; syncHome(); clearFocus(); detailFor = {id: null, d: null};
  mode3d = true; spin = false; $("mode3d").classList.add("on"); $("mode3d").setAttribute("aria-pressed", "true"); $("spin").classList.remove("hidden"); $("spin").classList.remove("on");
  rot = {yaw: 0.7, pitch: -0.38}; pivot = {x: 0, y: 0, z: 0}; cam = {x: 0, y: 0, k: 1}; $("q").value = "";
  META = {name: "demo-shop (tutorial)", generation: "demo0000", files: DEMO_MODEL.files.length, symbols: DEMO_MODEL.syms.size, relationships: DEMO_MODEL.links.length, edge_kinds: DEMO_KINDS};
  enabled = new Set(DEMO_KINDS.filter(k => !DOC_KINDS.has(k)));
  buildKindControls();
  setProjectTitle("demo-shop (tutorial)"); $("meta").textContent = DEMO_MODEL.files.length + " files · " + DEMO_MODEL.syms.size + " symbols · " + DEMO_MODEL.links.length + " relationships · demo data";
  $("banner").style.display = "none";
}
function DEMO_ACTIVE(on) { DEMO = on; }
async function demoReset() {
  setDemoScene();
  const first = await demoApi("/api/open", {});
  addNodes(first.start.nodes, null, null); clearTimeout(linkTimer); edges = first.links.edges; relax(); side(); note();
}
// Settle the force layout immediately (no animation) so every step starts from a stable picture.
function relax(n = 220) { for (const x of nodes.values()) x.wait = false; layoutAnim.on = false; layoutHeat = 0; for (let i = 0; i < n; i++) step(Math.max(0.05, 1 - i / n)); fit(); draw(); }
async function demoSettle() { clearTimeout(linkTimer); await refreshLinks(); relax(); }
function restoreRealState() {
  DEMO_ACTIVE(false);
  const s = tour.saved; tour.saved = null; if (!s) return;
  nodes = s.nodes; replaced = s.replaced; added = s.added; edges = s.edges; sel = s.sel; matches = s.matches; cam = s.cam; META = s.META; enabled = s.enabled;
  mode3d = s.mode3d; rot = s.rot; pivot = s.pivot; spin = s.spin; REPO = s.REPO; currentGeneration = s.currentGeneration; detailFor = s.detailFor; heat = 0;
  $("mode3d").classList.toggle("on", mode3d); $("mode3d").setAttribute("aria-pressed", String(mode3d)); $("spin").classList.toggle("hidden", !mode3d); $("spin").classList.toggle("on", spin);
  setProjectTitle(s.title); $("meta").textContent = s.meta; $("q").value = s.search; $("banner").style.display = s.banner;
  if (META) buildKindControls();
  draw(); side(); note();
  if (spin) requestAnimationFrame(spinLoop);
}

const STEPS = [
  {title: "Welcome to the Kortex graph explorer", target: null, text: "This tour uses a small demo project, so nothing here touches your real index. Kortex turns a codebase into a graph: folders, files and symbols are nodes, and their relationships (calls, imports, documentation links…) are the lines between them. Use Next and Previous to move through the steps, or End to leave at any time; your own view is restored exactly."},
  {title: "The menu", target: "#menuBtn", text: "The ☰ menu holds this tutorial, your list of projects, reloading the index, reset and fit, the 2D/3D switch, the docs-links toggle, Export to PDF (the current view as a document) and Create report (a Markdown report of the whole project, also available as kortex report) and a list of keyboard shortcuts. The same actions are also available as buttons in the top bar and in the Explore tab."},
  {title: "What you are looking at", target: "#meta", text: "The Explore tab of the right-hand panel summarises the loaded project (the project name is in the window title): how many files, symbols and relationships were indexed, and which generation of the index you are viewing. If the index changes while the app is open, a banner offers to reload it. Large projects are never loaded whole; only the parts you open are fetched, which keeps the app fast and light on memory."},
  {title: "The starting view", target: "#stage", text: "The graph starts at the top of the project. Folder icons are folders, file icons are files (tagged and coloured by language) and circles are symbols, each with a letter that says what it is (ƒ function, C class, I interface, E enum, ✓ test, § doc section…) and a colour per kind; the Legend in the Explore tab lists them all. The graph is drawn in 3D by default. Lines are relationships between whatever is visible; a line between two folders summarises every relationship between the things inside them. Drag the background to rotate, shift-drag to pan and scroll to zoom."},
  {title: "Open a folder", target: "#stage", text: "Double-click a folder to replace it with its contents; everything unrelated fades so you can see what it holds and what links to it (click empty space, Esc or “Show all” brings everything back). Here we have just opened src, which reveals its sub-folders, and the lines re-route to the new nodes. Double-click an opened group (or use Collapse in the side panel) to fold it back up.", enter: async () => { await expand("d:src"); await demoSettle(); }},
  {title: "Show a file's symbols", target: "#stage", text: "Open further and you reach files, then the functions and classes inside them. Here src/api/orders.ts was opened to show createOrder and listOrders. Only a screenful of nodes is loaded at a time, no matter how big the project is.", enter: async () => { await expand("d:src/api"); await demoSettle(); await expand("f:src/api/orders.ts"); await demoSettle(); }},
  {title: "Inspect a symbol", target: "#side", text: "Click any node to select it. The Details tab of the right-hand panel shows its kind and location, its signature, its doc comment, how many relationships go in and out, which documents and requirements refer to it, and a preview of the source. Selecting also dims everything unrelated so the neighbourhood stands out, and small dots slide along the selected item's lines in the direction of the relationship.", enter: async () => { await select("s:demo:createOrder"); await demoSettle(); }},
  {title: "Show neighbours", target: "#side", text: "Show neighbours brings in the symbols most strongly connected to the selected one: here, what createOrder calls (requireAuth, query) and who calls it (the test). This is how you follow a dependency chain outwards one step at a time.", enter: async () => { await showNeighbors("s:demo:createOrder"); await demoSettle(); await select("s:demo:createOrder"); }},
  {title: "Relationships", target: "#relBtn", text: "The relationships button in the bottom-left corner opens the list of every kind of line the graph can draw: calls, imports, inheritance, reads, writes, documentation links and so on. Each row explains itself; tick or untick a row to show or hide that kind. When you narrow the choice, the items that take part in the chosen relationships get a glowing ring and the rest fade. All, None and Default are shortcuts.", enter: async () => { setRelPop(true); }},
  {title: "Documentation links", target: "#docs", text: "Docs links switches on the links between documents and code: a documentation section describing a function, a requirement specifying it, a README mentioning a component, configuration pointing at a file. They are off by default because in many projects they outnumber the code relationships. Here they have been switched on, so the orange lines appear.", enter: async () => { await select("s:demo:createOrder"); setDocs(true); await demoSettle(); }},
  {title: "Search the whole graph", target: "#q", text: "The search box is docked at the top of the right-hand panel, so it is always there. It looks across every file, folder and symbol, including ones you have not opened yet. Every result shows its file name. Results are grouped into Determined (words, concepts, linked documents, each with a reason) and Meaning (an embedded language model, so “authentication” also finds login code). Clicking a result opens the folders on the way to it, flies the graph to the node and expands the result with its full path (with a copy button), type, size, last-modified time and its connection counts by type. Clearing the box puts the graph back to the full view. Here we searched for “order”.", enter: async () => { setDocs(true); sel = null; $("q").value = "order"; await runSearch(); draw(); }},
  {title: "Lines and the right-click menu", target: "#stage", text: "With a node selected, click any line leaving it to move to the node at the other end. Press Esc (or use Up one level) to go back up a level after opening something. Right-click any folder, file or symbol for a radial menu of actions that fit it: open, up one level, details, neighbours, focus, copy name or path, hide. Click anywhere else, or press Esc, to close it.", enter: async () => { await select("s:demo:createOrder"); await demoSettle(); const n = nodes.get("s:demo:createOrder"); if (n) { project(); openRadial("s:demo:createOrder", n.px, n.py); } }},
  {title: "Layers", target: "#layerBtn", text: "The layer button in the bottom-left corner of the graph slides up a list of three layers. Layer 1 is your code, Layer 2 is documentation (documents, requirements and their links to code) and Layer 3 is external: dotted lines to the packages, built-ins and test frameworks your code uses from outside the repository. Tick or untick a layer to show or hide it. The panel closes when you click the button again, click the graph or press Esc.", enter: async () => { setLayerPop(true); }},
  {title: "3D and 2D", target: "#mode3d", text: "The graph opens in a real three-dimensional layout with perspective and depth shading: drag to rotate, shift-drag or right-drag to pan, scroll to zoom, and use the rotate button beside the cube to auto-spin the scene. The cube button (or the 3 key) flips to a flat 2D layout and back; dense graphs often read more clearly in space, small ones in 2D.", enter: async () => { $("q").value = ""; matches = new Set(); sel = null; side(); setDocs(true); relax(); }},
  {title: "Fit and reset", target: "#fit", text: "In the Explore tab, Fit frames everything that is visible; Reset view throws away what you opened and returns to the starting view. In 3D, Fit also re-centres the rotation. Together with the menu, these are the controls you will use most.", enter: async () => { relax(); }},
  {title: "The status bar", target: "#statusbar", text: "The bar along the bottom shows the current zoom level on the left, the status of the last action (how many nodes and links are drawn) in the middle, and the Kortex version on the right. Zoom with the scroll wheel; Fit returns to a framing that shows everything."},
  {title: "That's the tour", target: null, text: "You can reopen this tutorial from the ☰ menu whenever you like. Press End to return to your project, exactly as you left it."},
];

async function runStep(i) {
  const token = ++tour.token; tour.i = i;
  await demoReset();
  for (let j = 0; j <= i; j++) { if (token !== tour.token) return; closeRadial(); setLayerPop(false); setRelPop(false); if (STEPS[j].enter) await STEPS[j].enter(); }
  if (token !== tour.token) return;
  const s = STEPS[i];
  $("tour-count").textContent = "Step " + (i + 1) + " of " + STEPS.length;
  $("tour-title").textContent = s.title; $("tour-text").textContent = s.text;
  $("tour-prev").disabled = i === 0; $("tour-next").disabled = i === STEPS.length - 1;
  { const el = s.target && document.querySelector(s.target); if (el && $("explore").contains(el)) showTab("explore"); else if (el && $("side").contains(el)) showTab("details"); }
  layoutTour(); $("tour-next").disabled ? $("tour-end").focus() : $("tour-next").focus();
  // Content that appears after the step starts (results, scrollbars) can shift the target a little: place the spotlight again once it has settled.
  for (const ms of [120, 400]) setTimeout(() => { if (tour.active && token === tour.token) layoutTour(); }, ms);
}
function layoutTour() {
  const s = STEPS[tour.i], target = s.target && document.querySelector(s.target), W = window.innerWidth, H = window.innerHeight, m = 14;
  const cw = $card.offsetWidth, ch = $card.offsetHeight, clamp = (v, lo, hi) => Math.max(lo, Math.min(hi, v));
  if (!target) {
    $spot.classList.add("none"); $spot.classList.remove("pulse"); $spot.style.left = $spot.style.top = "0px"; $spot.style.width = $spot.style.height = "0px";
    $card.style.left = Math.round((W - cw) / 2) + "px"; $card.style.top = Math.round((H - ch) / 2) + "px"; return;
  }
  const r = target.getBoundingClientRect(), pad = 6;
  $spot.classList.remove("none"); $spot.classList.add("pulse");
  $spot.style.left = (r.left - pad) + "px"; $spot.style.top = (r.top - pad) + "px"; $spot.style.width = (r.width + 2 * pad) + "px"; $spot.style.height = (r.height + 2 * pad) + "px";
  const spots = [
    {x: clamp(r.left, m, W - cw - m), y: r.bottom + pad + m},                    // below
    {x: clamp(r.left, m, W - cw - m), y: r.top - pad - m - ch},                  // above
    {x: r.right + pad + m, y: clamp(r.top, m, H - ch - m)},                      // right
    {x: r.left - pad - m - cw, y: clamp(r.top, m, H - ch - m)},                  // left
  ];
  const fits = p => p.x >= m && p.y >= m && p.x + cw <= W - m && p.y + ch <= H - m;
  const pos = spots.find(fits) || {x: clamp(r.left + 18, m, W - cw - m), y: clamp(r.top + 18, m, H - ch - m)}; // inside a very large target
  $card.style.left = Math.round(pos.x) + "px"; $card.style.top = Math.round(pos.y) + "px";
}
async function startTutorial() {
  if (tour.active) return;
    tour.active = true; saveRealState(); closeMenu();
  $("app").inert = true; $tour.classList.remove("hidden");
  await runStep(0);
}
function endTutorial() {
  if (!tour.active) return;
  tour.active = false; tour.token++; $tour.classList.add("hidden"); $("app").inert = false;
  restoreRealState(); $("menuBtn").focus();
}
$("tour-next").onclick = () => { if (tour.i < STEPS.length - 1) runStep(tour.i + 1); };
$("tour-prev").onclick = () => { if (tour.i > 0) runStep(tour.i - 1); };
$("tour-end").onclick = endTutorial;
window.addEventListener("keydown", e => {
  if (!tour.active) return;
  if (e.key === "Escape") { e.preventDefault(); e.stopImmediatePropagation(); endTutorial(); }
  else if (e.key === "ArrowRight") { e.preventDefault(); e.stopImmediatePropagation(); $("tour-next").click(); }
  else if (e.key === "ArrowLeft") { e.preventDefault(); e.stopImmediatePropagation(); $("tour-prev").click(); }
}, true);
window.addEventListener("resize", () => { if (tour.active) layoutTour(); });

// Shortcuts are shown in the side panel (non-blocking, works in every webview).
function showShortcuts() {
  showTab("details"); const panel = $("side"); panel.replaceChildren(el("h2", "Keyboard and mouse"));
  const rows = [["/", "focus search"], ["Esc", "clear selection, close menu or tutorial"], ["3", "toggle 2D / 3D"], ["Double-click", "open or collapse a node"], ["Drag", "pan (2D) or rotate (3D)"], ["Shift-drag / right-drag", "pan in 3D"], ["Scroll", "zoom"], ["← →", "step through the tutorial"]];
  const ul = el("ul"); for (const [k, v] of rows) ul.append(el("li", k + "  —  " + v)); panel.append(ul);
}
