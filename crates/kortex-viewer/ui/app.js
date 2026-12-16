"use strict";
const KEY = new URLSearchParams(location.search).get("k") || "";
const TAURI = window.__TAURI__ && window.__TAURI__.core ? window.__TAURI__.core.invoke : null;
let REPO = null;
const $ = id => document.getElementById(id);
const PAL = ["#6aa9ff","#ff9f6a","#7ddc8a","#e07be0","#f2d45c","#5fd6d6","#ff6a8b","#a68bff","#b0c25a","#d49a6a","#6ac2a0","#c0c7d8"];
const hash = s => { let h = 2166136261; for (let i = 0; i < s.length; i++) { h ^= s.charCodeAt(i); h = Math.imul(h, 16777619); } return h >>> 0; };
const colorOf = s => PAL[hash(s || "") % PAL.length];
const EDGE_COL = {CALLS:"#6aa9ff",IMPORTS:"#7ddc8a",INHERITS:"#e07be0",IMPLEMENTS:"#c58bff",USES_TYPE:"#f2d45c",REFERENCES:"#8a94a8",READS:"#5fd6d6",WRITES:"#ff6a8b",DOCUMENTS:"#ff9f6a",SPECIFIES:"#ffb36a",MENTIONS:"#9a8a6a",LINKS_TO:"#d49a6a",CONFIGURES:"#b0c25a",SATISFIES:"#6ac2a0",VERIFIES:"#4ad66a",TESTS:"#4ad66a"};
const ecol = k => EDGE_COL[k] || "#8a94a8";
let detailFor = {id:null, d:null};
let META = null, nodes = new Map(), replaced = new Map(), added = new Map(), edges = [], sel = null, hover = null, matches = new Set();
let cam = {x:0,y:0,k:1}, enabled = new Set(), heat = 0, linkTimer = 0, busyCount = 0;
const cv = $("c"), ctx = cv.getContext("2d");

// One protocol, two transports: Tauri IPC in the desktop app, same-origin fetch in the browser.
async function api(path, params, body) {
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
function busy(d) { busyCount += d; $("busy").style.display = busyCount > 0 ? "block" : "none"; }

function addNodes(list, near, parent) {
  let n = 0;
  for (const d of list) {
    if (nodes.has(d.id)) continue;
    const j = () => (Math.random() - 0.5) * 80;
    const base = near || {x:0, y:0};
    const ring = near ? 0 : 160 + 6 * list.length;
    const a = (hash(d.id) % 628) / 100;
    nodes.set(d.id, {d, x:base.x + (near ? j() : Math.cos(a) * ring), y:base.y + (near ? j() : Math.sin(a) * ring), vx:0, vy:0, parent:parent || null, kids:new Set(), r:radius(d)});
    if (parent && nodes.has(parent)) nodes.get(parent).kids.add(d.id);
    n++;
  }
  if (n) { heat = Math.max(heat, 150); requestAnimationFrame(tick); scheduleLinks(); }
  return n;
}
function radius(d) { return d.t === "d" ? 7 + Math.min(14, Math.sqrt(d.files || 1)) : d.t === "f" ? 4 + Math.min(8, Math.sqrt(d.deg || 0)) : 3 + Math.min(9, Math.sqrt(d.deg || 0) * 1.2); }
function removeNode(id) {
  const nd = nodes.get(id); if (!nd) return;
  for (const k of [...nd.kids]) removeNode(k);
  nodes.delete(id); if (sel === id) sel = null;
}
function scheduleLinks() { clearTimeout(linkTimer); linkTimer = setTimeout(refreshLinks, 120); }
async function refreshLinks() {
  const r = await api("/api/links", {}, {ids:[...nodes.keys()]});
  edges = r.edges.filter(e => nodes.has(e.a) && nodes.has(e.b)); draw(); note();
}
function note() { $("note").textContent = nodes.size + " nodes · " + edges.length + " links shown of " + META.files + " files / " + META.symbols + " symbols"; }

async function expand(id) {
  const nd = nodes.get(id); if (!nd) return;
  if (nd.d.t === "s") return showNeighbors(id);
  const r = await api("/api/children", {id});
  if (!r.nodes.length) { flash(id + " has nothing to expand"); return; }
  replaced.set(id, {d:nd.d, parent:nd.parent});
  const at = {x:nd.x, y:nd.y}, parent = nd.parent;
  nodes.delete(id); if (parent && nodes.has(parent)) nodes.get(parent).kids.delete(id);
  addNodes(r.nodes, at, id);
  // Children hang from a ghost entry so collapse can find them.
  const ghost = {d:nd.d, x:at.x, y:at.y, vx:0, vy:0, parent, kids:new Set(r.nodes.map(c => c.id)), r:0, ghost:true};
  nodes.set(id, ghost); ghost.hidden = true;
  if (r.total > r.shown) flash(r.shown + " of " + r.total + " shown — use search to reach the rest");
  if (sel === id) sel = null; side();
}
function collapse(id) {
  const g = nodes.get(id); if (!g || !g.ghost) return;
  let x = 0, y = 0, n = 0;
  for (const k of [...g.kids]) { const c = nodes.get(k); if (c) { x += c.x; y += c.y; n++; } removeNode(k); }
  const info = replaced.get(id); replaced.delete(id); nodes.delete(id);
  const nd = {d:info.d, x:n ? x / n : g.x, y:n ? y / n : g.y, vx:0, vy:0, parent:info.parent, kids:new Set(), r:radius(info.d)};
  nodes.set(id, nd); if (info.parent && nodes.has(info.parent)) nodes.get(info.parent).kids.add(id);
  heat = 80; requestAnimationFrame(tick); scheduleLinks(); select(id);
}
async function showNeighbors(id) {
  const nd = nodes.get(id); if (!nd) return;
  const r = await api("/api/neighbors", {id});
  const fresh = r.nodes.filter(n => !nodes.has(n.id)), list = [];
  addNodes(fresh, {x:nd.x, y:nd.y}, null); for (const n of fresh) list.push(n.id);
  added.set(id, (added.get(id) || []).concat(list));
  flash(r.nodes.length + " neighbours" + (r.total > r.nodes.length ? " of " + r.total + " (strongest shown)" : "") + ", " + fresh.length + " new");
  side();
}
function hideNeighbors(id) { for (const k of added.get(id) || []) { const n = nodes.get(k); if (n && !n.kids.size) nodes.delete(k); } added.delete(id); scheduleLinks(); side(); }
function flash(t) { $("note").textContent = t; setTimeout(note, 4000); }

async function reveal(id, data) {
  const r = await api("/api/locate", {id});
  for (const open of r.open) { if (nodes.has(open) && !nodes.get(open).ghost) await expand(open); }
  if (!nodes.has(id) && data) { const anchor = nodes.get("f:" + data.path) || nodes.get(r.open[r.open.length - 1]); addNodes([data], anchor, null); }
  if (nodes.has(id)) { select(id); center(id); }
}
function center(id) { const n = nodes.get(id); if (n) { cam.x = -n.x * cam.k; cam.y = -n.y * cam.k; draw(); } }

// ---- layout ----
function step(alpha) {
  const list = [...nodes.values()].filter(n => !n.ghost), cell = 90, grid = new Map();
  list.forEach((a, i) => { const key = Math.floor(a.x / cell) + "," + Math.floor(a.y / cell); (grid.get(key) || grid.set(key, []).get(key)).push(i); });
  list.forEach((a, i) => {
    const gx = Math.floor(a.x / cell), gy = Math.floor(a.y / cell);
    for (let dx = -1; dx <= 1; dx++) for (let dy = -1; dy <= 1; dy++) {
      const c = grid.get((gx + dx) + "," + (gy + dy)); if (!c) continue;
      for (const j of c) {
        if (j <= i) continue;
        const b = list[j]; let rx = a.x - b.x, ry = a.y - b.y; const d2 = rx * rx + ry * ry + 0.01;
        if (d2 > cell * cell * 4) continue;
        const f = (900 * alpha) / d2; rx *= f; ry *= f; a.vx += rx; a.vy += ry; b.vx -= rx; b.vy -= ry;
      }
    }
  });
  for (const e of edges) {
    const a = nodes.get(e.a), b = nodes.get(e.b); if (!a || !b) continue;
    const rx = b.x - a.x, ry = b.y - a.y, d = Math.sqrt(rx * rx + ry * ry) + 0.01, f = (d - 70) * 0.015 * alpha * Math.min(3, 1 + Math.log2(e.n));
    a.vx += rx / d * f; a.vy += ry / d * f; b.vx -= rx / d * f; b.vy -= ry / d * f;
  }
  for (const a of list) { a.vx -= a.x * 0.0015 * alpha; a.vy -= a.y * 0.0015 * alpha; a.x += Math.max(-30, Math.min(30, a.vx)); a.y += Math.max(-30, Math.min(30, a.vy)); a.vx *= 0.6; a.vy *= 0.6; }
}
function tick() {
  if (heat <= 0) return;
  const alpha = Math.max(0.05, Math.min(1, heat / 150));
  for (let i = 0; i < 3 && heat > 0; i++, heat--) step(alpha);
  draw(); if (heat > 0) requestAnimationFrame(tick);
}
function resize() { const r = cv.getBoundingClientRect(), dpr = window.devicePixelRatio || 1; cv.width = Math.max(1, r.width * dpr); cv.height = Math.max(1, r.height * dpr); ctx.setTransform(dpr, 0, 0, dpr, 0, 0); draw(); }
function fit() {
  const list = [...nodes.values()].filter(n => !n.ghost); if (!list.length) return;
  let x0 = 1e9, y0 = 1e9, x1 = -1e9, y1 = -1e9;
  for (const a of list) { x0 = Math.min(x0, a.x); y0 = Math.min(y0, a.y); x1 = Math.max(x1, a.x); y1 = Math.max(y1, a.y); }
  const r = cv.getBoundingClientRect();
  cam.k = Math.min((r.width - 80) / Math.max(1, x1 - x0), (r.height - 80) / Math.max(1, y1 - y0), 3);
  cam.x = -((x0 + x1) / 2) * cam.k; cam.y = -((y0 + y1) / 2) * cam.k; draw();
}
const sx = x => x * cam.k + cv.getBoundingClientRect().width / 2 + cam.x, sy = y => y * cam.k + cv.getBoundingClientRect().height / 2 + cam.y;
function nodeColor(d) { return d.t === "d" ? colorOf(d.path.split("/")[0]) : d.t === "f" ? colorOf(d.lang) : colorOf(d.kind); }
function draw() {
  const r = cv.getBoundingClientRect(); ctx.clearRect(0, 0, r.width, r.height);
  const nbr = new Set(); if (sel) { nbr.add(sel); for (const e of edges) { if (e.a === sel) nbr.add(e.b); if (e.b === sel) nbr.add(e.a); } }
  for (const e of edges) {
    const a = nodes.get(e.a), b = nodes.get(e.b); if (!a || !b || a.ghost || b.ghost) continue;
    const ks = e.kinds.filter(k => enabled.has(META.edge_kinds[k[0]])); if (!ks.length) continue;
    const hot = sel && (e.a === sel || e.b === sel);
    ctx.globalAlpha = sel && !hot ? 0.05 : hot ? 0.95 : e.inferred ? 0.2 : 0.38;
    ctx.strokeStyle = ecol(META.edge_kinds[ks[0][0]]); ctx.lineWidth = Math.min(5, 1 + Math.log2(e.n) * 0.6);
    ctx.beginPath(); ctx.moveTo(sx(a.x), sy(a.y)); ctx.lineTo(sx(b.x), sy(b.y)); ctx.stroke();
  }
  ctx.lineWidth = 1;
  for (const [id, nd] of nodes) {
    if (nd.ghost) continue;
    const x = sx(nd.x), y = sy(nd.y); if (x < -30 || y < -30 || x > r.width + 30 || y > r.height + 30) continue;
    const dim = sel && !nbr.has(id), rad = Math.max(2.5, nd.r * Math.min(1.6, Math.max(0.7, cam.k)));
    ctx.globalAlpha = dim ? 0.15 : 1; ctx.fillStyle = nodeColor(nd.d);
    ctx.beginPath(); if (nd.d.t === "d") ctx.rect(x - rad, y - rad, rad * 2, rad * 2); else ctx.arc(x, y, rad, 0, 6.283); ctx.fill();
    if (id === sel || matches.has(id)) { ctx.strokeStyle = "#fff"; ctx.lineWidth = 2; ctx.stroke(); ctx.lineWidth = 1; }
    const showLabel = !dim && (nd.d.t === "d" || id === sel || id === hover || matches.has(id) || nbr.has(id) || cam.k > 1.4 || nodes.size < 60);
    if (showLabel) { ctx.globalAlpha = 1; ctx.fillStyle = "#dfe5f1"; ctx.font = "11px system-ui"; ctx.fillText(nd.d.name, x + rad + 3, y + 3); }
  }
  ctx.globalAlpha = 1;
}
function pick(px, py) {
  let best = null, bd = 1e9;
  for (const [id, nd] of nodes) { if (nd.ghost) continue; const dx = sx(nd.x) - px, dy = sy(nd.y) - py, d = dx * dx + dy * dy, rr = Math.max(7, nd.r * cam.k + 3); if (d < rr * rr && d < bd) { bd = d; best = id; } }
  return best;
}
// ---- details ----
function el(tag, text, cls) { const e = document.createElement(tag); if (text !== undefined) e.textContent = text; if (cls) e.className = cls; return e; }
function btn(label, fn) { const b = el("button", label); b.onclick = fn; return b; }
async function select(id) {
  sel = id; draw(); side();
  if (!id) return;
  try { const d = await api("/api/node", {id, source:"1"}); detailFor = {id, d}; if (sel === id) side(d); } catch (e) { flash(String(e.message || e)); }
}
function side(detail) {
  const s = $("side"); s.replaceChildren();
  if (!sel || !nodes.has(sel)) { s.append(el("div", "Start from the modules shown, double-click (or Expand) to open one, search to jump anywhere. Squares are folders, small circles files and symbols.", "k")); return; }
  if (!detail && detailFor.id === sel) detail = detailFor.d;
  const nd = nodes.get(sel), d = nd.d;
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
  for (const [label, m] of [["Outgoing", detail.outgoing], ["Incoming", detail.incoming]]) {
    if (m && Object.keys(m).length) { s.append(el("h3", label)); s.append(el("div", Object.entries(m).map(([k, v]) => k + " " + v).join(" · "), "k")); }
  }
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
let searchTimer = 0;
$("q").oninput = () => { clearTimeout(searchTimer); searchTimer = setTimeout(runSearch, 200); };
async function runSearch() {
  const q = $("q").value.trim(); matches = new Set();
  if (!q) { draw(); side(); return; }
  const r = await api("/api/search", {q});
  for (const n of r.nodes) if (nodes.has(n.id)) matches.add(n.id);
  const s = $("side"); s.replaceChildren(); s.append(el("h2", r.total + " matches" + (r.total > r.nodes.length ? " (best " + r.nodes.length + ")" : "")));
  const ul = el("ul");
  for (const n of r.nodes) { const li = el("li", (n.t === "s" ? n.kind + " " + (n.qn || n.name) : n.path) + (n.t === "s" ? "  " + n.path + ":" + n.line : "")); li.onclick = () => reveal(n.id, n); ul.append(li); }
  s.append(ul); draw();
}
$("q").onkeydown = e => { if (e.key === "Enter") { const first = document.querySelector("#side li"); if (first) first.click(); } };
// ---- wiring ----
$("fit").onclick = fit;
$("reset").onclick = async () => { nodes.clear(); replaced.clear(); added.clear(); edges = []; sel = null; matches = new Set(); const st = await api("/api/start"); addNodes(st.nodes, null, null); setTimeout(fit, 700); side(); };
let drag = null;
cv.onmousedown = e => { drag = {x:e.clientX, y:e.clientY, cx:cam.x, cy:cam.y, moved:false}; cv.classList.add("drag"); };
window.onmouseup = e => { if (drag && !drag.moved) { const r = cv.getBoundingClientRect(); select(pick(e.clientX - r.left, e.clientY - r.top)); } drag = null; cv.classList.remove("drag"); };
cv.ondblclick = e => { const r = cv.getBoundingClientRect(), id = pick(e.clientX - r.left, e.clientY - r.top); if (id) { const nd = nodes.get(id); if (nd.ghost) collapse(id); else expand(id); } };
window.onmousemove = e => {
  const r = cv.getBoundingClientRect();
  if (drag) { const dx = e.clientX - drag.x, dy = e.clientY - drag.y; if (Math.abs(dx) + Math.abs(dy) > 3) drag.moved = true; cam.x = drag.cx + dx; cam.y = drag.cy + dy; draw(); return; }
  const h = pick(e.clientX - r.left, e.clientY - r.top), tip = $("tip");
  if (h !== hover) { hover = h; draw(); }
  if (h) { const d = nodes.get(h).d; tip.style.display = "block"; tip.style.left = (e.clientX - r.left + 12) + "px"; tip.style.top = (e.clientY - r.top + 12) + "px"; tip.textContent = d.t === "s" ? d.kind + " " + (d.qn || d.name) : d.path || d.name; } else tip.style.display = "none";
};
cv.addEventListener("wheel", e => { e.preventDefault(); const r = cv.getBoundingClientRect(), f = Math.exp(-e.deltaY * 0.0015), px = e.clientX - r.left - r.width / 2, py = e.clientY - r.top - r.height / 2; cam.x = px - (px - cam.x) * f; cam.y = py - (py - cam.y) * f; cam.k = Math.max(0.02, Math.min(30, cam.k * f)); draw(); }, {passive:false});
window.onresize = resize;
window.onkeydown = e => { if (e.key === "Escape") select(null); else if (e.key === "/" && document.activeElement !== $("q")) { e.preventDefault(); $("q").focus(); } };
function report(label, ms) { if (TAURI && window.__KORTEX_TIMING__) TAURI("timing", {label, ms}).catch(() => {}); }
window.addEventListener("error", e => report("JS ERROR " + e.message, 0));
window.addEventListener("unhandledrejection", e => report("JS REJECTION " + (e.reason && e.reason.message || e.reason), 0));
let currentGeneration = null;
setInterval(async () => {
  if (!META) return;
  try { const p = await api("/api/ping"); if (currentGeneration && p.current && p.current !== currentGeneration) { $("banner").style.display = "block"; } } catch (e) {}
}, 15000);
async function load(repo) {
  REPO = repo; $("picker").style.display = "none"; $("banner").style.display = "none";
  nodes.clear(); replaced.clear(); added.clear(); edges = []; sel = null; matches = new Set(); $("kinds").replaceChildren(); enabled = new Set();
  try {
    const t0 = performance.now();
    // One round trip for the first screen: metadata, starter nodes and the links between them.
    // The launcher usually injects this already (no IPC); otherwise one round trip fetches it.
    const injected = window.__KORTEX_OPEN__ && window.__KORTEX_INITIAL__ === repo ? window.__KORTEX_OPEN__ : null;
    window.__KORTEX_OPEN__ = null;
    const first = injected || await api("/api/open");
    META = first.meta; currentGeneration = META.generation;
    $("title").textContent = "Kortex · " + META.name;
    $("meta").textContent = META.files + " files · " + META.symbols + " symbols · " + META.relationships + " relationships · generation " + META.generation.slice(0, 8);
    for (const k of META.edge_kinds) { enabled.add(k); const l = el("label"), cb = document.createElement("input"), sw = el("i"); cb.type = "checkbox"; cb.checked = true; sw.style.background = ecol(k); cb.onchange = () => { cb.checked ? enabled.add(k) : enabled.delete(k); draw(); }; l.append(cb, sw, document.createTextNode(k)); $("kinds").append(l); }
    resize();
    addNodes(first.start.nodes, null, null); clearTimeout(linkTimer); edges = first.links.edges.filter(e => nodes.has(e.a) && nodes.has(e.b)); note(); side();
    // Draw the first frame synchronously (the window may still be hidden, where animation frames
    // do not run), then reveal the window; the layout then settles visibly.
    fit(); draw(); if (TAURI) TAURI("show_window").catch(() => {}); setTimeout(fit, 800);
    // Measured from navigation start, so it includes the page's own startup, not just data.
    const took = Math.round(performance.now());
    $("meta").textContent += " · first view " + took + " ms";
    document.title = "Kortex · " + META.name + " (first view " + took + " ms)";
    report("first view since page start", took);
    requestAnimationFrame(() => requestAnimationFrame(() => report("first paint after load start", performance.now() - t0)));
  } catch (e) { $("side").textContent = "Cannot load graph: " + (e.message || e); }
}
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
