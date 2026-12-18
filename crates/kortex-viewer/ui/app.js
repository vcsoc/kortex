"use strict";
const KEY = new URLSearchParams(location.search).get("k") || "";
const TAURI = window.__TAURI__ && window.__TAURI__.core ? window.__TAURI__.core.invoke : null;
let REPO = null;
const $ = id => document.getElementById(id);
const PAL = ["#7fc8a9","#a78bfa","#8fb8de","#c4a7e7","#9fd8c0","#b8a9e8","#7dc4c4","#d2a8d9","#9ccf9c","#8aa6e0","#c9b6e4","#86c9a0"];
const hash = s => { let h = 2166136261; for (let i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 16777619); } return h >>> 0; };
const colorOf = s => PAL[hash(s || "") % PAL.length];
const EDGE_COL = {CALLS:"#6aa9ff",IMPORTS:"#7ddc8a",INHERITS:"#e07be0",IMPLEMENTS:"#c58bff",USES_TYPE:"#f2d45c",REFERENCES:"#8a94a8",READS:"#5fd6d6",WRITES:"#ff6a8b",DOCUMENTS:"#ff9f6a",SPECIFIES:"#ffb36a",MENTIONS:"#9a8a6a",LINKS_TO:"#d49a6a",CONFIGURES:"#b0c25a",SATISFIES:"#6ac2a0",VERIFIES:"#4ad66a",TESTS:"#4ad66a"};
// Logical groups: items sharing a path prefix. The prefix depth adapts so there are enough groups to be
// useful (about 6 to 16), and each group keeps its own calm colour for its folders and its soft background.
const GROUP_PAL = ["#6fcf97","#a78bfa","#5fb3b3","#e0a3e8","#93b8f5","#9ccf8a","#c084fc","#69c2a8","#818cf8","#d8a7f0","#86d9a5","#b4a0f5","#7dd3c0","#8fd6b2"];
let groupDepth = 1; const groupColors = new Map();
const groupPrefix = (d, depth) => { const p = (d.path || "").split("/").filter(Boolean); return p.slice(0, Math.min(depth, p.length)).join("/"); };
const groupColor = name => { if (!name) return "#8a94a8"; let c = groupColors.get(name); if (!c) { c = GROUP_PAL[groupColors.size % GROUP_PAL.length]; groupColors.set(name, c); } return c; };
// Groups are communities: items that are densely linked to each other (greedy modularity, "Louvain"),
// which is what makes a group practical to read. With too few links (documents, tiny projects) the
// folder path decides instead. A group keeps its name, and so its colour, while its members stay the same.
function regroup() {
  const live = [...nodes.entries()].filter(([, n]) => !n.ghost && n.d.t !== "x");
  const idx = new Map(live.map(([id], i) => [id, i])), N = live.length;
  const adj = Array.from({length: N}, () => new Map()); let m2 = 0;
  for (const e of edges) {
    if (e.ext) continue; const a = idx.get(e.a), b = idx.get(e.b); if (a === undefined || b === undefined || a === b) continue;
    const w = 1 + Math.log2(1 + e.n); adj[a].set(b, (adj[a].get(b) || 0) + w); adj[b].set(a, (adj[b].get(a) || 0) + w); m2 += 2 * w;
  }
  let comm = live.map((_, i) => i);
  if (m2 > 0) {
    const deg = adj.map(m => [...m.values()].reduce((t, w) => t + w, 0)), tot = deg.slice();
    for (let pass = 0; pass < 12; pass++) {
      let moved = false;
      for (let i = 0; i < N; i++) {
        const ci = comm[i], to = new Map(); for (const [j, w] of adj[i]) to.set(comm[j], (to.get(comm[j]) || 0) + w);
        tot[ci] -= deg[i]; let best = ci, bestGain = (to.get(ci) || 0) - tot[ci] * deg[i] / m2;
        for (const [c, w] of to) { const gain = w - tot[c] * deg[i] / m2; if (gain > bestGain + 1e-9 || (Math.abs(gain - bestGain) <= 1e-9 && c < best && c !== ci && gain > (to.get(ci) || 0) - tot[ci] * deg[i] / m2 - 1e-9)) { best = c; bestGain = gain; } }
        tot[best] += deg[i]; if (best !== ci) { comm[i] = best; moved = true; }
      }
      if (!moved) break;
    }
  }
  const members = new Map(); comm.forEach((c, i) => (members.get(c) || members.set(c, []).get(c)).push(i));
  let groups = [...members.values()].filter(m => m.length >= 2).sort((x, y) => y.length - x.length);
  if (groups.length < 3) { // too few links to tell: fall back to the folder each item lives under
    let depth = 1, best = -1;
    for (let k = 1; k <= 5; k++) {
      const c = new Map(); for (const [, n] of live) { const g = groupPrefix(n.d, k) || "."; c.set(g, (c.get(g) || []).concat([0])); }
      const multi = [...c.values()].filter(v => v.length >= 2), score = Math.min(multi.length, 12) * 10000 + multi.reduce((t, v) => t + v.length, 0);
      if (score > best) { best = score; depth = k; }
    }
    groupDepth = depth; const byPath = new Map(); live.forEach(([, n], i) => { const g = groupPrefix(n.d, depth) || "."; (byPath.get(g) || byPath.set(g, []).get(g)).push(i); });
    groups = [...byPath.values()].filter(m => m.length >= 2).sort((x, y) => y.length - x.length);
  }
  groups = groups.slice(0, 14); // the rest stay ungrouped rather than becoming a rainbow
  const used = new Set(), names = new Map();
  for (const m of groups) { // reuse the name most members already had
    const tally = new Map(); for (const i of m) { const g = live[i][1].grp; if (g && !used.has(g)) tally.set(g, (tally.get(g) || 0) + 1); }
    let name = null, top = 0; for (const [g, c] of tally) if (c > top) { top = c; name = g; }
    if (!name) name = "g" + (++groupSeq); used.add(name); names.set(m, name);
  }
  // Colours are handed out among the groups on screen, so no two of them share one while the palette lasts.
  const taken = new Set(); for (const name of names.values()) { let c = groupColors.get(name); if (!c || taken.has(c)) { c = GROUP_PAL.find(x => !taken.has(x)) || GROUP_PAL[taken.size % GROUP_PAL.length]; groupColors.set(name, c); } taken.add(c); }
  for (const n of nodes.values()) n.grp = n.d.t === "x" ? "external" : null;
  for (const [m, name] of names) for (const i of m) live[i][1].grp = name;
}
let groupSeq = 0;
const ecol = k => EDGE_COL[k] || "#8a94a8";
let detailFor = {id:null, d:null};
let DEMO = false; // tutorial mode: a built-in demo graph answers every request (see tour.js)
let META = null, nodes = new Map(), replaced = new Map(), added = new Map(), edges = [], sel = null, hover = null, matches = new Set();
let cam = {x:0,y:0,k:1}, enabled = new Set(), heat = 0, linkTimer = 0, busyCount = 0;
// 3D: a true spatial layout (z is part of the force simulation) viewed through a yaw/pitch camera.
let mode3d = true, spin = false, rot = {yaw:0.7, pitch:-0.38}, pivot = {x:0, y:0, z:0};
const DOC_KINDS = new Set(["DOCUMENTS","SPECIFIES","MENTIONS","LINKS_TO","CONFIGURES","SATISFIES","VERIFIES"]);
const pills = new Map();
// ---- node appearance: folders and files are icons, symbols are circles with a kind glyph ----
const ICON_D = {
  folder: "M3 6.5A2.5 2.5 0 0 1 5.5 4H10l2 2.5h6.5A2.5 2.5 0 0 1 21 9v8.5a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 17.5z",
  folderEdge: "M3 9.5h18",
  file: "M6.5 3H14l5 5v11.5A1.5 1.5 0 0 1 17.5 21h-11A1.5 1.5 0 0 1 5 19.5v-15A1.5 1.5 0 0 1 6.5 3z",
  fold: "M14 3v4a1 1 0 0 0 1 1h4",
};
const ICON = Object.fromEntries(Object.entries(ICON_D).map(([k, d]) => [k, new Path2D(d)]));
// glyph (drawn inside the circle), colour, display name
const KIND_STYLE = {
  function: {g: "ƒ", c: "#6aa9ff", n: "Function"}, method: {g: "m", c: "#5fd6d6", n: "Method"}, constructor: {g: "+", c: "#4fb3a0", n: "Constructor"},
  class: {g: "C", c: "#ff9f6a", n: "Class"}, struct: {g: "S", c: "#f2c14e", n: "Struct"}, enum: {g: "E", c: "#a68bff", n: "Enum"},
  interface: {g: "I", c: "#7ddc8a", n: "Interface"}, trait: {g: "T", c: "#b0c25a", n: "Trait"}, type_alias: {g: "t", c: "#e07be0", n: "Type alias"},
  module: {g: "M", c: "#8aa0c8", n: "Module"}, namespace: {g: "N", c: "#8aa0c8", n: "Namespace"}, table: {g: "#", c: "#e0b050", n: "Table"},
  view: {g: "v", c: "#d49a6a", n: "View"}, test: {g: "✓", c: "#4ad66a", n: "Test"}, route: {g: "→", c: "#ffb36a", n: "Route"},
  doc_section: {g: "§", c: "#c0c7d8", n: "Doc section"}, doc_requirement: {g: "R", c: "#ff6a8b", n: "Requirement"}, config_key: {g: "k", c: "#b0c25a", n: "Config key"},
};
const LANG_STYLE = {
  typescript: ["#4f8cff", "ts"], javascript: ["#f2d45c", "js"], python: ["#6aa0d8", "py"], rust: ["#e0915f", "rs"], go: ["#5fd6d6", "go"], java: ["#e76f51", "jv"],
  kotlin: ["#a68bff", "kt"], swift: ["#ff8a5c", "sw"], scala: ["#e0556b", "sc"], csharp: ["#7ddc8a", "c#"], c: ["#8aa0c8", "c"], cpp: ["#6a8fd0", "c+"],
  ruby: ["#d9486a", "rb"], php: ["#8a7fd0", "ph"], lua: ["#5b74e0", "lu"], bash: ["#7ddc8a", "sh"], dart: ["#4fc3d9", "da"], zig: ["#f2a93b", "zg"],
  sql: ["#e0b050", "sq"], json: ["#b0c25a", "{}"], yaml: ["#c58bff", "ym"], toml: ["#9a8a6a", "tm"], markdown: ["#c0c7d8", "md"], html: ["#ff9f6a", "<>"],
  rst: ["#c0c7d8", "rt"], asciidoc: ["#c0c7d8", "ad"], text: ["#8a94a8", "tx"], document: ["#d49a6a", "dc"], gdscript: ["#6ac2a0", "gd"], godot: ["#6ac2a0", "gt"],
};
const LANG_NAMES = {cpp: "C++", csharp: "C#", c: "C", java: "Java", javascript: "JavaScript", typescript: "TypeScript", python: "Python", rust: "Rust", go: "Go", kotlin: "Kotlin", swift: "Swift", scala: "Scala", ruby: "Ruby", php: "PHP", lua: "Lua", bash: "Shell", dart: "Dart", zig: "Zig", sql: "SQL", json: "JSON", yaml: "YAML", toml: "TOML", markdown: "Markdown", html: "HTML", rst: "reStructuredText", asciidoc: "AsciiDoc", text: "Plain text", document: "Office/PDF document", gdscript: "GDScript", godot: "Godot resource"};
function nodeStyle(d) {
  if (d.t === "x") return {color: "#b9a6ff", glyph: "↗"};
  if (d.t === "d") return {color: groupColor(groupPrefix(d, groupDepth))};
  if (d.t === "f") { const l = LANG_STYLE[d.lang]; return {color: l ? l[0] : colorOf(d.lang), tag: l ? l[1] : ""}; }
  const k = KIND_STYLE[d.kind]; return {color: k ? k.c : colorOf(d.kind), glyph: k ? k.g : "•"};
}
// All drawing goes through one coalesced requestAnimationFrame so a burst of changes paints once.
let drawQueued = false, depthSm = null, prevEdges = [], prevAt = -1e9, edgesAt = -1e9, lastZoom = "", camAnim = 0, busyTimer = 0;
function draw() { if (drawQueued) return; drawQueued = true; requestAnimationFrame(() => { drawQueued = false; paint(); }); }
let projectTitle = "";
// The project name lives in the window's title bar (native in the desktop app, the tab in a browser).
function setProjectTitle(name) {
  projectTitle = name; document.title = "Kortex / Graph explorer" + (name ? " · " + name : "");
  if (TAURI) TAURI("set_title", {title: document.title}).catch(() => {});
}
function showTab(name) {
  for (const [tab, pane] of [["details", "side"], ["explore", "explore"]]) {
    const on = tab === name; $("tab-" + tab).classList.toggle("on", on); $("tab-" + tab).setAttribute("aria-selected", String(on)); $(pane).classList.toggle("hidden", !on);
  }
}
$("tab-details").onclick = () => showTab("details");
$("tab-explore").onclick = () => showTab("explore");
const cv = $("c"), ctx = cv.getContext("2d");

// One protocol, two transports: Tauri IPC in the desktop app, same-origin fetch in the browser.
async function api(path, params, body) {
  if (DEMO) return demoApi(path, params || {}, body);
  busy(1);
  try {
    if (TAURI) {
      return await TAURI("api", {repo: REPO, method: body ? "POST" : "GET", path, query: params || {}, body: body ? JSON.stringify(body) : ""});
    }
    const u = new URL(path, location.origin); u.searchParams.set("k", KEY);
    for (const [k, v] of Object.entries(params || {})) u.searchParams.set(k, v);
    const r = await fetch(u, body ? {method:"POST", body:JSON.stringify(body)} : {});
    const j = await r.json(); if (!r.ok) throw new Error((j.error && j.error.message) || r.statusText); return j;
  } finally { busy(-1); }
}
function busy(d) {
  busyCount += d;
  if (busyCount > 0 && !busyTimer) busyTimer = setTimeout(() => { $("busy").style.display = "block"; }, 350); // never flashes for fast calls
  if (busyCount <= 0) { busyCount = 0; clearTimeout(busyTimer); busyTimer = 0; $("busy").style.display = "none"; }
}

function addNodes(list, near, parent) {
  let n = 0;
  for (const d of list) {
    if (nodes.has(d.id)) continue;
    const j = () => (Math.random() - 0.5) * 80;
    const base = near || {x:0, y:0, z:0};
    const ring = near ? 0 : 160 + 6 * list.length;
    const a = (hash(d.id) % 628) / 100, b = ((hash(d.id + "z") % 1000) / 1000 - 0.5) * 2;
    // In 3D, seed on a sphere so the layout starts spatial instead of flat.
    const flat = mode3d ? Math.sqrt(1 - b * b) : 1;
    nodes.set(d.id, {d, x:base.x + (near ? j() : Math.cos(a) * ring * flat), y:base.y + (near ? j() : Math.sin(a) * ring * flat), z:(base.z || 0) + (mode3d ? (near ? j() : b * ring) : 0), vx:0, vy:0, vz:0, parent:parent || null, kids:new Set(), wait:true, seedNear:!!near, grp:groupOf(d), r:radius(d), born:-1e9});
    if (parent && nodes.has(parent)) nodes.get(parent).kids.add(d.id);
    n++;
  }
  if (n) { layoutHeat = Math.max(layoutHeat, 150); scheduleLinks(); }
  return n;
}
// An item's area: its top-level folder (symbols and files share their file's), or "external".
const groupOf = d => d.t === "x" ? "external" : (groupPrefix(d, groupDepth) || null);
const NODE_SCALE = 0.7; // overall icon size
function radius(d) { return NODE_SCALE * (d.t === "d" ? 9 + Math.min(14, Math.sqrt(d.files || 1)) : d.t === "f" ? 8 + Math.min(7, Math.sqrt(d.deg || 0) * 0.8) : 7 + Math.min(8, Math.sqrt(d.deg || 0) * 0.7)); }
function removeNode(id) {
  const nd = nodes.get(id); if (!nd) return;
  for (const k of [...nd.kids]) removeNode(k);
  nodes.delete(id); if (sel === id) sel = null;
}
function scheduleLinks() { clearTimeout(linkTimer); linkTimer = setTimeout(refreshLinks, 120); }
async function refreshLinks() {
  let r; try { r = await api("/api/links", {}, {ids:[...nodes.keys()]}); } catch (e) { relayout(); throw e; }
  // Cross-fade old and new links instead of swapping them, so nothing pops.
  prevEdges = edges; prevAt = performance.now(); edges = r.edges.filter(e => nodes.has(e.a) && nodes.has(e.b)); await syncExternal(); edgesAt = prevAt; recomputeFocus(); relayout(); draw(); note(); if (filterActive()) refreshActivity();
}
// External layer: named outside things (packages, built-ins, test frameworks) with dotted links to them.
async function syncExternal() {
  if (!layers.external) { for (const id of [...nodes.keys()]) if (id.startsWith("x:")) nodes.delete(id); extCount = 0; return; }
  const ids = [...nodes.entries()].filter(([id, n]) => !n.ghost && !id.startsWith("x:")).map(([id]) => id);
  let r; try { r = await api("/api/external", {}, {ids}); } catch (e) { flash(String(e.message || e)); return; }
  const keep = new Set(r.nodes.map(n => n.id));
  for (const id of [...nodes.keys()]) if (id.startsWith("x:") && !keep.has(id)) nodes.delete(id);
  const fresh = r.nodes.filter(n => !nodes.has(n.id));
  if (fresh.length) { const anchor = r.edges.length ? nodes.get(r.edges[0].a) : null; addNodes(fresh, anchor ? {x: anchor.x, y: anchor.y, z: anchor.z || 0} : null, null); }
  extCount = r.nodes.length;
  edges = edges.concat(r.edges.filter(e => nodes.has(e.a) && nodes.has(e.b)));
  syncLayerUI();
}
let extCount = 0;
function note() { const shown = edges.filter(e => enabledKinds(e).length).length; $("note").textContent = nodes.size + " nodes · " + shown + " links drawn (resolved only) of " + META.files + " files / " + META.symbols + " symbols" + (act.on ? " · " + act.total + " of " + nodes.size + " shown items take part in the chosen relationships (many are inside a file, so they have no line)" : ""); }

async function expand(id) {
  const nd = nodes.get(id); if (!nd) return;
  if (nd.d.t === "s") return showNeighbors(id);
  const r = await api("/api/children", {id});
  if (!r.nodes.length) { flash(id + " has nothing to expand"); return; }
  replaced.set(id, {d:nd.d, parent:nd.parent});
  const at = {x:nd.x, y:nd.y, z:nd.z || 0}, parent = nd.parent;
  nodes.delete(id); if (parent && nodes.has(parent)) nodes.get(parent).kids.delete(id);
  addNodes(r.nodes, at, id);
  // Children hang from a ghost entry so collapse can find them.
  const ghost = {d:nd.d, x:at.x, y:at.y, z:at.z, vx:0, vy:0, vz:0, parent, kids:new Set(r.nodes.map(c => c.id)), r:0, ghost:true};
  nodes.set(id, ghost); ghost.hidden = true; expandStack.push(id); updateUp();
  if (r.total > r.shown) flash(r.shown + " of " + r.total + " shown — use search to reach the rest");
  if (sel === id) sel = null; side();
  setFocus(id, r.nodes.map(c => c.id));
}
function collapse(id) {
  clearFocus(); expandStack = expandStack.filter(x => x !== id);
  const g = nodes.get(id); if (!g || !g.ghost) return;
  let x = 0, y = 0, z = 0, n = 0;
  for (const k of [...g.kids]) { const c = nodes.get(k); if (c) { x += c.x; y += c.y; z += c.z || 0; n++; } removeNode(k); }
  const info = replaced.get(id); replaced.delete(id); nodes.delete(id);
  const nd = {d:info.d, x:n ? x / n : g.x, y:n ? y / n : g.y, z:n ? z / n : g.z || 0, vx:0, vy:0, vz:0, parent:info.parent, kids:new Set(), r:radius(info.d)};
  nodes.set(id, nd); if (info.parent && nodes.has(info.parent)) nodes.get(info.parent).kids.add(id);
  layoutHeat = Math.max(layoutHeat, 80); scheduleLinks(); select(id); updateUp();
}
async function showNeighbors(id) {
  const nd = nodes.get(id); if (!nd) return;
  const r = await api("/api/neighbors", {id});
  const fresh = r.nodes.filter(n => !nodes.has(n.id)), list = [];
  addNodes(fresh, {x:nd.x, y:nd.y, z:nd.z || 0}, null); for (const n of fresh) list.push(n.id);
  added.set(id, (added.get(id) || []).concat(list)); if (list.length) { expandStack.push("n:" + id); updateUp(); }
  setFocus(id, [id]);
  flash(r.nodes.length + " neighbours" + (r.total > r.nodes.length ? " of " + r.total + " (strongest shown)" : "") + ", " + fresh.length + " new");
  side();
}
function hideNeighbors(id) { for (const k of added.get(id) || []) { const n = nodes.get(k); if (n && !n.kids.size) nodes.delete(k); } added.delete(id); scheduleLinks(); side(); }
function flash(t) { $("note").textContent = t; setTimeout(note, 4000); }

async function reveal(id, data) {
  // Open every folder/file on the way down, then make sure the node itself exists, then fly to it.
  const r = await api("/api/locate", {id});
  for (const open of r.open) { const o = nodes.get(open); if (o && !o.ghost) await expand(open); }
  let nd = nodes.get(id);
  if (!nd || nd.ghost) {
    if (nd && nd.ghost) { await selectKeep(id); glideTo(id); return true; }
    // The parent list was capped (or the path is outside what is drawn): add the node next to its nearest drawn ancestor.
    const anchor = (data && nodes.get("f:" + data.path)) || [...r.open].reverse().map(o => nodes.get(o)).find(Boolean) || null;
    const info = data || (await api("/api/node", {id})).node;
    if (info) addNodes([info], anchor && !anchor.ghost ? anchor : null, null);
    nd = nodes.get(id);
  }
  if (!nd) { flash("Could not place " + id + " in the graph"); return false; }
  matches.add(id); await selectKeep(id); glideTo(id, 0.7); return true;
}
const selectKeep = id => select(id, true);
let glideId = null;
function glideTo(id, minK) {
  const t0 = performance.now(); glideId = id; if (minK && cam.k < minK) cam.k = minK;
  const f = () => {
    if (glideId !== id) return; const n = nodes.get(id); if (!n) { glideId = null; return; }
    project(); const r = cv.getBoundingClientRect(), dx = n.px - r.width / 2, dy = n.py - r.height / 2;
    cam.x -= dx * 0.22; cam.y -= dy * 0.22; draw();
    if ((Math.abs(dx) > 1 || Math.abs(dy) > 1 || layoutAnim.on || layoutHeat > 0) && performance.now() - t0 < 2500) requestAnimationFrame(f); else glideId = null;
  };
  requestAnimationFrame(f);
}
function center(id) { glideTo(id); }

// ---- layout (2D or 3D force simulation) ----
function step(alpha) {
  const Z = mode3d, list = [...nodes.values()].filter(n => !n.ghost), cell = 160, grid = new Map();
  const key = (x, y, z) => x + "," + y + "," + z;
  list.forEach((a, i) => { const k = key(Math.floor(a.x / cell), Math.floor(a.y / cell), Z ? Math.floor(a.z / cell) : 0); (grid.get(k) || grid.set(k, []).get(k)).push(i); });
  list.forEach((a, i) => {
    const gx = Math.floor(a.x / cell), gy = Math.floor(a.y / cell), gz = Z ? Math.floor(a.z / cell) : 0;
    for (let dx = -1; dx <= 1; dx++) for (let dy = -1; dy <= 1; dy++) for (let dz = Z ? -1 : 0; dz <= (Z ? 1 : 0); dz++) {
      const c = grid.get(key(gx + dx, gy + dy, gz + dz)); if (!c) continue;
      for (const j of c) {
        if (j <= i) continue;
        const b = list[j]; let rx = a.x - b.x, ry = a.y - b.y, rz = Z ? a.z - b.z : 0; const d2 = rx * rx + ry * ry + rz * rz + 0.01;
        if (d2 > cell * cell * 4) continue;
        const f = (3600 * alpha) / d2; rx *= f; ry *= f; rz *= f; a.vx += rx; a.vy += ry; a.vz += rz; b.vx -= rx; b.vy -= ry; b.vz -= rz;
      }
    }
  });
  for (const e of edges) {
    const a = nodes.get(e.a), b = nodes.get(e.b); if (!a || !b || a.ghost || b.ghost) continue;
    const rx = b.x - a.x, ry = b.y - a.y, rz = Z ? b.z - a.z : 0, d = Math.sqrt(rx * rx + ry * ry + rz * rz) + 0.01, f = (d - 150) * 0.011 * alpha * Math.min(3, 1 + Math.log2(e.n));
    a.vx += rx / d * f; a.vy += ry / d * f; a.vz += rz / d * f; b.vx -= rx / d * f; b.vy -= ry / d * f; b.vz -= rz / d * f;
  }
  // Keep related things together: members of an area are drawn towards their area's centre, and
  // areas push each other apart so the soft group backgrounds stay distinct.
  const groups = new Map();
  for (const a of list) { if (!a.grp) continue; let g = groups.get(a.grp); if (!g) groups.set(a.grp, g = {x: 0, y: 0, z: 0, n: 0, m: []}); g.x += a.x; g.y += a.y; g.z += a.z || 0; g.n++; g.m.push(a); }
  const gs = [...groups.values()].filter(g => g.n > 1);
  for (const g of gs) { g.x /= g.n; g.y /= g.n; g.z /= g.n; for (const a of g.m) { a.vx += (g.x - a.x) * 0.012 * alpha; a.vy += (g.y - a.y) * 0.012 * alpha; if (Z) a.vz += (g.z - a.z) * 0.012 * alpha; } }
  for (let i = 0; i < gs.length; i++) for (let j = i + 1; j < gs.length; j++) {
    const p = gs[i], q = gs[j]; let rx = p.x - q.x, ry = p.y - q.y, rz = Z ? p.z - q.z : 0; const d2 = rx * rx + ry * ry + rz * rz + 400, reach = 120 + 14 * (Math.sqrt(p.n) + Math.sqrt(q.n));
    if (d2 > reach * reach * 4) continue;
    const f = (26000 * alpha) / d2, d = Math.sqrt(d2); rx = rx / d * f; ry = ry / d * f; rz = rz / d * f;
    for (const a of p.m) { a.vx += rx / Math.sqrt(p.n); a.vy += ry / Math.sqrt(p.n); a.vz += rz / Math.sqrt(p.n); }
    for (const a of q.m) { a.vx -= rx / Math.sqrt(q.n); a.vy -= ry / Math.sqrt(q.n); a.vz -= rz / Math.sqrt(q.n); }
  }
  const clamp = v => Math.max(-30, Math.min(30, v));
  for (const a of list) {
    a.vx -= a.x * 0.0015 * alpha; a.vy -= a.y * 0.0015 * alpha; a.vz -= a.z * 0.0015 * alpha;
    a.x += clamp(a.vx); a.y += clamp(a.vy); a.z = Z ? a.z + clamp(a.vz) : 0;
    a.vx *= 0.6; a.vy *= 0.6; a.vz = Z ? a.vz * 0.6 : 0;
    // A single bad value must never spread through the springs: reset it.
    if (!Number.isFinite(a.x + a.y + a.z + a.vx + a.vy + a.vz)) { a.x = a.y = a.z = a.vx = a.vy = a.vz = 0; }
  }
}
// Layout never plays out on screen. New or moved nodes are settled off-screen with the links known
// (so there is one layout, not a scramble followed by a second one), then every node glides from
// where it was to where it ends up, with new nodes growing out of their parent (or the centre).
let layoutHeat = 0, fitAfterLayout = false;
const layoutAnim = {t0: 0, dur: 650, on: false};
const REDUCED_MOTION = window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
const easeOut = t => 1 - Math.pow(1 - t, 3);
function relayout(opts) {
  opts = opts || {}; regroup();
  const live = [...nodes.values()].filter(n => !n.ghost), now = performance.now();
  if (!live.length) { layoutHeat = 0; return; }
  const pending = live.some(n => n.wait);
  if (layoutHeat <= 0 && !pending && !opts.heat) return;
  const from = new Map();
  for (const n of live) {
    const o = opts.from && opts.from.get(n);
    if (o) from.set(n, o);
    else if (n.wait && !n.seedNear) from.set(n, {x: n.x * 0.08, y: n.y * 0.08, z: (n.z || 0) * 0.08}); // grow out of the centre
    else from.set(n, {x: n.x, y: n.y, z: n.z || 0});
  }
  // Where an animation is already running, continue from where each node currently is.
  if (layoutAnim.on) { const e = animE(now); for (const n of live) if (!n.wait && n.fx !== undefined && !opts.from) from.set(n, {x: n.fx + (n.x - n.fx) * e, y: n.fy + (n.y - n.fy) * e, z: n.fz + (n.z - n.fz) * e}); }
  let heat = Math.max(layoutHeat, opts.heat || 0), t0 = performance.now(), budget = opts.budget || 140;
  const total = heat;
  while (heat > 0 && performance.now() - t0 < budget) { step(Math.max(0.05, Math.min(1, heat / 150))); heat--; }
  layoutHeat = 0; void total;
  for (const n of live) { const f = from.get(n); n.fx = f.x; n.fy = f.y; n.fz = f.z; n.vx = n.vy = n.vz = 0; if (n.wait) { n.wait = false; n.born = now; } }
  layoutAnim.t0 = now; layoutAnim.on = true;
  if (focus.on && focus.fit && focus.set.size) { fitAfterLayout = false; focusFit(); }
  else if (fitAfterLayout || opts.fit) { fitAfterLayout = false; fit(opts.snap ? undefined : true); }
  draw();
}
const animE = now => Math.min(1, (now - layoutAnim.t0) / layoutAnim.dur) === 1 ? 1 : easeOut(Math.min(1, (now - layoutAnim.t0) / layoutAnim.dur));
function resize() { const r = cv.getBoundingClientRect(), dpr = window.devicePixelRatio || 1; cv.width = Math.max(1, r.width * dpr); cv.height = Math.max(1, r.height * dpr); ctx.setTransform(dpr, 0, 0, dpr, 0, 0); paint(); /* resizing clears the canvas: repaint in the same task */ }
function fitTarget(only, centre) {
  const list = [...nodes.entries()].filter(([id, n]) => !n.ghost && !n.wait && !hiddenNode(n) && (!only || only.has(id))).map(([, n]) => n);
  if (!list.length) return null;
  const r = cv.getBoundingClientRect();
  // When asked to centre on some items, they sit in the middle of the view and the zoom is chosen so that
  // everything in `only` is visible around them.
  const mid = centre && centre.size ? [...nodes.entries()].filter(([id, n]) => centre.has(id) && !n.ghost).map(([, n]) => n) : [];
  if (mode3d) {
    const base = mid.length ? mid : list; let cx = 0, cy = 0, cz = 0; for (const a of base) { cx += a.x; cy += a.y; cz += a.z; }
    const p = {x:cx / base.length, y:cy / base.length, z:cz / base.length};
    // A few far-away stragglers must not shrink everything else: frame the nearest 92% when there are many.
    const dist = list.map(a => Math.hypot(a.x - p.x, a.y - p.y, a.z - p.z)).sort((u, v) => u - v);
    const R = Math.max(1, list.length > 30 && !mid.length ? dist[Math.ceil(dist.length * 0.92) - 1] : dist[dist.length - 1]);
    return {k:Math.min(Math.min(r.width, r.height) * (mid.length ? 0.36 : 0.42) / R, 3), x:0, y:0, pivot:p};
  }
  const base = mid.length ? mid : list; let mx = 0, my = 0; for (const a of base) { mx += a.x; my += a.y; } mx /= base.length; my /= base.length;
  if (mid.length) {
    let w = 1, h = 1; for (const a of list) { w = Math.max(w, Math.abs(a.x - mx)); h = Math.max(h, Math.abs(a.y - my)); }
    const k = Math.min((r.width / 2 - 50) / w, (r.height / 2 - 50) / h, 3);
    return {k, x:-mx * k, y:-my * k, pivot:{...pivot}};
  }
  let x0 = 1e9, y0 = 1e9, x1 = -1e9, y1 = -1e9;
  for (const a of list) { x0 = Math.min(x0, a.x); y0 = Math.min(y0, a.y); x1 = Math.max(x1, a.x); y1 = Math.max(y1, a.y); }
  const k = Math.min((r.width - 80) / Math.max(1, x1 - x0), (r.height - 80) / Math.max(1, y1 - y0), 3);
  return {k, x:-((x0 + x1) / 2) * k, y:-((y0 + y1) / 2) * k, pivot:{...pivot}};
}
// Frame everything. `animate` eases the camera there instead of snapping.
function fit(animate, only, centre) {
  const to = fitTarget(only, centre) || (only ? fitTarget() : null); if (!to) return;
  cancelAnimationFrame(camAnim);
  if (animate !== true) { cam.k = to.k; cam.x = to.x; cam.y = to.y; pivot = to.pivot; draw(); return; }
  const from = {k:cam.k, x:cam.x, y:cam.y, p:{...pivot}}, t0 = performance.now(), lerp = (a, b, e) => a + (b - a) * e;
  const run = () => {
    const t = Math.min(1, (performance.now() - t0) / 320), e = 1 - Math.pow(1 - t, 3);
    cam.k = lerp(from.k, to.k, e); cam.x = lerp(from.x, to.x, e); cam.y = lerp(from.y, to.y, e);
    pivot = {x:lerp(from.p.x, to.pivot.x, e), y:lerp(from.p.y, to.pivot.y, e), z:lerp(from.p.z, to.pivot.z, e)};
    draw(); if (t < 1) camAnim = requestAnimationFrame(run);
  };
  run();
}
// Projection: 2D is a pan/zoom; 3D rotates about the pivot (yaw, then pitch) with perspective.
function project() {
  const r = cv.getBoundingClientRect(), cx = r.width / 2 + cam.x, cy = r.height / 2 + cam.y;
  const e = layoutAnim.on ? animE(performance.now()) : 1; if (layoutAnim.on && e >= 1) layoutAnim.on = false;
  const ex = n => e >= 1 || n.fx === undefined ? n.x : n.fx + (n.x - n.fx) * e, ey = n => e >= 1 || n.fx === undefined ? n.y : n.fy + (n.y - n.fy) * e, ez = n => e >= 1 || n.fx === undefined ? n.z : n.fz + (n.z - n.fz) * e;
  if (!mode3d) { for (const n of nodes.values()) { n.px = ex(n) * cam.k + cx; n.py = ey(n) * cam.k + cy; n.ps = 1; n.pd = 0; } return {min:0, max:1}; }
  const cyw = Math.cos(rot.yaw), syw = Math.sin(rot.yaw), cp = Math.cos(rot.pitch), sp = Math.sin(rot.pitch), F = 1100;
  let min = 1e9, max = -1e9;
  for (const n of nodes.values()) {
    const x = (ex(n) - pivot.x) * cam.k, y = (ey(n) - pivot.y) * cam.k, z = (ez(n) - pivot.z) * cam.k;
    const x1 = x * cyw + z * syw, z1 = -x * syw + z * cyw, y1 = y * cp - z1 * sp, z2 = y * sp + z1 * cp;
    const s = F / Math.max(80, F + z2);
    n.px = x1 * s + r.width / 2 + cam.x; n.py = y1 * s + r.height / 2 + cam.y; n.ps = s; n.pd = z2;
    min = Math.min(min, z2); max = Math.max(max, z2);
  }
  return {min, max};
}
// ---- entry points: the first view keeps the main entry items bright (root files, first-level
// folders; top-level documents in document projects) and fades the rest until you interact ----
const entry = {on: false, set: new Set()};
const ENTRY_FILE = /^(readme|index|main|app|lib|mod|package|cargo|pyproject|go|makefile|dockerfile|docker-compose|setup|manage|server|overview|introduction|summary)(\.|$)/i;
function computeEntry() {
  regroup();
  const live = [...nodes.entries()].filter(([, n]) => !n.ghost); // nodes may still be waiting for their first layout
  const depth = d => (d.path || "").split("/").filter(Boolean).length;
  const base = d => (d.path || d.name || "").split("/").pop();
  const score = d => d.t === "d" ? 10 + Math.sqrt(d.files || 1) * 3 : (ENTRY_FILE.test(base(d)) ? 25 : 0) + (DOC_LANGS.has(d.lang) ? 6 : 0) + Math.sqrt(d.deg || 0);
  let picked = live.filter(([, n]) => (n.d.t === "d" && depth(n.d) <= 1) || (n.d.t === "f" && (depth(n.d) <= 1 || (depth(n.d) <= 2 && ENTRY_FILE.test(base(n.d))))));
  if (picked.length < 3) { // chains of single folders can push everything deeper: take the shallowest items instead
    const min = Math.min(...live.map(([, n]) => depth(n.d)), 99); picked = live.filter(([, n]) => depth(n.d) <= min + 1 && n.d.t !== "s");
  }
  picked.sort((a, b) => score(b[1].d) - score(a[1].d));
  entry.set = new Set(picked.slice(0, 14).map(([id]) => id));
  entry.on = entry.set.size > 0 && entry.set.size < live.length;
  syncHome();
  draw();
}
function syncHome() { const b = $("homeBtn"); if (b) { b.classList.toggle("active", entry.on); b.setAttribute("aria-pressed", String(entry.on)); } updateUp(); }
function clearEntry() { if (!entry.on) return; entry.on = false; syncHome(); draw(); }
// ---- focus: after opening a folder/file, only what it contains and links to stays bright ----
const focus = {on: false, root: null, kids: new Set(), set: new Set(), fit: false};
function recomputeFocus() {
  if (!focus.on) return;
  const set = new Set(focus.kids);
  for (const e of edges) { if (!enabledKinds(e).length) continue; if (focus.kids.has(e.a)) set.add(e.b); if (focus.kids.has(e.b)) set.add(e.a); }
  focus.set = set;
}
function setFocus(root, kids) {
  clearEntry();
  focus.on = true; focus.root = root; focus.kids = new Set(kids); focus.fit = true; recomputeFocus();
  const nm = (nodes.get(root) && nodes.get(root).d.name) || root; $("focusChip").firstChild.textContent = "Focused on " + nm + " · ";
  $("focusChip").classList.remove("hidden"); draw();
  if (!layoutHeat && ![...nodes.values()].some(n => n.wait)) setTimeout(() => { if (!layoutHeat && focus.on && focus.fit) focusFit(); }, 60);
}
// Bring the double-clicked item (or what it opened into) to the middle of the view, with the items
// directly connected to it around it: the nearest connections only, so the zoom stays useful.
function focusFit() {
  if (!focus.on || !focus.set.size) return; focus.fit = false;
  const mids = [...focus.kids].map(id => nodes.get(id)).filter(n => n && !n.ghost);
  if (!mids.length) return;
  let cx = 0, cy = 0, cz = 0; for (const n of mids) { cx += n.x; cy += n.y; cz += n.z || 0; } cx /= mids.length; cy /= mids.length; cz /= mids.length;
  const around = [...focus.set].filter(id => !focus.kids.has(id) && nodes.get(id) && !nodes.get(id).ghost)
    .map(id => { const n = nodes.get(id); return [id, Math.hypot(n.x - cx, n.y - cy, (n.z || 0) - cz)]; }).sort((a, b) => a[1] - b[1]).slice(0, 14).map(p => p[0]);
  fit(true, new Set([...focus.kids, ...around]), focus.kids);
}
function clearFocus() { if (!focus.on) return; focus.on = false; focus.set = new Set(); focus.kids = new Set(); $("focusChip").classList.add("hidden"); draw(); }
// ---- layers: 1 code, 2 documentation, 3 external (dotted links to named outside things) ----
const layers = {code: true, docs: true, external: false};
const DOC_LANGS = new Set(["markdown", "rst", "asciidoc", "text", "document", "html"]), DOC_SYMBOLS = new Set(["doc_section", "doc_requirement"]);
function layerOf(d) {
  if (d.t === "x") return "external";
  if (d.t === "s") return DOC_SYMBOLS.has(d.kind) ? "docs" : "code";
  if (d.t === "f") return DOC_LANGS.has(d.lang) ? "docs" : "code";
  return null; // folders belong to every layer
}
const hiddenNode = nd => { const l = layerOf(nd.d); return l !== null && !layers[l]; };
// ---- relationship filter emphasis: items that take part in a chosen kind stand out, the rest fade ----
const act = {on: false, counts: {}, top: {}, seq: 0, timer: 0, total: 0};
const filterActive = () => !!META && enabled.size > 0 && META.edge_kinds.some(k => enabled.has(k) !== !DOC_KINDS.has(k));
function filtersChanged() { refreshActivity(); draw(); note(); }
function refreshActivity() {
  clearTimeout(act.timer); const seq = ++act.seq;
  if (!filterActive()) { act.on = false; act.counts = {}; act.top = {}; draw(); note(); return; }
  act.timer = setTimeout(async () => {
    const ids = [...nodes.entries()].filter(([, n]) => !n.ghost).map(([id]) => id);
    try {
      const r = await api("/api/activity", {}, {ids, kinds: [...enabled]}); if (seq !== act.seq) return;
      act.counts = r.counts; act.top = {}; act.total = 0;
      for (const [id, by] of Object.entries(r.counts)) { let best = null, tot = 0; for (const [k, n] of Object.entries(by)) { tot += n; if (!best || n > by[best]) best = k; } act.top[id] = [best, tot]; act.total++; }
      act.on = true; draw(); note();
    } catch (e) { flash(String(e.message || e)); }
  }, 120);
}
function enabledKinds(e) { return e.kinds.filter(k => { const n = META.edge_kinds[k[0]]; return enabled.has(n) && (e.ext ? layers.external : DOC_KINDS.has(n) ? layers.docs : layers.code); }); }
// Soft, glowing area behind each group of related items (one pre-rendered blob per colour).
const view = {groups: true}, blobCache = new Map();
function blob(color) {
  let c = blobCache.get(color); if (c) return c;
  c = document.createElement("canvas"); c.width = c.height = 128; const g = c.getContext("2d"), r = g.createRadialGradient(64, 64, 0, 64, 64, 64);
  r.addColorStop(0, color + "ff"); r.addColorStop(0.45, color + "88"); r.addColorStop(1, color + "00"); g.fillStyle = r; g.fillRect(0, 0, 128, 128); blobCache.set(color, c); return c;
}
function drawGroupBackgrounds(r, now) {
  const counts = new Map(); for (const n of nodes.values()) if (n.grp && !n.ghost && !n.wait && !hiddenNode(n)) counts.set(n.grp, (counts.get(n.grp) || 0) + 1);
  ctx.save(); ctx.globalCompositeOperation = "lighter";
  for (const [id, n] of nodes) {
    if (!n.grp || n.ghost || n.wait || hiddenNode(n) || (counts.get(n.grp) || 0) < 2) continue;
    if (n.px < -200 || n.py < -200 || n.px > r.width + 200 || n.py > r.height + 200) continue;
    const dim = (sel && id !== sel && !(nodes.get(sel) && nodes.get(sel).grp === n.grp)) || (focus.on && !focus.set.has(id)) || (entry.on && !entry.set.has(id));
    const born = n.born === undefined ? 1 : Math.min(1, Math.max(0, (now - n.born) / 600)), depthFade = mode3d ? 1 - 0.6 * Math.min(1, Math.max(0, (n.pd - (depthSm ? depthSm.min : 0)) / Math.max(1, depthSm ? depthSm.max - depthSm.min : 1))) : 1;
    ctx.globalAlpha = (dim ? 0.03 : 0.22) * born * depthFade;
    const size = Math.max(70, Math.min(260, 120 * Math.min(1.6, Math.max(0.5, cam.k)))) * (mode3d ? n.ps : 1) * (n.d.t === "d" ? 1.25 : 1);
    ctx.drawImage(blob(groupColor(n.grp)), n.px - size, n.py - size, size * 2, size * 2);
  }
  ctx.restore();
}
function paint() {
  updateUp();
  const r = cv.getBoundingClientRect(); ctx.clearRect(0, 0, r.width, r.height);
  const zoomText = "Zoom " + Math.round(cam.k * 100) + "%"; if (zoomText !== lastZoom) { lastZoom = zoomText; $("zoom").textContent = zoomText; }
  if (!META) return;
  const now = performance.now(), depth = project();
  if (view.groups) drawGroupBackgrounds(r, now);
  // Smooth the depth range so brightness does not shimmer while the layout settles.
  depthSm = depthSm ? {min:depthSm.min + (depth.min - depthSm.min) * 0.2, max:depthSm.max + (depth.max - depthSm.max) * 0.2} : {...depth};
  const span = Math.max(1, depthSm.max - depthSm.min), clamp01 = v => Math.max(0, Math.min(1, v));
  const fade = nd => mode3d ? 1 - 0.7 * clamp01((nd.pd - depthSm.min) / span) : 1;
  const born = nd => nd.born === undefined ? 1 : clamp01((now - nd.born) / 240);
  let animating = false;
  const nbr = new Set(); if (sel) { nbr.add(sel); for (const e of edges) { if (e.a === sel) nbr.add(e.b); if (e.b === sel) nbr.add(e.a); } }
  const drawEdges = (list, mult, allowGhost) => {
    if (mult <= 0.01) return;
    for (const e of list) {
      const a = nodes.get(e.a), b = nodes.get(e.b); if (!a || !b || a.wait || b.wait || hiddenNode(a) || hiddenNode(b) || ((a.ghost || b.ghost) && !allowGhost)) continue;
      const ks = enabledKinds(e); if (!ks.length) continue;
      const hot = sel && (e.a === sel || e.b === sel), count = ks.reduce((t, k) => t + k[1], 0);
      ctx.globalAlpha = (sel && !hot ? 0.05 : hot ? 0.95 : focus.on && !(focus.set.has(e.a) && focus.set.has(e.b)) ? 0.03 : entry.on && !sel && !(entry.set.has(e.a) || entry.set.has(e.b)) ? 0.08 : e.inferred ? 0.22 : 0.4) * ((fade(a) + fade(b)) / 2) * mult * Math.min(born(a), born(b));
      ctx.strokeStyle = ecol(META.edge_kinds[ks[0][0]]); ctx.lineWidth = Math.min(5, 1 + Math.log2(count) * 0.6) * (mode3d ? (a.ps + b.ps) / 2 : 1);
      if (e.ext) ctx.setLineDash([2, 5]); ctx.beginPath(); ctx.moveTo(a.px, a.py); ctx.lineTo(b.px, b.py); ctx.stroke(); if (e.ext) ctx.setLineDash([]);
      if (hot && !REDUCED_MOTION) { // dots slide along the lines at the selected item, in the direction of the relationship (source to target)
        animating = true; const seed = (hash(e.a + e.b) % 100) / 100, dots = 1, col = ctx.strokeStyle, ga = ctx.globalAlpha; // one dot per line, looping slowly
        for (let i = 0; i < dots; i++) {
          const t = ((now / 4200) + seed + i / dots) % 1, x = a.px + (b.px - a.px) * t, y = a.py + (b.py - a.py) * t, pulse = Math.sin(t * Math.PI);
          ctx.globalAlpha = Math.min(1, ga) * (0.35 + 0.65 * pulse); ctx.fillStyle = "#fff"; ctx.shadowColor = col; ctx.shadowBlur = 8;
          ctx.beginPath(); ctx.arc(x, y, (1.6 + 1.6 * pulse) * (mode3d ? (a.ps + b.ps) / 2 : 1), 0, 6.283); ctx.fill(); ctx.shadowBlur = 0;
        }
        ctx.globalAlpha = ga; ctx.strokeStyle = col;
      }
    }
  };
  const t = clamp01((now - edgesAt) / 180);
  if (t < 1) { animating = true; drawEdges(prevEdges, 1 - t, true); }
  drawEdges(edges, t, false);
  ctx.lineWidth = 1;
  const order = [...nodes.entries()].filter(([, n]) => !n.ghost && !n.wait && !hiddenNode(n));
  if (layoutAnim.on) animating = true;
  if (mode3d) order.sort((p, q) => q[1].pd - p[1].pd); // far to near (stable for equal depths)
  ctx.textAlign = "center";
  for (const [id, nd] of order) {
    const x = nd.px, y = nd.py; if (x < -40 || y < -40 || x > r.width + 40 || y > r.height + 40) continue;
    const hl = act.on && act.top[id], quiet = entry.on && !entry.set.has(id) && !sel && !focus.on && !matches.has(id), dim = (sel && !nbr.has(id)) || (focus.on && !focus.set.has(id) && id !== sel) || (act.on && !hl && id !== sel && !matches.has(id)), rad = Math.max(2.5, nd.r * Math.min(1.5, Math.max(0.55, cam.k)) * nd.ps), st = nodeStyle(nd.d), b = born(nd);
    if (nd.d.t === "d" && nd.grp) st.color = groupColor(nd.grp);
    if (b < 1) animating = true;
    nd.pr = rad;
    ctx.globalAlpha = (dim ? 0.12 : quiet ? 0.3 : 1) * fade(nd) * b; ctx.fillStyle = st.color;
    if (entry.on && entry.set.has(id) && !dim) { ctx.save(); ctx.globalAlpha = 0.55 * fade(nd) * b; ctx.strokeStyle = "#c4b5fd"; ctx.lineWidth = 2; ctx.shadowColor = "#c4b5fd"; ctx.shadowBlur = 14; ctx.beginPath(); ctx.arc(x, y, rad * (nd.d.t === "s" ? 1 : 1.45) + 5, 0, 6.283); ctx.stroke(); ctx.restore(); }
    if (hl && !dim) { // halo in the colour of the chosen relationship this item has most of
      ctx.save(); ctx.globalAlpha = 0.9 * fade(nd) * b; ctx.strokeStyle = ecol(hl[0]); ctx.lineWidth = 3; ctx.shadowColor = ecol(hl[0]); ctx.shadowBlur = 10;
      ctx.beginPath(); ctx.arc(x, y, rad * (nd.d.t === "s" ? 1 : 1.45) + 4, 0, 6.283); ctx.stroke(); ctx.restore();
    }
    const picked = id === sel || matches.has(id);
    if (nd.d.t === "s" || nd.d.t === "x") {
      ctx.beginPath(); ctx.arc(x, y, rad, 0, 6.283); ctx.fill();
      if (nd.d.t === "x") { ctx.save(); ctx.setLineDash([2, 3]); ctx.strokeStyle = "#d6caff"; ctx.lineWidth = 1.5; ctx.beginPath(); ctx.arc(x, y, rad + 3, 0, 6.283); ctx.stroke(); ctx.restore(); }
      if (picked) { ctx.strokeStyle = "#fff"; ctx.lineWidth = 2; ctx.stroke(); ctx.lineWidth = 1; }
      if (rad >= 5 && st.glyph) { ctx.fillStyle = "#0d1017"; ctx.font = "bold " + Math.round(rad * 1.15) + "px system-ui"; ctx.fillText(st.glyph, x, y + rad * 0.4); }
    } else {
      // Folder / file icon: SVG path data scaled to the node size.
      const size = rad * 2.5, sc = size / 24;
      ctx.save(); ctx.translate(x - size / 2, y - size / 2); ctx.scale(sc, sc);
      ctx.fill(nd.d.t === "d" ? ICON.folder : ICON.file);
      ctx.lineWidth = 1.5; ctx.lineJoin = "round";
      if (nd.d.t === "d") { ctx.strokeStyle = "rgba(255,255,255,.4)"; ctx.stroke(ICON.folderEdge); }
      else { ctx.strokeStyle = "rgba(13,16,23,.5)"; ctx.stroke(ICON.fold); }
      if (picked) { ctx.strokeStyle = "#fff"; ctx.lineWidth = 2 / sc * 1.6; ctx.stroke(nd.d.t === "d" ? ICON.folder : ICON.file); }
      ctx.restore();
      if (nd.d.t === "f" && st.tag && rad >= 7) { ctx.fillStyle = "#0d1017"; ctx.font = "bold " + Math.round(rad * 0.7) + "px system-ui"; ctx.fillText(st.tag, x, y + rad * 0.62); }
    }
    ctx.textAlign = "left";
    const lab = mode3d ? clamp01((fade(nd) - 0.35) / 0.25) : 1; // fades out with distance instead of popping
    const isSel = id === sel, isNbr = !!sel && !isSel && nbr.has(id);
    const wanted = !dim && (nd.d.t === "d" || nd.d.t === "x" || hl || (entry.on && entry.set.has(id)) || isSel || id === hover || matches.has(id) || nbr.has(id) || cam.k > 1.4 || nodes.size < 60);
    if (wanted && (lab > 0.02 || isNbr || isSel)) {
      // The selected item's name is full strength and bold; the names of what it connects to stay readable but half faded.
      ctx.globalAlpha = isSel ? b : isNbr ? 0.55 * b : Math.max(0.5, fade(nd)) * lab * b; ctx.fillStyle = isSel ? "#ffffff" : "#dfe5f1";
      const size = Math.round((isSel ? 13 : 11) * (mode3d ? Math.min(1.4, Math.max(0.8, nd.ps)) : 1));
      ctx.font = (isSel ? "600 " : "") + size + "px system-ui";
      if (isSel) { ctx.lineWidth = 3; ctx.strokeStyle = "#0b0e14"; ctx.lineJoin = "round"; ctx.strokeText(nd.d.name, x + rad * 1.25 + 3, y + 4); }
      ctx.fillText(nd.d.name, x + rad * 1.25 + 3, y + 4);
    }
    ctx.textAlign = "center";
  }
  ctx.textAlign = "left"; ctx.globalAlpha = 1;
  if (animating) draw();
}
function pick(px, py) {
  let best = null, bd = 1e9, bz = 1e9;
  for (const [id, nd] of nodes) {
    if (nd.ghost || nd.wait || nd.px === undefined || hiddenNode(nd)) continue;
    const dx = nd.px - px, dy = nd.py - py, d = dx * dx + dy * dy, rr = Math.max(7, (nd.pr || nd.r) + 3);
    // Among overlapping hits prefer the nearest to the camera in 3D, the closest centre in 2D.
    if (d < rr * rr && (mode3d ? nd.pd < bz : d < bd)) { bd = d; bz = nd.pd; best = id; }
  }
  return best;
}
// ---- details ----
function el(tag, text, cls) { const e = document.createElement(tag); if (text !== undefined) e.textContent = text; if (cls) e.className = cls; return e; }
function btn(label, fn) { const b = el("button", label); b.onclick = fn; return b; }
async function select(id, keepTab) {
  if (id) clearEntry();
  sel = id; draw(); side(); if (id && !keepTab) showTab("details");
  if (!id || id.startsWith("x:")) return;
  try { const d = await api("/api/node", {id, source:"1"}); detailFor = {id, d}; if (sel === id) side(d); if (sel === id) resultInfoRefresh(id); } catch (e) { flash(String(e.message || e)); }
}
function side(detail) {
  const s = $("side"); s.replaceChildren();
  if (!sel || !nodes.has(sel)) { s.append(el("div", "Start from the modules shown, double-click (or Expand) to open one, search to jump anywhere. Folder icons are folders, file icons are files and circles are symbols (the ? button at the bottom right of the graph explains the icons, letters and colours).", "k")); return; }
  if (!detail && detailFor.id === sel) detail = detailFor.d;
  const nd = nodes.get(sel), d = nd.d;
  if (d.t === "x") {
    s.append(el("h2", d.name)); s.append(el("div", "External layer · " + d.group + " · outside this repository", "k"));
    s.append(el("h3", "Used by")); const ul = el("ul");
    for (const e of edges.filter(e => e.b === sel).sort((p, q) => q.n - p.n).slice(0, 60)) {
      const o = nodes.get(e.a); if (!o) continue; const li = el("li", (o.d.qn || o.d.name || o.d.path) + "  " + e.kinds.map(k => META.edge_kinds[k[0]] + " " + k[1]).join(", "));
      li.style.cursor = "pointer"; li.onclick = () => goTo(e.a); ul.append(li);
    }
    s.append(ul); return;
  }
  s.append(el("h2", d.t === "s" ? d.qn || d.name : d.path || d.name));
  s.append(el("div", d.t === "d" ? d.files + " files · " + d.symbols + " symbols" : d.t === "f" ? d.lang + " · " + d.symbols + " symbols" : d.kind + " · " + d.lang + " · " + d.path + ":" + d.line, "k"));
  const row = el("div", undefined, "row");
  if (nd.ghost) row.append(btn("Collapse", () => collapse(sel)));
  else if (d.t !== "s") row.append(btn(d.t === "d" ? "Open folder" : "Show symbols", () => expand(sel)));
  if (d.t !== "s" || true) row.append(btn("Show neighbours", () => showNeighbors(sel)));
  if (added.has(sel)) row.append(btn("Hide added neighbours", () => hideNeighbors(sel)));
  s.append(row);
  if (d.sig) s.append(el("pre", d.sig));
  if (!detail) return;
  if (detail.doc_comment) { s.append(el("h3", "Doc comment")); s.append(el("pre", detail.doc_comment)); }
  if (detail.info) s.append(...infoBlock(detail.info));
  if (detail.documented_by && detail.documented_by.length) {
    s.append(el("h3", "Documented / specified by")); const ul = el("ul");
    for (const r of detail.documented_by) ul.append(el("li", r.relationship + " [" + r.resolution + "] " + r.path + ":" + r.line + " " + r.name));
    s.append(ul);
  }
  if (detail.diagnostics && detail.diagnostics.length) { s.append(el("h3", "Diagnostics")); for (const x of detail.diagnostics) s.append(el("div", x, "k")); }
  if (detail.source) {
    s.append(el("h3", "Source preview"));
    if (detail.source.unavailable) s.append(el("div", detail.source.unavailable, "k"));
    else s.append(el("pre", detail.source.lines.map((l, i) => String(detail.source.first + i).padStart(5) + "  " + l).join("\n")));
  }
}
// ---- search ----
let searchTimer = 0, searchSeq = 0, searchActive = false;
$("q").oninput = () => { clearTimeout(searchTimer); searchTimer = setTimeout(runSearch, 200); };
async function runSearch() {
  const q = $("q").value.trim(), seq = ++searchSeq; if (q) clearEntry();
  if (!q) { await clearSearch(); return; }
  const r = await api("/api/search", {q}); if (seq !== searchSeq) return; // a newer query (or a clear) won
  searchActive = true; matches = new Set(); openResult = null;
  const L = r.layers || {determined: [], meaning: [], notes: []};
  // Layer 1 "Determined": names and paths first, then words, stems, concepts and linked documents (with reasons).
  const seen = new Set(), determined = [];
  for (const n of [...r.nodes, ...L.determined]) if (!seen.has(n.id)) { seen.add(n.id); determined.push(n); }
  const meaning = L.meaning.filter(n => !seen.has(n.id));
  for (const n of [...determined, ...meaning]) if (nodes.has(n.id)) matches.add(n.id);
  showTab("explore"); const s = $("results"); s.replaceChildren();
  const group = (title, hint, list, extra) => {
    const h = el("h2", title + " · " + list.length); h.title = hint; s.append(h);
    if (!list.length) s.append(el("div", extra || "Nothing found.", "rsub"));
    for (const n of list) s.append(resultRow(n));
  };
  group("Determined", "Matches found by names, paths, word stems, a small concept lexicon, doc comments and linked documents. Each says why.", determined, "No exact or conceptual word matches.");
  group("Meaning", "Matches ranked by the embedded language model: similar in meaning even without sharing words.", meaning, "Nothing close enough in meaning.");
  for (const note of L.notes || []) s.append(el("div", note, "rsub"));
  draw();
}
// Clearing the search puts the graph back to the full starting view and drops every highlight.
async function clearSearch() {
  searchSeq++; clearTimeout(searchTimer); const was = searchActive; searchActive = false; matches = new Set(); openResult = null;
  $("results").replaceChildren(); if (was) await resetGraph(); else draw();
}
$("q").onkeydown = e => {
  if (e.key === "Enter") { const first = document.querySelector("#results .rhead"); if (first) first.click(); }
  if (e.key === "Escape" && $("q").value) { $("q").value = ""; clearSearch(); }
};
$("q").addEventListener("search", () => { if (!$("q").value) clearSearch(); }); // the native ✕ button
// ---- result rows: always show the file name; click = fly to it + expand its facts below ----
let openResult = null;
const baseName = p => (p || "").split("/").pop() || p || "";
const dirName = p => { const i = (p || "").lastIndexOf("/"); return i > 0 ? p.slice(0, i) : ""; };
function resultRow(n) {
  const row = el("div", undefined, "result"); row.dataset.id = n.id;
  const head = el("div", undefined, "rhead"), st = nodeStyle(n), ico = el("span", undefined, "ricon");
  ico.append(miniIcon(n, st));
  const text = el("div", undefined, "rtext"), file = n.t === "s" ? baseName(n.path) : baseName(n.path);
  text.append(el("div", n.t === "s" ? (n.qn || n.name) : n.name || baseName(n.path), "rtitle"));
  const sub = el("div", undefined, "rsub");
  if (n.t === "s") { sub.append(el("span", n.kind + " · ")); sub.append(el("b", file)); sub.append(el("span", ":" + n.line)); }
  else { sub.append(el("b", n.t === "d" ? "folder" : n.lang ? n.lang + " file" : "file")); }
  const dir = dirName(n.path); if (dir) sub.append(el("div", dir, "rdir"));
  text.append(sub);
  if (n.why && n.why.length) text.append(el("div", n.why.slice(0, 2).join(" · "), "rsub rwhy"));
  if (n.similarity !== undefined) text.append(el("div", "meaning similarity " + Math.round(n.similarity * 100) + "%", "rsub rwhy"));
  head.append(ico, text); row.append(head);
  head.onclick = () => openResultRow(row, n);
  return row;
}
function miniIcon(n, st) {
  const ns = "http://www.w3.org/2000/svg", s = document.createElementNS(ns, "svg"); s.setAttribute("viewBox", "0 0 24 24"); s.setAttribute("width", "20"); s.setAttribute("height", "20");
  const p = document.createElementNS(ns, "path");
  if (n.t === "d") p.setAttribute("d", "M2 6a2 2 0 0 1 2-2h5l2 2h9a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2z");
  else if (n.t === "f") p.setAttribute("d", "M5 2h9l5 5v15H5z");
  else p.setAttribute("d", "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18z");
  p.setAttribute("fill", st.color); s.append(p);
  const t = n.t === "s" ? st.glyph : st.tag;
  if (t) { const x = document.createElementNS(ns, "text"); x.setAttribute("x", "12"); x.setAttribute("y", n.t === "f" ? "17" : "16"); x.setAttribute("text-anchor", "middle"); x.setAttribute("font-size", n.t === "f" ? "8" : "11"); x.setAttribute("font-weight", "700"); x.setAttribute("fill", "#0d1017"); x.textContent = t; s.append(x); }
  return s;
}
async function openResultRow(row, n) {
  const same = openResult === n.id; document.querySelectorAll("#results .result").forEach(r => { r.classList.remove("sel"); const d = r.querySelector(".rdetail"); if (d) d.remove(); });
  if (same) { openResult = null; return; }
  openResult = n.id; row.classList.add("sel");
  const box = el("div", undefined, "rdetail"); box.textContent = "Loading…"; row.append(box);
  row.scrollIntoView({block: "nearest"});
  const ok = await reveal(n.id, n); // always bring the node into the graph and centre on it
  if (!ok) flash("Could not show " + n.name + " in the graph");
  try { const d = await api("/api/node", {id: n.id}); if (openResult === n.id) { box.replaceChildren(); box.append(...infoBlock(d.info, n, true)); } }
  catch (e) { box.textContent = String(e.message || e); }
}
function resultInfoRefresh() {}
const fmtSize = b => b == null ? "—" : b < 1024 ? b + " B" : b < 1048576 ? (b / 1024).toFixed(1) + " KB" : b < 1073741824 ? (b / 1048576).toFixed(1) + " MB" : (b / 1073741824).toFixed(2) + " GB";
function ago(sec) { const d = Date.now() / 1000 - sec; if (d < 90) return "just now"; for (const [u, n] of [["minute", 60], ["hour", 3600], ["day", 86400], ["month", 2592000], ["year", 31536000]].reverse()) if (d >= n) { const v = Math.floor(d / n); return v + " " + u + (v > 1 ? "s" : "") + " ago"; } return ""; }
async function copyText(text, btnEl) {
  let ok = false;
  try { await navigator.clipboard.writeText(text); ok = true; } catch (e) {
    const t = document.createElement("textarea"); t.value = text; t.style.cssText = "position:fixed;opacity:0"; document.body.append(t); t.select();
    try { ok = document.execCommand("copy"); } catch (e2) {} t.remove();
  }
  if (btnEl) { btnEl.classList.toggle("ok", ok); btnEl.title = ok ? "Copied" : "Copy failed"; setTimeout(() => { btnEl.classList.remove("ok"); btnEl.title = "Copy path"; }, 1400); }
  flash(ok ? "Copied: " + text : "Could not copy to the clipboard");
}
const COPY_SVG = '<svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/></svg>';
// Path with a copy button, type, size, modified time and connection counts by type.
function infoBlock(info, d, withActions) {
  const out = [];
  if (!info || !info.path && !info.kind) { out.push(el("div", "No file facts available.", "rscope")); return out; }
  const pathText = info.absolute_path || info.path;
  const pb = el("div", undefined, "pathbox"); pb.append(el("span", pathText)); 
  const cp = el("button", undefined, "copy"); cp.title = "Copy path"; cp.setAttribute("aria-label", "Copy path"); cp.innerHTML = COPY_SVG; cp.onclick = ev => { ev.stopPropagation(); copyText(pathText, cp); }; pb.append(cp);
  out.push(pb);
  const dl = el("dl", undefined, "rinfo"), add = (k, v) => { if (v === undefined || v === null || v === "") return; dl.append(el("dt", k), el("dd", String(v))); };
  const typeLabel = [info.kind, info.language || info.extension].filter(Boolean).join(" · ");
  add("Type", typeLabel + (info.extension && info.language && info.language !== info.extension ? " (." + info.extension + ")" : ""));
  if (info.qualified_name) add("Symbol", info.qualified_name);
  if (info.line) add("Line", info.line);
  if (info.kind !== "folder") add(info.kind === "folder" ? "Size" : info.line ? "File size" : "Size", info.missing ? "file not found on disk" : info.symlink ? "symbolic link" : fmtSize(info.size_bytes));
  if (info.modified_epoch) add("Modified", new Date(info.modified_epoch * 1000).toLocaleString() + "  (" + ago(info.modified_epoch) + ")");
  if (info.files !== undefined) add("Contains", info.files + " files · " + info.symbols + " symbols");
  else if (info.symbols !== undefined) add("Symbols", info.symbols);
  out.push(dl);
  const c = info.connections || {}, grid = el("div", undefined, "conn");
  for (const [label, m] of [["Outgoing", c.outgoing], ["Incoming", c.incoming]]) {
    const col = el("div"); col.append(el("h4", label)); const keys = Object.keys(m || {});
    if (!keys.length) col.append(el("div", "none", "rsub"));
    for (const k of keys.sort((a, b) => m[b] - m[a])) { const kv = el("div", undefined, "kv"), dot = el("i"); dot.style.background = ecol(k); kv.append(dot, el("span", k), el("b", String(m[k]))); col.append(kv); }
    grid.append(col);
  }
  out.push(grid); if (c.scope) out.push(el("div", "Counts: " + c.scope + ".", "rscope"));
  if (withActions && d) {
    const row = el("div", undefined, "ractions");
    row.append(btn("Show neighbours", () => showNeighbors(d.id)), btn("Open in Details", () => { select(d.id); }));
    out.push(row);
  }
  return out;
}
// ---- wiring ----
$("fit").onclick = () => fit(true);
async function resetGraph() { glideId = null; clearFocus(); expandStack = []; updateUp(); nodes.clear(); replaced.clear(); added.clear(); edges = []; sel = null; matches = new Set(); closeRadial(); const st = await api("/api/start"); fitAfterLayout = true; addNodes(st.nodes, null, null); computeEntry(); side(); draw(); }
$("reset").onclick = async () => { $("q").value = ""; searchSeq++; searchActive = false; openResult = null; $("results").replaceChildren(); await resetGraph(); };
let drag = null;
cv.oncontextmenu = e => e.preventDefault();
cv.onmouseleave = () => { $("tip").style.display = "none"; if (hover) { hover = null; draw(); } };
cv.onmousedown = e => {
  glideId = null;
  const pan = !mode3d || e.shiftKey || e.button === 1 || e.button === 2;
  drag = {x:e.clientX, y:e.clientY, cx:cam.x, cy:cam.y, yaw:rot.yaw, pitch:rot.pitch, pan, moved:false}; cv.classList.add("drag");
};
// A click on a line leaving the selected node moves to the node at its other end.
function pickEdge(px, py) {
  if (!sel) return null; let best = null, bd = 49; // 7 px
  for (const e of edges) {
    if (e.a !== sel && e.b !== sel) continue;
    const a = nodes.get(e.a), b = nodes.get(e.b); if (!a || !b || a.ghost || b.ghost || !enabledKinds(e).length) continue;
    const vx = b.px - a.px, vy = b.py - a.py, L = vx * vx + vy * vy; if (L < 1) continue;
    const t = Math.max(0, Math.min(1, ((px - a.px) * vx + (py - a.py) * vy) / L)), dx = a.px + t * vx - px, dy = a.py + t * vy - py, d = dx * dx + dy * dy;
    if (d < bd) { bd = d; best = {other: e.a === sel ? e.b : e.a, kinds: enabledKinds(e)}; }
  }
  return best;
}
async function goTo(id) { await select(id, document.querySelector("#tab-explore.on") !== null); matches.add(id); glideTo(id, 0.5); }
window.onmouseup = e => {
  const was = drag; drag = null; cv.classList.remove("drag");
  if (!was || was.moved || e.target !== cv) return;
  const r = cv.getBoundingClientRect(), px = e.clientX - r.left, py = e.clientY - r.top, id = pick(px, py);
  if (e.button === 0) {
    if (id) { select(id); return; }
    const ed = pickEdge(px, py); if (ed) { goTo(ed.other); return; }
    select(null); clearFocus();
  } else if (e.button === 2) { if (id) openRadial(id, e.clientX - r.left, e.clientY - r.top); else closeRadial(); }
};
cv.ondblclick = e => { const r = cv.getBoundingClientRect(), id = pick(e.clientX - r.left, e.clientY - r.top); if (id) { const nd = nodes.get(id); if (nd.ghost) collapse(id); else expand(id); } };
window.onmousemove = e => {
  const r = cv.getBoundingClientRect();
  if (drag) {
    const dx = e.clientX - drag.x, dy = e.clientY - drag.y; if (Math.abs(dx) + Math.abs(dy) > 3) drag.moved = true;
    if (drag.pan) { cam.x = drag.cx + dx; cam.y = drag.cy + dy; }
    else { rot.yaw = drag.yaw + dx * 0.008; rot.pitch = Math.max(-1.5, Math.min(1.5, drag.pitch + dy * 0.008)); }
    draw(); return;
  }
  // Tooltips belong to the canvas only: not to the filter pills, menus, dialogs or panels.
  const tip = $("tip"), over = e.target === cv;
  const h = over ? pick(e.clientX - r.left, e.clientY - r.top) : null;
  if (h !== hover) { hover = h; draw(); }
  if (h) {
    const d = nodes.get(h).d;
    tip.textContent = d.t === "s" ? d.kind + " " + (d.qn || d.name) : d.path || d.name;
    tip.style.display = "block";
    // Measure first, then keep the whole tooltip inside the graph (flip at the right/bottom edge).
    const cx = e.clientX - r.left, cy = e.clientY - r.top, w = tip.offsetWidth, ht = tip.offsetHeight, m = 8;
    let x = cx + 14, y = cy + 16;
    if (x + w > r.width - m) x = cx - w - 14;
    if (y + ht > r.height - m) y = cy - ht - 12;
    tip.style.left = Math.max(m, x) + "px"; tip.style.top = Math.max(m, y) + "px";
  } else {
    const ed = over && !hover ? pickEdge(e.clientX - r.left, e.clientY - r.top) : null;
    if (ed) {
      const o = nodes.get(ed.other).d; tip.textContent = ed.kinds.map(k => META.edge_kinds[k[0]] + " ×" + k[1]).join(", ") + "  →  " + (o.qn || o.name) + "  (click to go there)";
      tip.style.display = "block"; cv.style.cursor = "pointer";
      const cx = e.clientX - r.left, cy = e.clientY - r.top, w = tip.offsetWidth, ht = tip.offsetHeight, m = 8; let x = cx + 14, y = cy + 16;
      if (x + w > r.width - m) x = cx - w - 14; if (y + ht > r.height - m) y = cy - ht - 12; tip.style.left = Math.max(m, x) + "px"; tip.style.top = Math.max(m, y) + "px";
    } else { tip.style.display = "none"; cv.style.cursor = ""; }
  }
};
cv.addEventListener("wheel", e => {
  e.preventDefault(); glideId = null; closeRadial(); const r = cv.getBoundingClientRect(), f = Math.exp(-e.deltaY * 0.0015);
  if (mode3d) { cam.k = Math.max(0.02, Math.min(30, cam.k * f)); draw(); return; }
  const px = e.clientX - r.left - r.width / 2, py = e.clientY - r.top - r.height / 2; cam.x = px - (px - cam.x) * f; cam.y = py - (py - cam.y) * f; cam.k = Math.max(0.02, Math.min(30, cam.k * f)); draw();
}, {passive:false});
window.onresize = resize;
// ---- whole-application zoom: Ctrl/Cmd + = zoom in, - zoom out, 0 reset (like a browser) ----
const UI_ZOOM = {min: 0.5, max: 3, step: 1.1, level: 1};
try { const saved = parseFloat(localStorage.getItem("kortex.uiZoom")); if (saved >= UI_ZOOM.min && saved <= UI_ZOOM.max) UI_ZOOM.level = saved; } catch (e) {}
function setUiZoom(level, announce) {
  UI_ZOOM.level = Math.round(Math.max(UI_ZOOM.min, Math.min(UI_ZOOM.max, level)) * 100) / 100;
  if (TAURI) TAURI("set_zoom", {factor: UI_ZOOM.level}).catch(() => {});
  try { localStorage.setItem("kortex.uiZoom", String(UI_ZOOM.level)); } catch (e) {}
  $("uizoom").textContent = UI_ZOOM.level === 1 ? "" : "Interface " + Math.round(UI_ZOOM.level * 100) + "%";
  if (announce) flash("Interface zoom " + Math.round(UI_ZOOM.level * 100) + "%  (Ctrl/Cmd + and − to change, 0 to reset)");
  setTimeout(resize, 60); // the canvas re-measures after the webview rescales
}
if (UI_ZOOM.level !== 1) setUiZoom(UI_ZOOM.level, false);
window.addEventListener("keydown", e => {
  // Browsers already zoom natively; only the desktop webview needs this.
  if (!TAURI || !(e.ctrlKey || e.metaKey) || e.altKey) return;
  const k = e.key;
  if (k === "+" || k === "=") setUiZoom(UI_ZOOM.level * UI_ZOOM.step, true);
  else if (k === "-" || k === "_") setUiZoom(UI_ZOOM.level / UI_ZOOM.step, true);
  else if (k === "0") setUiZoom(1, true);
  else return;
  e.preventDefault();
}, true);
// Trackpad pinch / Ctrl+wheel over chrome (not the graph) also zooms the interface.
window.onkeydown = e => { if (e.key === "Escape") select(null); else if (e.key === "/" && document.activeElement !== $("q")) { e.preventDefault(); showTab("explore"); $("q").focus(); } else if (e.key === "3" && document.activeElement !== $("q")) setMode3d(!mode3d); };

// ---- 3D toggle, auto-rotate, documentation links ----
function setMode3d(on) {
  if (on === mode3d) return;
  mode3d = on; $("mode3d").classList.toggle("on", on); $("mode3d").setAttribute("aria-pressed", String(on)); $("spin").classList.toggle("hidden", !on);
  const R = 200 + 8 * nodes.size, old = new Map(); for (const n of nodes.values()) old.set(n, {x: n.x, y: n.y, z: n.z || 0});
  for (const n of nodes.values()) { n.vz = 0; n.z = on ? (Math.random() - 0.5) * R : 0; }
  if (!on) { spin = false; $("spin").classList.remove("on"); rot = {yaw:0.7, pitch:-0.38}; }
  relayout({heat: 260, from: old, fit: true});
  $("note").textContent = on ? "3D · drag: rotate · shift-drag or right-drag: pan · wheel: zoom · press 3 to toggle" : ""; setTimeout(note, 5000);
}
function spinLoop() { if (!mode3d || !spin) return; if (!drag) { rot.yaw += 0.006; draw(); } requestAnimationFrame(spinLoop); }
$("mode3d").onclick = () => setMode3d(!mode3d);
$("spin").onclick = () => { spin = !spin; $("spin").classList.toggle("on", spin); if (spin) requestAnimationFrame(spinLoop); };
function setDocs(on) {
  for (const k of DOC_KINDS) setPill(k, on);
  if (on) layers.docs = true; syncLayerUI();
  $("docs").classList.toggle("on", on); filtersChanged();
}
$("docs").onclick = () => setDocs(![...DOC_KINDS].some(k => enabled.has(k)));
function report(label, ms) { if (TAURI && window.__KORTEX_TIMING__) TAURI("timing", {label, ms}).catch(() => {}); }
window.addEventListener("error", e => report("JS ERROR " + e.message, 0));
window.addEventListener("unhandledrejection", e => report("JS REJECTION " + (e.reason && e.reason.message || e.reason), 0));
{ const v = window.__KORTEX_VERSION__ || $("version").dataset.version; if (v && v !== "__VERSION__") $("version").textContent = "Kortex v" + v; }
let currentGeneration = null;
setInterval(async () => {
  if (!META) return;
  try { const p = await api("/api/ping"); if (currentGeneration && p.current && p.current !== currentGeneration) { $("banner").style.display = "block"; } } catch (e) {}
}, 15000);
async function load(repo) {
  REPO = repo; $("picker").style.display = "none"; $("banner").style.display = "none";
  nodes.clear(); replaced.clear(); added.clear(); edges = []; sel = null; matches = new Set(); $("kinds").replaceChildren(); enabled = new Set(); act.on = false; act.counts = {}; act.top = {}; $("results").replaceChildren();
  try {
    const t0 = performance.now();
    // One round trip for the first screen: metadata, starter nodes and the links between them.
    // The launcher usually injects this already (no IPC); otherwise one round trip fetches it.
    const injected = window.__KORTEX_OPEN__ && window.__KORTEX_INITIAL__ === repo ? window.__KORTEX_OPEN__ : null;
    window.__KORTEX_OPEN__ = null;
    const first = injected || await api("/api/open");
    META = first.meta; currentGeneration = META.generation;
    setProjectTitle(META.name);
    $("meta").textContent = META.files + " files · " + META.symbols + " symbols · " + META.relationships + " relationships · generation " + META.generation.slice(0, 8);
    // Code relationships first; documentation links are one click away (they can outnumber code
    // links between top-level folders and would otherwise bury them).
    for (const k of META.edge_kinds) if (!DOC_KINDS.has(k)) enabled.add(k);
    buildKindControls(); buildLegend();
    resize();
    addNodes(first.start.nodes, null, null); clearTimeout(linkTimer); edges = first.links.edges.filter(e => nodes.has(e.a) && nodes.has(e.b)); note(); side();
    computeEntry(); relayout({budget: 45, fit: true, snap: true}); // settled before the first frame; the nodes then grow out to their places
    // Draw the first frame synchronously (the window may still be hidden, where animation frames
    // do not run), then reveal the window; the layout then settles visibly.
    fit(); paint(); if (TAURI) TAURI("show_window").catch(() => {});
    // Measured from navigation start, so it includes the page's own startup, not just data.
    const took = Math.round(performance.now());
    $("meta").textContent += " · first view " + took + " ms";
    report("first view since page start", took);
    if (TAURI && window.__KORTEX_TIMING__) {
      // Diagnostic self-check: the native zoom really rescales the page, and resets.
      const w0 = innerWidth; setUiZoom(1.25, false);
      setTimeout(() => { report("zoom self-check: innerWidth " + w0 + " -> " + innerWidth + " at 125%", innerWidth); setUiZoom(1, false); }, 500);
    }
    requestAnimationFrame(() => requestAnimationFrame(() => report("first paint after load start", performance.now() - t0)));
  } catch (e) { showTab("details"); $("side").textContent = "Cannot load graph: " + (e.message || e); }
}
// Legend: what each shape, glyph and colour means.
function buildLegend() {
  const body = $("legendBody"); body.replaceChildren();
  const svg = (d, fill, extra) => { const n = "http://www.w3.org/2000/svg", e = document.createElementNS(n, "svg"); e.setAttribute("width", "18"); e.setAttribute("height", "18"); e.setAttribute("viewBox", "0 0 24 24"); for (const p of [d, extra].filter(Boolean)) { const path = document.createElementNS(n, "path"); path.setAttribute("d", p); path.setAttribute(p === d ? "fill" : "stroke", p === d ? fill : "rgba(255,255,255,.45)"); if (p !== d) { path.setAttribute("fill", "none"); path.setAttribute("stroke-width", "1.5"); } e.append(path); } return e; };
  const row = (icon, label) => { const r = el("div", undefined, "leg"); r.append(icon, el("span", label)); return r; };
  const dot = (kind) => { const s = KIND_STYLE[kind], d = el("span", s.g, "leg-dot"); d.style.background = s.c; return d; };
  body.append(el("h3", "Folders and files"));
  body.append(row(svg(ICON_D.folder, "#ff9f6a", ICON_D.folderEdge), "Folder (colour = top-level area)"));
  body.append(row(svg(ICON_D.file, "#4f8cff", ICON_D.fold), "File (colour and tag = language)"));
  // Every supported language: those in this project in full colour, the rest dimmed.
  const present = new Set(Object.keys((META && META.languages) || {}));
  body.append(el("h3", "Languages"));
  const w = el("div", undefined, "leg-langs");
  for (const l of Object.keys(LANG_STYLE).sort((x, y) => (present.has(y) - present.has(x)) || x.localeCompare(y))) {
    const here = present.has(l), c = el("span", LANG_STYLE[l][1] + " " + (LANG_NAMES[l] || l), "leg-chip" + (here ? "" : " off"));
    c.style.borderColor = LANG_STYLE[l][0]; c.style.color = LANG_STYLE[l][0]; c.dataset.tip = (LANG_NAMES[l] || l) + (here ? ": present in this project" : ": supported, not found in this project"); w.append(c);
  }
  body.append(w);
  body.append(el("h3", "Symbols (circles)"));
  for (const k of Object.keys(KIND_STYLE)) body.append(row(dot(k), KIND_STYLE[k].n));
}
// Relationship filters as colour pills: click to toggle a kind on or off.
function setPill(k, on) { const p = pills.get(k); if (!p) return; p.classList.toggle("on", on); p.setAttribute("aria-pressed", String(on)); on ? enabled.add(k) : enabled.delete(k); }
const KIND_TIP = {
  CALLS: "A function or method calls another one. The most common kind of dependency.",
  IMPORTS: "A file imports, includes or requires another file or module (import, use, require, #include).",
  INHERITS: "A class extends or derives from another class.",
  IMPLEMENTS: "A class implements an interface or trait.",
  USES_TYPE: "A symbol uses a type in its signature, fields or variables.",
  REFERENCES: "A symbol mentions another by name without calling it (a weaker link than a call).",
  READS: "Code reads a variable or field, or reads from a database table or view.",
  WRITES: "Code assigns to a variable or field, or writes to a database table (INSERT, UPDATE, DELETE).",
  CONFIGURES: "A configuration key or file points at code or a path.",
  DOCUMENTS: "A document section describes a piece of code.",
  SPECIFIES: "A requirement or specification says how a piece of code must behave.",
  MENTIONS: "A document mentions code, a path or a name in passing (weaker than Documents).",
  LINKS_TO: "A document links to another document or file in the project.",
  SATISFIES: "Code is marked as satisfying a requirement.",
  VERIFIES: "A test verifies a requirement or behaviour.",
  DEPENDS_ON: "A module or package depends on another one.",
  EXPORTS: "A module exports a symbol for others to use.",
};
const kindTip = k => KIND_TIP[k] || k + " relationships";
// Relationship filters live in a pop-out (bottom-left): click a row to show or hide that kind of line.
function buildKindControls() {
  $("kinds").replaceChildren(); pills.clear();
  for (const k of META.edge_kinds) {
    const p = el("button", undefined, "pill relrow"); p.type = "button"; p.style.setProperty("--c", ecol(k)); p.dataset.tip = kindTip(k);
    p.append(el("b", k), el("small", kindTip(k)));
    p.onclick = () => { setPill(k, !enabled.has(k)); $("docs").classList.toggle("on", [...DOC_KINDS].some(x => enabled.has(x))); filtersChanged(); };
    pills.set(k, p); $("kinds").append(p); setPill(k, enabled.has(k));
  }
  $("docs").classList.toggle("on", [...DOC_KINDS].some(x => enabled.has(x)));
}
function setAllKinds(on) { for (const k of META.edge_kinds) setPill(k, on); $("docs").classList.toggle("on", [...DOC_KINDS].some(x => enabled.has(x))); filtersChanged(); }
function setDefaultKinds() { for (const k of META.edge_kinds) setPill(k, !DOC_KINDS.has(k)); $("docs").classList.toggle("on", false); filtersChanged(); }
async function pickProject() {
  const r = await TAURI("projects"); const p = $("picker"); p.replaceChildren(el("h2", "Choose an indexed project"));
  if (!r.rows.length) p.append(el("div", "No indexed projects yet. Run kortex index in a project first.", "k"));
  for (const row of r.rows) { const b = el("button", row[1]); b.onclick = () => load(row[0]); p.append(b); }
  p.style.display = "block";
}
$("reload").onclick = () => load(REPO);
$("projects").onclick = () => TAURI ? pickProject() : null;
if (!TAURI) $("projects").style.display = "none";
(async () => {
  if (!TAURI) return load("browser");
  // The launcher injects the project before the page runs; only fall back to listing projects.
  if (window.__KORTEX_INITIAL__) return load(window.__KORTEX_INITIAL__);
  pickProject();
})();

// ---- up one level: undo the most recent opening (button, radial menu item, or Esc) ----
let expandStack = [];
const canGoUp = () => [...nodes.values()].some(n => n.ghost) || expandStack.some(levelValid);
const levelValid = l => l.startsWith("n:") ? added.has(l.slice(2)) : !!(nodes.get(l) && nodes.get(l).ghost);
const atHome = () => entry.on && !sel && !focus.on && !expandStack.some(levelValid) && !canGoUp();
function updateUp() {
  const b = $("upBtn"); if (!b) return; const hide = !META || atHome();
  b.classList.toggle("hidden", hide);
  const label = $("upLabel"); if (label) label.textContent = expandStack.some(levelValid) || sel || focus.on ? "Up one level" : "Back to top level";
}
// Collapse one opened folder/file back into its icon; if it sat inside another opened one, return to that level's focus.
function collapseLevel(id) {
  const parent = replaced.get(id) && replaced.get(id).parent; collapse(id);
  const p = parent && nodes.get(parent);
  if (p && p.ghost) setFocus(parent, [...p.kids]); else glideTo(id, 0.6);
  updateUp(); return true;
}
// Back to the first view: everything closed, nothing selected, the main entry points highlighted and in view.
async function goHome() {
  closeRadial(); clearFocus();
  if (atHome()) { fit(true); return; }
  await resetGraph(); // a fresh start view; resetGraph computes the entry points and frames them
}
function goUp() {
  const ghost = id => { const n = id && nodes.get(id); return n && n.ghost ? n : null; };
  if (focus.on && ghost(focus.root)) return collapseLevel(focus.root);
  const s = sel && nodes.get(sel); if (s && ghost(s.parent)) return collapseLevel(s.parent);
  while (expandStack.length) {
    const l = expandStack.pop();
    if (l.startsWith("n:")) { const id = l.slice(2); if (added.has(id)) { clearFocus(); hideNeighbors(id); if (nodes.has(id)) glideTo(id, 0.6); updateUp(); return true; } continue; }
    if (ghost(l)) return collapseLevel(l);
  }
  const any = [...nodes.entries()].find(([, n]) => n.ghost); if (any) return collapseLevel(any[0]);
  if (sel) { select(null); updateUp(); return true; }
  if (!atHome()) { goHome(); return true; }
  return false;
}
$("upBtn").onclick = e => { e.stopPropagation(); goUp(); };
// ---- radial menu (right-click a node): actions depend on what the node is ----
const GLYPH = {
  details: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 8h.01"/>',
  neighbours: '<circle cx="12" cy="6" r="2.2"/><circle cx="5.5" cy="18" r="2.2"/><circle cx="18.5" cy="18" r="2.2"/><path d="M12 8.2v3.3M10.7 12.5l-3.7 3.6M13.3 12.5l3.7 3.6"/>',
  unneighbours: '<circle cx="12" cy="6" r="2.2"/><circle cx="5.5" cy="18" r="2.2"/><circle cx="18.5" cy="18" r="2.2"/><path d="M12 8.2v3.3M10.7 12.5l-3.7 3.6M13.3 12.5l3.7 3.6M3 3l18 18"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  file: '<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4"/>',
  up: '<path d="M6 14l6-6 6 6M6 19h12"/>',
  focus: '<circle cx="12" cy="12" r="3"/><path d="M12 3v4M12 17v4M3 12h4M17 12h4"/>',
  copy: '<rect x="8" y="8" width="12" height="12" rx="2"/><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>',
  name: '<path d="M5 6h14M12 6v13M9 19h6"/>',
  pin: '<path d="M12 21s7-6 7-11a7 7 0 0 0-14 0c0 5 7 11 7 11z"/><circle cx="12" cy="10" r="2.5"/>',
  hide: '<path d="M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/><path d="M4 4l16 16"/>',
};
function radialItems(id) {
  const nd = nodes.get(id), d = nd.d, items = [], par = nd.parent && nodes.get(nd.parent);
  if (d.t === "x") return [
    {g: "details", label: "Used by", run: () => select(id)}, {g: "focus", label: "Focus", run: () => { select(id, true); glideTo(id, 0.7); }},
    {g: "name", label: "Copy name", run: () => copyText(d.name)}, {g: "hide", label: "Hide layer", run: () => setLayer("external", false)}];
  const abs = async () => { try { const x = await api("/api/node", {id}); return (x.info && (x.info.absolute_path || x.info.path)) || d.path || ""; } catch (e) { return d.path || ""; } };
  if (d.t === "d") items.push({g: "folder", label: "Open folder", run: () => expand(id)});
  if (d.t === "f") items.push({g: "file", label: "Show symbols", run: () => expand(id)});
  items.push({g: "details", label: "Details", run: () => select(id)});
  items.push({g: "neighbours", label: "Neighbours", run: () => showNeighbors(id)});
  if (added.has(id)) items.push({g: "unneighbours", label: "Hide added", run: () => hideNeighbors(id)});
  items.push({g: "focus", label: "Focus", run: () => { select(id, true); glideTo(id, 0.7); }});
  if (d.t === "s") {
    items.push({g: "name", label: "Copy name", run: () => copyText(d.qn || d.name)});
    items.push({g: "pin", label: "Copy location", run: async () => copyText((await abs()) + ":" + d.line)});
  } else items.push({g: "copy", label: "Copy path", run: async () => copyText(await abs())});
  items.push({g: "up", label: "Up one level", off: !canGoUp(), run: () => { if (par && par.ghost) collapseLevel(nd.parent); else goUp(); }});
  items.push({g: "hide", label: "Hide", run: () => { if (!nd.kids.size) { nodes.delete(id); if (nd.parent && nodes.has(nd.parent)) nodes.get(nd.parent).kids.delete(id); if (sel === id) { sel = null; side(); } scheduleLinks(); draw(); } else flash("Collapse it first"); }});
  return items;
}
function closeRadial() { const r = $("radial"); if (r && !r.classList.contains("hidden")) { r.classList.add("hidden"); r.replaceChildren(); $("stage").classList.remove("menu"); } }
function openRadial(id, x, y) {
  const nd = nodes.get(id); if (!nd) return; closeRadial(); $("tip").style.display = "none";
  const items = radialItems(id), ns = "http://www.w3.org/2000/svg", R0 = 60, R1 = 126, HALF = 142, svg = $("radial"), n = items.length;
  const mk = (t, a) => { const e = document.createElementNS(ns, t); for (const k in a) e.setAttribute(k, a[k]); return e; };
  const pt = (r, a) => [r * Math.cos(a), r * Math.sin(a)].map(v => v.toFixed(2));
  svg.setAttribute("viewBox", `${-HALF} ${-HALF} ${HALF * 2} ${HALF * 2}`); svg.setAttribute("width", HALF * 2); svg.setAttribute("height", HALF * 2);
  const st = $("stage").getBoundingClientRect(), cx = Math.max(HALF, Math.min(st.width - HALF, x)), cy = Math.max(HALF, Math.min(st.height - HALF, y));
  svg.style.left = cx - HALF + "px"; svg.style.top = cy - HALF + "px";
  const ring = mk("g", {class: "ring"}), seg = Math.PI * 2 / n, gap = 0.05;
  items.forEach((it, i) => {
    const a0 = -Math.PI / 2 - seg / 2 + i * seg + gap, a1 = -Math.PI / 2 - seg / 2 + (i + 1) * seg - gap, [x0, y0] = pt(R1, a0), [x1, y1] = pt(R1, a1), [x2, y2] = pt(R0, a1), [x3, y3] = pt(R0, a0);
    const g = mk("g", {class: "wedge" + (it.off ? " off" : ""), tabindex: 0, role: "menuitem", "aria-label": it.label, "aria-disabled": it.off ? "true" : "false"});
    g.append(mk("path", {class: "shape", d: `M${x0} ${y0}A${R1} ${R1} 0 0 1 ${x1} ${y1}L${x2} ${y2}A${R0} ${R0} 0 0 0 ${x3} ${y3}Z`}));
    const mid = (a0 + a1) / 2, [gx, gy] = pt((R0 + R1) / 2 - 2, mid), gl = mk("g", {class: "glyph", transform: `translate(${gx - 11} ${gy - 17}) scale(.92)`}); gl.innerHTML = GLYPH[it.g]; g.append(gl);
    const tx = mk("text", {x: gx, y: +gy + 18}); tx.textContent = it.label; g.append(tx);
    const fire = ev => { ev.stopPropagation(); if (it.off) return; closeRadial(); it.run(); };
    g.onclick = fire; g.onkeydown = ev => { if (ev.key === "Enter" || ev.key === " ") fire(ev); };
    ring.append(g);
  });
  const hub = mk("g", {class: "hub"}), name = (nd.d.t === "s" ? nd.d.name : nd.d.name || nd.d.path || "");
  hub.append(mk("rect", {x: -52, y: -12, width: 104, height: 24, rx: 12}));
  const ht = mk("text", {x: 0, y: 4.5}); ht.textContent = name.length > 15 ? name.slice(0, 14) + "…" : name; hub.append(mk("title", {}), ht); hub.firstChild.nextSibling.textContent = name;
  hub.onclick = ev => { ev.stopPropagation(); closeRadial(); };
  ring.append(hub); svg.append(ring); svg.classList.remove("hidden"); $("stage").classList.add("menu");
  const first = svg.querySelector(".wedge"); if (first) first.focus({preventScroll: true});
}
// Closes on any click elsewhere (graph, panel, toolbar, window) and on Escape.
window.addEventListener("mousedown", e => { if (!$("radial").contains(e.target)) closeRadial(); }, true);
// Esc closes whatever is open first (menu, legend, layers, tutorial, search text); with nothing open it goes up one level.
window.addEventListener("keydown", e => {
  if (e.key !== "Escape") return;
  const open = !$("radial").classList.contains("hidden") || !$("relPop").classList.contains("hidden") || !$("legendPop").classList.contains("hidden") || !$("layerPop").classList.contains("hidden")
    || (typeof tour !== "undefined" && tour.active) || document.activeElement === $("q") || $("picker").style.display === "block";
  closeRadial();
  if (!open) goUp();
}, true);
window.addEventListener("blur", closeRadial);

// ---- legend pop-out: the ? button toggles it; any click elsewhere, Esc or the button again closes it ----
function setLegend(open) { if (open && typeof setLayerPop === "function") setLayerPop(false); $("legendPop").classList.toggle("hidden", !open); $("helpBtn").setAttribute("aria-expanded", String(open)); }
$("helpBtn").onclick = e => { e.stopPropagation(); setLegend($("legendPop").classList.contains("hidden")); };
window.addEventListener("mousedown", e => { if (!$("legendPop").classList.contains("hidden") && !$("legendPop").contains(e.target) && e.target !== $("helpBtn")) setLegend(false); }, true);
window.addEventListener("keydown", e => { if (e.key === "Escape") setLegend(false); });
window.addEventListener("blur", () => setLegend(false));

// ---- layer picker (bottom-left): slides up; closes on the button, a click on the graph or anywhere else, or Esc ----
let docKindsWere = false;
const LAYER_INFO = [
  {id: "code", name: "Layer 1 · Code", color: "#6aa9ff", text: "Files, symbols and the calls, imports, reads and writes between them."},
  {id: "docs", name: "Layer 2 · Documentation", color: "#ff9f6a", text: "Documents, requirements and the links from them to code."},
  {id: "external", name: "Layer 3 · External", color: "#b9a6ff", text: "Dotted lines to the packages, built-ins and test frameworks your code reaches outside the repository.", dashed: true},
];
function buildLayerRows() {
  const box = $("layerRows"); box.replaceChildren();
  const gr = el("label", undefined, "layer"), gcb = el("input"); gcb.type = "checkbox"; gcb.checked = view.groups; gcb.onchange = () => { view.groups = gcb.checked; paint(); draw(); }; gr.dataset.tip = "Group areas: a soft coloured background behind items that belong together (same folder area). Each group has its own colour.";
  const gsw = el("span", undefined, "sw"); gsw.style.background = "linear-gradient(135deg,#7a4dff,#ff6a8b)"; const gt = el("div"); gt.append(el("b", "Group areas"), el("small", "Soft coloured backgrounds behind items from the same top-level folder."));
  gr.append(gcb, gsw, gt);
  for (const L of LAYER_INFO) {
    const row = el("label", undefined, "layer"), cb = el("input"); cb.type = "checkbox"; cb.dataset.layer = L.id; cb.checked = layers[L.id];
    cb.onchange = () => setLayer(L.id, cb.checked);
    const sw = el("span", undefined, "sw" + (L.dashed ? " dot" : "")); if (L.dashed) sw.style.color = L.color; else sw.style.background = L.color;
    const t = el("div"); t.append(el("b", L.name), el("small", L.text)); const cnt = el("small", "", "count"); cnt.dataset.count = L.id; t.append(cnt);
    row.dataset.tip = L.text; row.append(cb, sw, t); box.append(row);
  }
  box.append(gr);
}
function syncLayerUI() {
  for (const cb of document.querySelectorAll("#layerRows input")) cb.checked = layers[cb.dataset.layer];
  const c = document.querySelector('[data-count="external"]'); if (c) c.textContent = layers.external ? extCount + " external things shown" : "";
}
function setLayer(id, on) {
  layers[id] = on;
  if (id === "docs") { // documentation links come back the way they were when the layer was switched off
    if (!on) { docKindsWere = [...DOC_KINDS].some(k => enabled.has(k)); for (const k of DOC_KINDS) setPill(k, false); $("docs").classList.remove("on"); filtersChanged(); }
    else if (docKindsWere) setDocs(true);
  }
  if (id === "external") { if (on) scheduleLinks(); else { for (const k of [...nodes.keys()]) if (k.startsWith("x:")) nodes.delete(k); edges = edges.filter(e => !e.ext); extCount = 0; if (sel && sel.startsWith("x:")) { sel = null; side(); } } }
  if (sel && nodes.has(sel) && hiddenNode(nodes.get(sel))) { sel = null; side(); }
  syncLayerUI(); draw(); note();
}
function setLayerPop(open) { $("layerPop").classList.toggle("hidden", !open); $("layerBtn").setAttribute("aria-expanded", String(open)); if (open) setLegend(false); }
$("layerBtn").onclick = e => { e.stopPropagation(); setLayerPop($("layerPop").classList.contains("hidden")); };
window.addEventListener("mousedown", e => { if (!$("layerPop").classList.contains("hidden") && !$("layerPop").contains(e.target) && e.target !== $("layerBtn") && !$("layerBtn").contains(e.target)) setLayerPop(false); }, true);
window.addEventListener("keydown", e => { if (e.key === "Escape") setLayerPop(false); });
window.addEventListener("blur", () => setLayerPop(false));
buildLayerRows();

$("focusChip").onclick = clearFocus;

$("homeBtn").onclick = e => { e.stopPropagation(); goHome(); };

// ---- relationships pop-out (bottom-left, above the layers button) ----
function setRelPop(open) {
  $("relPop").classList.toggle("hidden", !open); $("relBtn").setAttribute("aria-expanded", String(open));
  if (open) { setLayerPop(false); setLegend(false); }
}
$("relBtn").onclick = e => { e.stopPropagation(); setRelPop($("relPop").classList.contains("hidden")); };
$("relAll").onclick = () => setAllKinds(true); $("relNone").onclick = () => setAllKinds(false); $("relDefault").onclick = setDefaultKinds;
window.addEventListener("mousedown", e => { if (!$("relPop").classList.contains("hidden") && !$("relPop").contains(e.target) && !$("relBtn").contains(e.target)) setRelPop(false); }, true);
window.addEventListener("keydown", e => { if (e.key === "Escape") setRelPop(false); });
window.addEventListener("blur", () => setRelPop(false));
// opening another pop-out closes this one
{ const l = setLayerPop, g = setLegend; setLayerPop = open => { if (open) setRelPop(false); return l(open); }; setLegend = open => { if (open) setRelPop(false); return g(open); }; }

// ---- screenshot of the graph as drawn right now ----
const projectSlug = () => String((META && META.name) || projectTitle || "project").replace(/[^A-Za-z0-9]+/g, "_").replace(/^_+|_+$/g, "") || "project";
const fileStamp = () => { const p = new Date(), z = n => String(n).padStart(2, "0"); return z(p.getFullYear() % 100) + z(p.getMonth() + 1) + z(p.getDate()) + "-" + z(p.getHours()) + z(p.getMinutes()); };
const shotName = () => "kortex-" + projectSlug() + "-" + fileStamp() + ".png";
// Copy exactly what is on the canvas right now onto an opaque background.
function snapshotCanvas() {
  paint(); // draw the current state synchronously, then copy exactly what is on the canvas
  const out = document.createElement("canvas"); out.width = cv.width; out.height = cv.height;
  const g = out.getContext("2d"); g.fillStyle = getComputedStyle($("stage")).backgroundColor && getComputedStyle($("stage")).backgroundColor !== "rgba(0, 0, 0, 0)" ? getComputedStyle($("stage")).backgroundColor : "#0f1218";
  g.fillRect(0, 0, out.width, out.height); g.drawImage(cv, 0, 0);
  return out;
}
// Hand a finished file to the user: the desktop app saves it into Downloads, a browser downloads it.
async function deliverFile(name, bytes, mime, command, what) {
  if (TAURI) {
    let bin = ""; for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
    try { const path = await TAURI(command, {name, data: btoa(bin)}); flash(what + " saved: " + path); return path; } catch (e) { flash("Could not save the " + what.toLowerCase() + ": " + (e.message || e)); }
  } else {
    const a = document.createElement("a"); a.href = URL.createObjectURL(new Blob([bytes], {type: mime})); a.download = name; document.body.append(a); a.click(); a.remove(); setTimeout(() => URL.revokeObjectURL(a.href), 4000); flash(what + ": " + name);
    return name;
  }
}
async function takeScreenshot() {
  const out = snapshotCanvas();
  const blob = await new Promise(res => out.toBlob(res, "image/png")); if (!blob) { flash("Could not create the screenshot"); return; }
  await deliverFile(shotName(), new Uint8Array(await blob.arrayBuffer()), "image/png", "save_png", "Screenshot");
}
$("shotBtn").onclick = takeScreenshot;

// ---- tooltips: any element with data-tip explains itself on hover ----
(() => {
  const tip = $("uiTip"); let timer = 0, current = null;
  const hide = () => { clearTimeout(timer); current = null; tip.classList.remove("show"); };
  const show = el => {
    tip.textContent = el.dataset.tip; tip.classList.add("show");
    const r = el.getBoundingClientRect(), w = tip.offsetWidth, h = tip.offsetHeight, m = 8;
    let x = r.left + r.width / 2 - w / 2, y = r.bottom + 8;
    if (r.left < 120 && r.top > innerHeight * 0.4) { x = r.right + 10; y = r.top + r.height / 2 - h / 2; } // bottom-left controls: to the right
    else if (y + h > innerHeight - m) y = r.top - h - 8;
    tip.style.left = Math.max(m, Math.min(innerWidth - w - m, x)) + "px"; tip.style.top = Math.max(m, Math.min(innerHeight - h - m, y)) + "px";
  };
  document.addEventListener("mouseover", e => {
    const t = e.target.closest && e.target.closest("[data-tip]"); if (t === current) return; hide();
    if (t) { current = t; timer = setTimeout(() => show(t), 350); }
  });
  document.addEventListener("mousedown", hide, true); document.addEventListener("scroll", hide, true); window.addEventListener("blur", hide);
})();
// Turn title attributes into the styled tooltips (keeping an accessible name).
function tipify(root) {
  for (const t of (root || document).querySelectorAll("#app [title], #app [data-tip]")) {
    if (t.title) { if (!t.dataset.tip) t.dataset.tip = t.title; if (!t.getAttribute("aria-label") && !t.textContent.trim()) t.setAttribute("aria-label", t.title); t.removeAttribute("title"); }
  }
}
tipify();

// ---- export the current view as a PDF, and a Markdown report of the whole project ----
// A small self-contained PDF 1.4 writer: built-in Helvetica (WinAnsi), a JPEG of the canvas (DCTDecode), no libraries.
const PDF_WIN = {"\u20ac": 128, "\u2026": 133, "\u2018": 145, "\u2019": 146, "\u201c": 147, "\u201d": 148, "\u2022": 149, "\u2013": 150, "\u2014": 151, "\u2192": null};
function pdfBytes(str) { // text -> WinAnsi byte codes; anything we cannot show becomes '?'
  const out = [];
  for (const ch of String(str)) {
    const c = ch.codePointAt(0);
    if (ch === "\u2192") { out.push(45, 62); continue; }
    if (ch in PDF_WIN) { out.push(PDF_WIN[ch]); continue; }
    if (c < 32 || c === 127) out.push(32); else if (c < 127 || (c >= 160 && c <= 255)) out.push(c); else out.push(63);
  }
  return out;
}
function pdfText(str) { let s = "("; for (const b of pdfBytes(str)) s += b === 40 || b === 41 || b === 92 ? "\\" + String.fromCharCode(b) : b < 32 || b > 126 ? "\\" + b.toString(8).padStart(3, "0") : String.fromCharCode(b); return s + ")"; }
function pdfWidth(str, size, bold) { // approximate Helvetica advance widths, good enough for wrapping
  let w = 0; for (const ch of String(str)) w += /[ijl.,:;'|!\u2019()\[\] ftI]/.test(ch) ? 0.28 : /[mwMW@]/.test(ch) ? 0.82 : /[A-Z0-9#%&$]/.test(ch) ? 0.64 : 0.52;
  return w * size * (bold ? 1.06 : 1);
}
function pdfWrap(str, size, width, bold) {
  const lines = []; let cur = "";
  for (let word of String(str).split(/\s+/).filter(Boolean)) {
    while (pdfWidth(word, size, bold) > width) { // a single long token (a path): break it
      let k = word.length; while (k > 1 && pdfWidth(word.slice(0, k), size, bold) > width) k--;
      if (cur) { lines.push(cur); cur = ""; } lines.push(word.slice(0, k)); word = word.slice(k);
    }
    const t = cur ? cur + " " + word : word;
    if (pdfWidth(t, size, bold) > width && cur) { lines.push(cur); cur = word; } else cur = t;
  }
  if (cur) lines.push(cur); return lines.length ? lines : [""];
}
const hexRgb = h => { const m = /^#?([0-9a-f]{6})$/i.exec(h || ""); const v = m ? parseInt(m[1], 16) : 0x8a94a8; return [(v >> 16 & 255) / 255, (v >> 8 & 255) / 255, (v & 255) / 255]; };
class PdfDoc {
  constructor(title) { this.title = title; this.pages = []; this.W = 595; this.H = 842; this.M = 40; this.jpeg = null; this.addPage(); }
  addPage() { this.cur = {ops: [], img: false}; this.pages.push(this.cur); this.y = this.H - this.M; }
  need(h) { if (this.y - h < this.M + 14) this.addPage(); }
  text(x, y, s, size, bold, rgb) { const c = rgb || [0.1, 0.12, 0.16]; this.cur.ops.push(`BT ${c.map(v => v.toFixed(3)).join(" ")} rg /F${bold ? 2 : 1} ${size} Tf ${x.toFixed(2)} ${y.toFixed(2)} Td ${pdfText(s)} Tj ET`); }
  rect(x, y, w, h, rgb) { this.cur.ops.push(`${rgb.map(v => v.toFixed(3)).join(" ")} rg ${x.toFixed(2)} ${y.toFixed(2)} ${w.toFixed(2)} ${h.toFixed(2)} re f`); }
  line(s, size, bold, rgb, indent) { // one text line at the cursor, with page breaks
    const lh = size * 1.35; this.need(lh); this.y -= lh; this.text(this.M + (indent || 0), this.y + size * 0.28, s, size, bold, rgb);
  }
  para(s, size, bold, rgb, indent) { for (const l of pdfWrap(s, size, this.W - 2 * this.M - (indent || 0), bold)) this.line(l, size, bold, rgb, indent); }
  heading(s) { this.need(40); this.y -= 8; this.line(s, 13, true, [0.12, 0.25, 0.55]); this.rect(this.M, this.y - 2, this.W - 2 * this.M, 0.6, [0.75, 0.78, 0.84]); this.y -= 4; }
  image(jpeg, x, y, w, h) { this.jpeg = jpeg; this.cur.img = true; this.cur.ops.push(`q ${w.toFixed(2)} 0 0 ${h.toFixed(2)} ${x.toFixed(2)} ${y.toFixed(2)} cm /Im0 Do Q`); }
  finish() {
    const parts = [], offsets = []; let len = 0;
    const put = s => { const b = new Uint8Array(s.length); for (let i = 0; i < s.length; i++) b[i] = s.charCodeAt(i) & 255; parts.push(b); len += b.length; };
    const putRaw = b => { parts.push(b); len += b.length; };
    const first = this.jpeg ? 6 : 5, n = first - 1 + this.pages.length * 2, kids = this.pages.map((_, i) => `${first + i * 2} 0 R`).join(" ");
    const obj = (id, body) => { offsets[id] = len; put(`${id} 0 obj\n${body}\nendobj\n`); };
    put("%PDF-1.4\n%\xe2\xe3\xcf\xd3\n");
    obj(1, "<< /Type /Catalog /Pages 2 0 R >>");
    obj(2, `<< /Type /Pages /Kids [${kids}] /Count ${this.pages.length} >>`);
    obj(3, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>");
    obj(4, "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>");
    if (this.jpeg) {
      offsets[5] = len; put(`5 0 obj\n<< /Type /XObject /Subtype /Image /Width ${this.jpeg.w} /Height ${this.jpeg.h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${this.jpeg.bytes.length} >>\nstream\n`);
      putRaw(this.jpeg.bytes); put("\nendstream\nendobj\n");
    }
    this.pages.forEach((pg, i) => {
      const id = first + i * 2, ops = pg.ops.join("\n") + `\nBT 0.5 0.5 0.55 rg /F1 8 Tf ${this.M} 24 Td ${pdfText("Kortex - " + this.title + " - page " + (i + 1) + " of " + this.pages.length)} Tj ET`;
      obj(id, `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${this.W} ${this.H}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >>${pg.img ? " /XObject << /Im0 5 0 R >>" : ""} >> /Contents ${id + 1} 0 R >>`);
      obj(id + 1, `<< /Length ${ops.length} >>\nstream\n${ops}\nendstream`);
    });
    const info = n + 1; obj(info, `<< /Title ${pdfText(this.title)} /Producer (Kortex) /Creator (Kortex graph explorer) >>`);
    const xref = len; put(`xref\n0 ${info + 1}\n0000000000 65535 f \n`);
    for (let i = 1; i <= info; i++) put(String(offsets[i]).padStart(10, "0") + " 00000 n \n");
    put(`trailer\n<< /Size ${info + 1} /Root 1 0 R /Info ${info} 0 R >>\nstartxref\n${xref}\n%%EOF\n`);
    const out = new Uint8Array(len); let at = 0; for (const b of parts) { out.set(b, at); at += b.length; } return out;
  }
}
const nodeName = d => d.t === "s" ? (d.qn || d.name) : (d.path || d.name);
const nodeType = d => d.t === "d" ? "Folder" : d.t === "f" ? "File" : d.t === "x" ? "External" : ((KIND_STYLE[d.kind] && KIND_STYLE[d.kind].n) || d.kind || "Symbol");
// What the current view shows: the visible nodes and the relationships between them (named, not ids).
function viewContents() {
  const live = [...nodes.entries()].filter(([, n]) => !n.ghost && !n.wait && !hiddenNode(n));
  const ids = new Set(live.map(([id]) => id)), rels = [];
  for (const e of edges) {
    if (!ids.has(e.a) || !ids.has(e.b)) continue; const ks = enabledKinds(e); if (!ks.length) continue;
    rels.push({a: e.a, b: e.b, from: nodeName(nodes.get(e.a).d), to: nodeName(nodes.get(e.b).d), kinds: ks.map(k => [META.edge_kinds[k[0]], k[1]]), n: ks.reduce((t, k) => t + k[1], 0)});
  }
  rels.sort((x, y) => y.n - x.n);
  return {nodes: live.map(([id, n]) => ({id, d: n.d, name: nodeName(n.d), type: nodeType(n.d)})).sort((x, y) => x.name.localeCompare(y.name)), rels};
}
async function buildViewPdf() {
  const out = snapshotCanvas(), url = out.toDataURL("image/jpeg", 0.9), bin = atob(url.slice(url.indexOf(",") + 1)), jb = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) jb[i] = bin.charCodeAt(i);
  const name = (META && META.name) || projectTitle || "project", now = new Date(), v = viewContents(), doc = new PdfDoc("Kortex view of " + name);
  const grey = [0.4, 0.43, 0.5], W = doc.W - 2 * doc.M;
  doc.line("KORTEX CODE INTELLIGENCE", 9, true, [0.3, 0.45, 0.8]);
  doc.line(name, 24, true); doc.y -= 2;
  doc.line("View export, " + now.toISOString().slice(0, 10) + " " + now.toTimeString().slice(0, 5) + (META && META.generation ? ", index generation " + String(META.generation).slice(0, 12) : ""), 10, false, grey);
  doc.line((mode3d ? "3D" : "2D") + " view: " + v.nodes.length + " nodes and " + v.rels.length + " relationships shown" + (META ? ". Whole project: " + META.files + " files, " + META.symbols + " symbols, " + META.relationships + " relationships." : "."), 10, false, grey);
  doc.y -= 8;
  const ih = Math.min(W * out.height / out.width, 400), iw = ih * out.width / out.height; doc.need(ih);
  doc.rect(doc.M, doc.y - ih, iw, ih, [0.06, 0.07, 0.09]); doc.image({bytes: jb, w: out.width, h: out.height}, doc.M, doc.y - ih, iw, ih); doc.y -= ih + 6;
  // legend: node types present in the view and the relationship kinds drawn
  doc.heading("Legend");
  const types = new Map(); for (const n of v.nodes) { const d = n.d; const col = d.t === "d" ? "#ff9f6a" : d.t === "f" ? "#4f8cff" : d.t === "x" ? "#8a94a8" : (KIND_STYLE[d.kind] ? KIND_STYLE[d.kind].c : "#8a94a8"); const t = types.get(n.type) || {c: col, n: 0}; t.n++; types.set(n.type, t); }
  const rk = new Map(); for (const r of v.rels) for (const [k, c] of r.kinds) rk.set(k, (rk.get(k) || 0) + c);
  const swatch = (rgb, label) => { doc.need(14); doc.rect(doc.M + 2, doc.y - 12, 8, 8, rgb); doc.line(label, 9.5, false, undefined, 16); };
  doc.line("Nodes", 10, true);
  for (const [t, o] of [...types].sort((a, b) => b[1].n - a[1].n)) swatch(hexRgb(o.c), t + " (" + o.n + ")");
  doc.line("Relationships (line colour)", 10, true);
  for (const [k, c] of [...rk].sort((a, b) => b[1] - a[1])) swatch(hexRgb(EDGE_COL[k] || "#8a94a8"), k + " (" + c + ")");
  if (!rk.size) doc.line("No relationships are shown in this view.", 9.5, false, grey, 16);
  const sd = sel && nodes.has(sel) ? nodes.get(sel).d : null;
  if (sd) {
    doc.heading("Selected item");
    doc.para(nodeName(sd), 11, true); doc.line("Type: " + nodeType(sd), 10);
    if (sd.path) doc.para("Path: " + sd.path + (sd.t === "s" && sd.line ? ":" + sd.line : ""), 10, false, undefined, 0);
    if (sd.lang) doc.line("Language: " + sd.lang, 10);
    const counts = []; if (sd.files !== undefined) counts.push(sd.files + " files"); if (sd.symbols !== undefined) counts.push(sd.symbols + " symbols"); if (sd.deg !== undefined) counts.push(sd.deg + " relationships");
    if (counts.length) doc.line("Counts: " + counts.join(", "), 10);
    if (sd.sig) doc.para("Signature: " + sd.sig, 9.5, false, grey);
    const conn = v.rels.filter(r => r.a === sel || r.b === sel);
    doc.line("Connections in this view: " + conn.length, 10, true);
    for (const r of conn.slice(0, 60)) doc.para((r.a === sel ? "-> " + r.to : "<- " + r.from) + "   [" + r.kinds.map(k => k[0] + " x" + k[1]).join(", ") + "]", 9.5, false, undefined, 10);
    if (conn.length > 60) doc.line("... and " + (conn.length - 60) + " more", 9.5, false, grey, 10);
  }
  doc.heading("Visible nodes (" + v.nodes.length + ")");
  for (const n of v.nodes.slice(0, 800)) doc.para(n.type + ": " + n.name, 9, false, undefined, 6);
  if (v.nodes.length > 800) doc.line("... and " + (v.nodes.length - 800) + " more", 9, false, grey, 6);
  doc.heading("Visible relationships (" + v.rels.length + ")");
  for (const r of v.rels.slice(0, 1000)) doc.para(r.from + "  ->  " + r.to + "   [" + r.kinds.map(k => k[0] + " x" + k[1]).join(", ") + "]", 9, false, undefined, 6);
  if (v.rels.length > 1000) doc.line("... and " + (v.rels.length - 1000) + " more", 9, false, grey, 6);
  if (!v.rels.length) doc.line("None. Turn relationship kinds on in the relationships menu to see them.", 9, false, grey, 6);
  return doc.finish();
}
async function exportPdf() {
  flash("Creating the PDF...");
  try { await deliverFile("kortex-" + projectSlug() + "-" + fileStamp() + ".pdf", await buildViewPdf(), "application/pdf", "save_pdf", "PDF"); } catch (e) { flash("Could not create the PDF: " + (e.message || e)); }
}
async function createReport() {
  flash("Creating the report (reads the whole index summary)...");
  try {
    const r = await api("/api/report"), bytes = new TextEncoder().encode(r.markdown);
    await deliverFile("kortex-" + projectSlug() + "-report-" + fileStamp() + ".md", bytes, "text/markdown", "save_report", "Report");
  } catch (e) { flash("Could not create the report: " + (e.message || e)); }
}
