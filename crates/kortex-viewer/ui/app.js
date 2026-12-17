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
let DEMO = false; // tutorial mode: a built-in demo graph answers every request (see tour.js)
let META = null, nodes = new Map(), replaced = new Map(), added = new Map(), edges = [], sel = null, hover = null, matches = new Set();
let cam = {x:0,y:0,k:1}, enabled = new Set(), heat = 0, linkTimer = 0, busyCount = 0;
// 3D: a true spatial layout (z is part of the force simulation) viewed through a yaw/pitch camera.
let mode3d = false, spin = false, rot = {yaw:0.7, pitch:-0.38}, pivot = {x:0, y:0, z:0};
const DOC_KINDS = new Set(["DOCUMENTS","SPECIFIES","MENTIONS","LINKS_TO","CONFIGURES","SATISFIES","VERIFIES"]);
const pills = new Map();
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
function busy(d) { busyCount += d; $("busy").style.display = busyCount > 0 ? "block" : "none"; }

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
    nodes.set(d.id, {d, x:base.x + (near ? j() : Math.cos(a) * ring * flat), y:base.y + (near ? j() : Math.sin(a) * ring * flat), z:(base.z || 0) + (mode3d ? (near ? j() : b * ring) : 0), vx:0, vy:0, vz:0, parent:parent || null, kids:new Set(), r:radius(d)});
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
function note() { const shown = edges.filter(e => enabledKinds(e).length).length; $("note").textContent = nodes.size + " nodes · " + shown + " links drawn (resolved only) of " + META.files + " files / " + META.symbols + " symbols"; }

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
function center(id) { const n = nodes.get(id); if (!n) return; project(); const r = cv.getBoundingClientRect(); cam.x -= n.px - r.width / 2; cam.y -= n.py - r.height / 2; draw(); }

// ---- layout (2D or 3D force simulation) ----
function step(alpha) {
  const Z = mode3d, list = [...nodes.values()].filter(n => !n.ghost), cell = 90, grid = new Map();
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
        const f = (900 * alpha) / d2; rx *= f; ry *= f; rz *= f; a.vx += rx; a.vy += ry; a.vz += rz; b.vx -= rx; b.vy -= ry; b.vz -= rz;
      }
    }
  });
  for (const e of edges) {
    const a = nodes.get(e.a), b = nodes.get(e.b); if (!a || !b) continue;
    const rx = b.x - a.x, ry = b.y - a.y, rz = Z ? b.z - a.z : 0, d = Math.sqrt(rx * rx + ry * ry + rz * rz) + 0.01, f = (d - 70) * 0.015 * alpha * Math.min(3, 1 + Math.log2(e.n));
    a.vx += rx / d * f; a.vy += ry / d * f; a.vz += rz / d * f; b.vx -= rx / d * f; b.vy -= ry / d * f; b.vz -= rz / d * f;
  }
  const clamp = v => Math.max(-30, Math.min(30, v));
  for (const a of list) {
    a.vx -= a.x * 0.0015 * alpha; a.vy -= a.y * 0.0015 * alpha; a.vz -= a.z * 0.0015 * alpha;
    a.x += clamp(a.vx); a.y += clamp(a.vy); a.z = Z ? a.z + clamp(a.vz) : 0;
    a.vx *= 0.6; a.vy *= 0.6; a.vz = Z ? a.vz * 0.6 : 0;
  }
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
  const r = cv.getBoundingClientRect();
  if (mode3d) {
    // Rotate about the centroid; size the cloud to fit whatever the current orientation is.
    let cx = 0, cy = 0, cz = 0; for (const a of list) { cx += a.x; cy += a.y; cz += a.z; }
    pivot = {x:cx / list.length, y:cy / list.length, z:cz / list.length};
    let R = 1; for (const a of list) R = Math.max(R, Math.hypot(a.x - pivot.x, a.y - pivot.y, a.z - pivot.z));
    cam.k = Math.min(Math.min(r.width, r.height) * 0.42 / R, 3); cam.x = 0; cam.y = 0; draw(); return;
  }
  let x0 = 1e9, y0 = 1e9, x1 = -1e9, y1 = -1e9;
  for (const a of list) { x0 = Math.min(x0, a.x); y0 = Math.min(y0, a.y); x1 = Math.max(x1, a.x); y1 = Math.max(y1, a.y); }
  cam.k = Math.min((r.width - 80) / Math.max(1, x1 - x0), (r.height - 80) / Math.max(1, y1 - y0), 3);
  cam.x = -((x0 + x1) / 2) * cam.k; cam.y = -((y0 + y1) / 2) * cam.k; draw();
}
// Projection: 2D is a pan/zoom; 3D rotates about the pivot (yaw, then pitch) with perspective.
function project() {
  const r = cv.getBoundingClientRect(), cx = r.width / 2 + cam.x, cy = r.height / 2 + cam.y;
  if (!mode3d) { for (const n of nodes.values()) { n.px = n.x * cam.k + cx; n.py = n.y * cam.k + cy; n.ps = 1; n.pd = 0; } return {min:0, max:1}; }
  const cyw = Math.cos(rot.yaw), syw = Math.sin(rot.yaw), cp = Math.cos(rot.pitch), sp = Math.sin(rot.pitch), F = 1100;
  let min = 1e9, max = -1e9;
  for (const n of nodes.values()) {
    const x = (n.x - pivot.x) * cam.k, y = (n.y - pivot.y) * cam.k, z = (n.z - pivot.z) * cam.k;
    const x1 = x * cyw + z * syw, z1 = -x * syw + z * cyw, y1 = y * cp - z1 * sp, z2 = y * sp + z1 * cp;
    const s = F / Math.max(80, F + z2);
    n.px = x1 * s + r.width / 2 + cam.x; n.py = y1 * s + r.height / 2 + cam.y; n.ps = s; n.pd = z2;
    min = Math.min(min, z2); max = Math.max(max, z2);
  }
  return {min, max};
}
function nodeColor(d) { return d.t === "d" ? colorOf(d.path.split("/")[0]) : d.t === "f" ? colorOf(d.lang) : colorOf(d.kind); }
function enabledKinds(e) { return e.kinds.filter(k => enabled.has(META.edge_kinds[k[0]])); }
function draw() {
  const r = cv.getBoundingClientRect(); ctx.clearRect(0, 0, r.width, r.height);
  if (!META) return;
  const depth = project(), span = Math.max(1, depth.max - depth.min);
  // Nearer is brighter in 3D, so structure reads without stereo cues.
  const fade = nd => mode3d ? 1 - 0.7 * ((nd.pd - depth.min) / span) : 1;
  const nbr = new Set(); if (sel) { nbr.add(sel); for (const e of edges) { if (e.a === sel) nbr.add(e.b); if (e.b === sel) nbr.add(e.a); } }
  for (const e of edges) {
    const a = nodes.get(e.a), b = nodes.get(e.b); if (!a || !b || a.ghost || b.ghost) continue;
    const ks = enabledKinds(e); if (!ks.length) continue;
    const hot = sel && (e.a === sel || e.b === sel), count = ks.reduce((t, k) => t + k[1], 0);
    ctx.globalAlpha = (sel && !hot ? 0.05 : hot ? 0.95 : e.inferred ? 0.22 : 0.4) * ((fade(a) + fade(b)) / 2);
    ctx.strokeStyle = ecol(META.edge_kinds[ks[0][0]]); ctx.lineWidth = Math.min(5, 1 + Math.log2(count) * 0.6) * (mode3d ? (a.ps + b.ps) / 2 : 1);
    ctx.beginPath(); ctx.moveTo(a.px, a.py); ctx.lineTo(b.px, b.py); ctx.stroke();
  }
  ctx.lineWidth = 1;
  const order = [...nodes.entries()].filter(([, n]) => !n.ghost);
  if (mode3d) order.sort((p, q) => q[1].pd - p[1].pd); // far to near
  for (const [id, nd] of order) {
    const x = nd.px, y = nd.py; if (x < -30 || y < -30 || x > r.width + 30 || y > r.height + 30) continue;
    const dim = sel && !nbr.has(id), rad = Math.max(2.5, nd.r * Math.min(1.6, Math.max(0.7, cam.k)) * nd.ps);
    nd.pr = rad;
    ctx.globalAlpha = (dim ? 0.15 : 1) * fade(nd); ctx.fillStyle = nodeColor(nd.d);
    ctx.beginPath(); if (nd.d.t === "d") ctx.rect(x - rad, y - rad, rad * 2, rad * 2); else ctx.arc(x, y, rad, 0, 6.283); ctx.fill();
    if (id === sel || matches.has(id)) { ctx.strokeStyle = "#fff"; ctx.lineWidth = 2; ctx.stroke(); ctx.lineWidth = 1; }
    const near = !mode3d || fade(nd) > 0.55;
    const showLabel = !dim && near && (nd.d.t === "d" || id === sel || id === hover || matches.has(id) || nbr.has(id) || cam.k > 1.4 || nodes.size < 60);
    if (showLabel) { ctx.globalAlpha = Math.max(0.5, fade(nd)); ctx.fillStyle = "#dfe5f1"; ctx.font = Math.round(11 * (mode3d ? Math.min(1.4, Math.max(0.8, nd.ps)) : 1)) + "px system-ui"; ctx.fillText(nd.d.name, x + rad + 3, y + 3); }
  }
  ctx.globalAlpha = 1;
}
function pick(px, py) {
  let best = null, bd = 1e9, bz = 1e9;
  for (const [id, nd] of nodes) {
    if (nd.ghost || nd.px === undefined) continue;
    const dx = nd.px - px, dy = nd.py - py, d = dx * dx + dy * dy, rr = Math.max(7, (nd.pr || nd.r) + 3);
    // Among overlapping hits prefer the nearest to the camera in 3D, the closest centre in 2D.
    if (d < rr * rr && (mode3d ? nd.pd < bz : d < bd)) { bd = d; bz = nd.pd; best = id; }
  }
  return best;
}
// ---- details ----
function el(tag, text, cls) { const e = document.createElement(tag); if (text !== undefined) e.textContent = text; if (cls) e.className = cls; return e; }
function btn(label, fn) { const b = el("button", label); b.onclick = fn; return b; }
async function select(id) {
  sel = id; draw(); side(); if (id) showTab("details");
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
  if (!q) { $("results").replaceChildren(); draw(); return; }
  const r = await api("/api/search", {q});
  for (const n of r.nodes) if (nodes.has(n.id)) matches.add(n.id);
  showTab("explore"); const s = $("results"); s.replaceChildren(); s.append(el("h2", r.total + " matches" + (r.total > r.nodes.length ? " (best " + r.nodes.length + ")" : "")));
  const ul = el("ul");
  for (const n of r.nodes) { const li = el("li", (n.t === "s" ? n.kind + " " + (n.qn || n.name) : n.path) + (n.t === "s" ? "  " + n.path + ":" + n.line : "")); li.onclick = () => reveal(n.id, n); ul.append(li); }
  s.append(ul); draw();
}
$("q").onkeydown = e => { if (e.key === "Enter") { const first = document.querySelector("#results li"); if (first) first.click(); } };
// ---- wiring ----
$("fit").onclick = fit;
$("reset").onclick = async () => { nodes.clear(); replaced.clear(); added.clear(); edges = []; sel = null; matches = new Set(); const st = await api("/api/start"); addNodes(st.nodes, null, null); setTimeout(fit, 700); side(); };
let drag = null;
cv.oncontextmenu = e => e.preventDefault();
cv.onmousedown = e => {
  const pan = !mode3d || e.shiftKey || e.button === 1 || e.button === 2;
  drag = {x:e.clientX, y:e.clientY, cx:cam.x, cy:cam.y, yaw:rot.yaw, pitch:rot.pitch, pan, moved:false}; cv.classList.add("drag");
};
window.onmouseup = e => { if (drag && !drag.moved && e.button === 0) { const r = cv.getBoundingClientRect(); select(pick(e.clientX - r.left, e.clientY - r.top)); } drag = null; cv.classList.remove("drag"); };
cv.ondblclick = e => { const r = cv.getBoundingClientRect(), id = pick(e.clientX - r.left, e.clientY - r.top); if (id) { const nd = nodes.get(id); if (nd.ghost) collapse(id); else expand(id); } };
window.onmousemove = e => {
  const r = cv.getBoundingClientRect();
  if (drag) {
    const dx = e.clientX - drag.x, dy = e.clientY - drag.y; if (Math.abs(dx) + Math.abs(dy) > 3) drag.moved = true;
    if (drag.pan) { cam.x = drag.cx + dx; cam.y = drag.cy + dy; }
    else { rot.yaw = drag.yaw + dx * 0.008; rot.pitch = Math.max(-1.5, Math.min(1.5, drag.pitch + dy * 0.008)); }
    draw(); return;
  }
  const h = pick(e.clientX - r.left, e.clientY - r.top), tip = $("tip");
  if (h !== hover) { hover = h; draw(); }
  if (h) { const d = nodes.get(h).d; tip.style.display = "block"; tip.style.left = (e.clientX - r.left + 12) + "px"; tip.style.top = (e.clientY - r.top + 12) + "px"; tip.textContent = d.t === "s" ? d.kind + " " + (d.qn || d.name) : d.path || d.name; } else tip.style.display = "none";
};
cv.addEventListener("wheel", e => {
  e.preventDefault(); const r = cv.getBoundingClientRect(), f = Math.exp(-e.deltaY * 0.0015);
  if (mode3d) { cam.k = Math.max(0.02, Math.min(30, cam.k * f)); draw(); return; }
  const px = e.clientX - r.left - r.width / 2, py = e.clientY - r.top - r.height / 2; cam.x = px - (px - cam.x) * f; cam.y = py - (py - cam.y) * f; cam.k = Math.max(0.02, Math.min(30, cam.k * f)); draw();
}, {passive:false});
window.onresize = resize;
window.onkeydown = e => { if (e.key === "Escape") select(null); else if (e.key === "/" && document.activeElement !== $("q")) { e.preventDefault(); showTab("explore"); $("q").focus(); } else if (e.key === "3" && document.activeElement !== $("q")) setMode3d(!mode3d); };

// ---- 3D toggle, auto-rotate, documentation links ----
function setMode3d(on) {
  if (on === mode3d) return;
  mode3d = on; $("mode3d").classList.toggle("on", on); $("mode3d").setAttribute("aria-pressed", String(on)); $("spin").classList.toggle("hidden", !on);
  const R = 200 + 8 * nodes.size;
  for (const n of nodes.values()) { n.vz = 0; n.z = on ? (Math.random() - 0.5) * R : 0; }
  if (!on) { spin = false; $("spin").classList.remove("on"); rot = {yaw:0.7, pitch:-0.38}; }
  heat = 260; requestAnimationFrame(tick); setTimeout(fit, 900); fit();
  $("note").textContent = on ? "3D · drag: rotate · shift-drag or right-drag: pan · wheel: zoom · press 3 to toggle" : ""; setTimeout(note, 5000);
}
function spinLoop() { if (!mode3d || !spin) return; if (!drag) { rot.yaw += 0.006; draw(); } requestAnimationFrame(spinLoop); }
$("mode3d").onclick = () => setMode3d(!mode3d);
$("spin").onclick = () => { spin = !spin; $("spin").classList.toggle("on", spin); if (spin) requestAnimationFrame(spinLoop); };
function setDocs(on) {
  for (const k of DOC_KINDS) setPill(k, on);
  $("docs").classList.toggle("on", on); draw(); note();
}
$("docs").onclick = () => setDocs(![...DOC_KINDS].some(k => enabled.has(k)));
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
  nodes.clear(); replaced.clear(); added.clear(); edges = []; sel = null; matches = new Set(); $("kinds").replaceChildren(); enabled = new Set(); $("results").replaceChildren();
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
    buildKindControls();
    resize();
    addNodes(first.start.nodes, null, null); clearTimeout(linkTimer); edges = first.links.edges.filter(e => nodes.has(e.a) && nodes.has(e.b)); note(); side();
    // Draw the first frame synchronously (the window may still be hidden, where animation frames
    // do not run), then reveal the window; the layout then settles visibly.
    fit(); draw(); if (TAURI) TAURI("show_window").catch(() => {}); setTimeout(fit, 800);
    // Measured from navigation start, so it includes the page's own startup, not just data.
    const took = Math.round(performance.now());
    $("meta").textContent += " · first view " + took + " ms";
    report("first view since page start", took);
    requestAnimationFrame(() => requestAnimationFrame(() => report("first paint after load start", performance.now() - t0)));
  } catch (e) { showTab("details"); $("side").textContent = "Cannot load graph: " + (e.message || e); }
}
// Relationship filters as colour pills: click to toggle a kind on or off.
function setPill(k, on) { const p = pills.get(k); if (!p) return; p.classList.toggle("on", on); p.setAttribute("aria-pressed", String(on)); on ? enabled.add(k) : enabled.delete(k); }
function buildKindControls() {
  $("kinds").replaceChildren(); pills.clear();
  for (const k of META.edge_kinds) {
    const p = el("button", k, "pill"); p.type = "button"; p.style.setProperty("--c", ecol(k)); p.title = "Show or hide " + k + " relationships";
    p.onclick = () => { setPill(k, !enabled.has(k)); $("docs").classList.toggle("on", [...DOC_KINDS].some(x => enabled.has(x))); draw(); note(); };
    pills.set(k, p); $("kinds").append(p); setPill(k, enabled.has(k));
  }
  $("docs").classList.toggle("on", [...DOC_KINDS].some(x => enabled.has(x)));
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
