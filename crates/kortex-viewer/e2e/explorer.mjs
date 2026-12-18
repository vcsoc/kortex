// Browser-level regression checks for the shared explorer UI (served by `kortex view --browser`).
// Usage: node explorer.mjs <indexed-project-dir>
// Env:   KORTEX_BIN (default: target/release/kortex), CHROME (Chrome/Chromium executable),
//        PLAYWRIGHT_CORE (path to playwright-core's index.mjs; default web/node_modules).
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
import { fileURLToPath } from "node:url";
const here = path.dirname(fileURLToPath(import.meta.url)), repo = path.resolve(here, "../../..");
const { chromium } = await import(process.env.PLAYWRIGHT_CORE || path.join(repo, "web/node_modules/playwright-core/index.mjs"));
const project = process.argv[2]; if (!project) { console.error("usage: explorer.mjs <indexed-project-dir>"); process.exit(2); }
const server = spawn(process.env.KORTEX_BIN || path.join(repo, "target/release/kortex"), ["view", "--browser", "--no-open", "--json"], {cwd: project, stdio: ["ignore", "pipe", "inherit"]});
const url = await new Promise(res => createInterface({input: server.stdout}).once("line", l => res(JSON.parse(l).url)));
const browser = await chromium.launch(process.env.CHROME ? {executablePath: process.env.CHROME} : {});
const page = await browser.newPage({viewport: {width: 1500, height: 950}});
const errors = []; page.on("pageerror", e => errors.push(String(e))); page.on("console", m => { if (m.type() === "error") errors.push(m.text()); });
let failed = 0; const check = (name, ok, detail = "") => { console.log((ok ? "PASS " : "FAIL ") + name + (detail ? "  " + detail : "")); if (!ok) failed++; };
try {
  await page.goto(url); await page.waitForFunction(() => typeof nodes !== "undefined" && nodes.size > 3 && edges.length > 0, null, {timeout: 30000}); await page.waitForTimeout(1500);
  check("3D is the default", await page.evaluate(() => mode3d && document.getElementById("mode3d").getAttribute("aria-pressed") === "true"));
  check("footer shows zoom and version", await page.evaluate(() => /^Zoom \d+%$/.test(document.getElementById("zoom").textContent) && /^Kortex v\d/.test(document.getElementById("version").textContent)));
  check("relationship filters are pills", await page.$$eval("#kinds button.pill", p => p.length > 3));
  check("project name is in the title", (await page.title()).includes("·"));
  // Expanding a file in 3D once poisoned every position with NaN (placeholder nodes had no z).
  const fileId = await page.evaluate(() => [...nodes.keys()].find(k => k.startsWith("f:") && !nodes.get(k).ghost));
  await page.evaluate(async id => { await expand(id); }, fileId); await page.waitForTimeout(1500);
  check("no NaN positions after expanding a file in 3D", await page.evaluate(() => [...nodes.values()].every(n => n.ghost || Number.isFinite(n.x + n.y + n.z))));
  // Flicker: record every painted frame while expanding a folder.
  await page.evaluate(() => { window.__frames = []; const orig = paint; paint = function () { const s = CanvasRenderingContext2D.prototype.stroke, f = CanvasRenderingContext2D.prototype.fill; let strokes = 0, fills = 0; CanvasRenderingContext2D.prototype.stroke = function (...a) { strokes++; return s.apply(this, a); }; CanvasRenderingContext2D.prototype.fill = function (...a) { fills++; return f.apply(this, a); }; try { orig(); } finally { CanvasRenderingContext2D.prototype.stroke = s; CanvasRenderingContext2D.prototype.fill = f; } window.__frames.push({strokes, fills}); }; });
  const dir = await page.evaluate(() => [...nodes.entries()].find(([, n]) => n.d.t === "d" && !n.ghost && n.d.files > 3)?.[0]);
  if (dir) {
    await page.evaluate(() => { window.__frames.length = 0; }); await page.evaluate(async id => { await expand(id); }, dir); await page.waitForTimeout(1800);
    const fr = await page.evaluate(() => window.__frames), med = [...fr.map(f => f.strokes)].sort((a, b) => a - b)[Math.floor(fr.length / 2)];
    check("no blank frame while expanding", fr.length > 5 && fr.every(f => f.fills > 0), `${fr.length} frames`);
    check("links never blink out while expanding", fr.every(f => f.strokes >= 0.4 * med));
  }
  check("a burst of draw() calls paints once", await page.evaluate(async () => { window.__frames.length = 0; for (let i = 0; i < 50; i++) { cam.x += 1; draw(); } await new Promise(r => requestAnimationFrame(() => requestAnimationFrame(r))); return window.__frames.length === 1; }));
  // Tooltips: readable width, inside the graph, flipped at edges, never shown over chrome.
  await page.evaluate(() => { fit(); paint(); }); await page.waitForTimeout(300);
  const probe = async (pick) => {
    const pos = await page.evaluate(pick); if (!pos) return null;
    await page.mouse.move(pos.x - 40, pos.y); await page.mouse.move(pos.x, pos.y); await page.waitForTimeout(120);
    return page.evaluate(() => { const t = document.getElementById("tip"), r = t.getBoundingClientRect(), s = document.getElementById("stage").getBoundingClientRect(); return {shown: t.style.display === "block", w: r.width, h: r.height, inside: r.left >= s.left - 1 && r.top >= s.top - 1 && r.right <= s.right + 1 && r.bottom <= s.bottom + 1, text: t.textContent}; });
  };
  const rightmost = () => { let best = null; for (const [id, n] of nodes) { if (n.ghost) continue; const r = cv.getBoundingClientRect(); if (!best || n.px > best.px) best = {px: n.px, py: n.py, x: r.left + n.px, y: r.top + n.py}; } return best; };
  const edge = await probe(rightmost);
  check("tooltip is readable at the right edge of the graph", !!edge && edge.shown && edge.inside && edge.w > 60 && edge.h < 90, JSON.stringify(edge));
  await page.mouse.move(1300, 500); await page.waitForTimeout(100);
  check("no graph tooltip over the side panel", await page.evaluate(() => document.getElementById("tip").style.display !== "block"));
  await page.mouse.move(700, 400); await page.waitForTimeout(100);
  // ---- loading: the layout settles off-screen, then nodes glide into place (no visible scramble) ----
  const calm = await page.evaluate(async () => {
    let steps = 0; const orig = step; step = function (a) { steps++; return orig(a); };
    const frames = []; let last = null, maxJump = 0;
    const t0 = performance.now(); await resetGraph();
    while (performance.now() - t0 < 2500) {
      await new Promise(r => requestAnimationFrame(r));
      const vis = [...nodes.values()].filter(n => !n.ghost && !n.wait);
      const e = layoutAnim.on ? animE(performance.now()) : 1, pos = new Map(vis.map(n => [n, [n.fx === undefined ? n.x : n.fx + (n.x - n.fx) * e, n.fy === undefined ? n.y : n.fy + (n.y - n.fy) * e]]));
      if (last) for (const [n, p] of pos) { const q = last.get(n); if (q) maxJump = Math.max(maxJump, Math.hypot(p[0] - q[0], p[1] - q[1])); }
      last = pos; frames.push(vis.length);
    }
    const after = steps; await new Promise(r => setTimeout(r, 600)); step = orig;
    return {stepsWhileVisible: steps - 0, idleSteps: steps - after, maxJump: Math.round(maxJump), anim: layoutAnim.on, waiting: [...nodes.values()].filter(n => n.wait).length};
  });
  check("graph loads without a visible force-layout scramble", calm.waiting === 0 && !calm.anim && calm.idleSteps === 0, JSON.stringify(calm));
  check("nodes glide smoothly (no single-frame jumps)", calm.maxJump < 90, "max per-frame move " + calm.maxJump + " world units");
  // ---- layers: code / documentation / external ----
  const lb = await page.evaluate(() => { const b = document.getElementById("layerBtn").getBoundingClientRect(), s = document.getElementById("stage").getBoundingClientRect(); return {left: b.left - s.left, bottom: s.bottom - b.bottom, closed: document.getElementById("layerPop").classList.contains("hidden")}; });
  check("layer button sits in the bottom-left corner of the graph", lb.left < 30 && lb.bottom < 30 && lb.closed, JSON.stringify(lb));
  await page.click("#layerBtn"); await page.waitForTimeout(300);
  check("layer picker slides up with three layers", await page.evaluate(() => !document.getElementById("layerPop").classList.contains("hidden") && document.querySelectorAll("#layerRows input").length >= 3));
  await page.click("#layerBtn"); await page.waitForTimeout(100);
  check("the layer button closes it", await page.evaluate(() => document.getElementById("layerPop").classList.contains("hidden")));
  for (const [name, click] of [["the graph", () => page.mouse.click(300, 300)], ["the side panel", () => page.mouse.click(1300, 500)], ["the toolbar", () => page.mouse.click(700, 22)]]) {
    await page.click("#layerBtn"); await click(); await page.waitForTimeout(100);
    check("clicking " + name + " closes the layer picker", await page.evaluate(() => document.getElementById("layerPop").classList.contains("hidden")));
  }
  await page.click("#layerBtn"); await page.keyboard.press("Escape"); await page.waitForTimeout(100);
  check("Esc closes the layer picker", await page.evaluate(() => document.getElementById("layerPop").classList.contains("hidden")));
  // documentation layer off hides documentation files; on brings them back
  const docCount = () => page.evaluate(() => [...nodes.values()].filter(n => !n.ghost && !n.wait && n.d.t === "f" && !hiddenNode(n) && DOC_LANGS.has(n.d.lang)).length);
  const docsBefore = await docCount();
  await page.evaluate(() => setLayer("docs", false)); await page.waitForTimeout(200);
  check("turning the documentation layer off hides documentation files", docsBefore > 0 ? (await docCount()) === 0 : true, "visible before: " + docsBefore);
  await page.evaluate(() => setLayer("docs", true)); await page.waitForTimeout(200);
  check("turning it back on shows them again", (await docCount()) === docsBefore);
  await page.evaluate(() => setLayer("code", false)); await page.waitForTimeout(200);
  check("turning the code layer off hides code lines", await page.evaluate(() => edges.filter(e => !e.ext && enabledKinds(e).some(k => !DOC_KINDS.has(META.edge_kinds[k[0]]))).length === 0));
  await page.evaluate(() => setLayer("code", true)); await page.waitForTimeout(200);
  // external layer: dotted links to named outside things
  const t1 = Date.now();
  await page.evaluate(async () => { const f = [...nodes.keys()].filter(k => k.startsWith("f:") && !nodes.get(k).ghost).slice(0, 1); setLayer("external", true); });
  await page.waitForFunction(() => [...nodes.keys()].some(k => k.startsWith("x:")), null, {timeout: 60000}).catch(() => {});
  await page.waitForTimeout(1500);
  const ext = await page.evaluate(() => ({nodes: [...nodes.keys()].filter(k => k.startsWith("x:")).length, edges: edges.filter(e => e.ext).length, labelled: [...nodes.entries()].filter(([k]) => k.startsWith("x:")).every(([, n]) => n.d.name && n.d.group), waiting: [...nodes.values()].filter(n => n.wait).length}));
  console.log("  external layer took " + (Date.now() - t1) + " ms", JSON.stringify(ext));
  check("external layer adds named external nodes with dotted links", ext.nodes > 0 && ext.edges >= ext.nodes && ext.labelled && ext.waiting === 0, JSON.stringify(ext));
  await page.evaluate(() => setLayer("external", false)); await page.waitForTimeout(200);
  check("turning the external layer off removes them", await page.evaluate(() => ![...nodes.keys()].some(k => k.startsWith("x:")) && !edges.some(e => e.ext)));
  // ---- focus after opening a folder; flowing dots on the selected item's lines ----
  await page.evaluate(async () => { await resetGraph(); }); await page.waitForTimeout(1800);
  const fdir = await page.evaluate(() => [...nodes.entries()].find(([, n]) => n.d.t === "d" && !n.ghost && n.d.files > 3)?.[0]);
  if (fdir) {
    await page.evaluate(async id => { await expand(id); }, fdir); await page.waitForTimeout(2500);
    const f = await page.evaluate(() => { const live = [...nodes.entries()].filter(([, n]) => !n.ghost && !n.wait); return {on: focus.on, chip: !document.getElementById("focusChip").classList.contains("hidden"), kids: focus.kids.size, related: focus.set.size, total: live.length, faded: live.filter(([id]) => !focus.set.has(id)).length}; });
    check("opening a folder focuses on its contents and what links to them", f.on && f.chip && f.kids > 0 && f.related >= f.kids && f.faded > 0 && f.related < f.total, JSON.stringify(f));
    const framing = await page.evaluate(() => { const r = cv.getBoundingClientRect(), kids = [...focus.kids].map(id => nodes.get(id)).filter(n => n && !n.ghost); project();
      const cx = kids.reduce((s, n) => s + n.px, 0) / kids.length, cy = kids.reduce((s, n) => s + n.py, 0) / kids.length;
      return {kidsVisible: kids.every(n => n.px > 0 && n.py > 0 && n.px < r.width && n.py < r.height), offX: Math.abs(cx - r.width / 2) / r.width, offY: Math.abs(cy - r.height / 2) / r.height, k: cam.k}; });
    check("double-click centres the opened item's contents with its connections around it", framing.kidsVisible && framing.offX < 0.2 && framing.offY < 0.2, JSON.stringify(framing));
    await page.click("#focusChip"); await page.waitForTimeout(150);
    check("Show all clears the focus", await page.evaluate(() => !focus.on && document.getElementById("focusChip").classList.contains("hidden")));
    await page.evaluate(async id => { await expand(id); }, fdir).catch(() => {}); await page.waitForTimeout(300);
  }
  const dots = await page.evaluate(async () => {
    const id = [...nodes.entries()].find(([k, n]) => !n.ghost && edges.some(e => (e.a === k || e.b === k) && enabledKinds(e).length))?.[0]; if (!id) return null;
    await select(id); let paints = 0, arcs = 0; const o = paint, oa = CanvasRenderingContext2D.prototype.arc;
    paint = function () { paints++; return o(); }; CanvasRenderingContext2D.prototype.arc = function (...a) { arcs++; return oa.apply(this, a); };
    await new Promise(r => setTimeout(r, 700)); paint = o; CanvasRenderingContext2D.prototype.arc = oa; await select(null);
    return {paints, arcs};
  });
  check("lines at the selected item animate (sliding dots)", !!dots && dots.paints > 15, JSON.stringify(dots));
  const idle = await page.evaluate(async () => { let paints = 0; const o = paint; paint = function () { paints++; return o(); }; await new Promise(r => setTimeout(r, 600)); paint = o; return paints; });
  check("nothing animates when nothing is selected", idle <= 2, idle + " paints");
  // ---- group backgrounds ----
  const blobs = await page.evaluate(async () => { let n = 0; const o = CanvasRenderingContext2D.prototype.drawImage; CanvasRenderingContext2D.prototype.drawImage = function (...a) { n++; return o.apply(this, a); }; view.groups = true; paint(); const on = n; n = 0; view.groups = false; paint(); const off = n; view.groups = true; CanvasRenderingContext2D.prototype.drawImage = o; return {on, off}; });
  check("soft group backgrounds are drawn and can be switched off", blobs.on > 0 && blobs.off === 0, JSON.stringify(blobs));
  // ---- search by meaning: results grouped by layer ----
  await page.fill("#q", "authentication"); await page.waitForSelector("#results h2", {timeout: 30000}); await page.waitForTimeout(1500);
  const lay = await page.evaluate(() => ({heads: [...document.querySelectorAll("#results h2")].map(h => h.textContent), rows: document.querySelectorAll("#results .result").length, why: !!document.querySelector("#results .rwhy"), sim: [...document.querySelectorAll("#results .rwhy")].some(e => /similarity/.test(e.textContent))}));
  check("search results are grouped by layer: Determined and Meaning", lay.heads.length === 2 && /^Determined/.test(lay.heads[0]) && /^Meaning/.test(lay.heads[1]), JSON.stringify(lay));
  check("each Determined hit says why and each Meaning hit shows similarity", lay.why && lay.sim, JSON.stringify(lay));
  const viaMeaning = await page.evaluate(() => { const rows = [...document.querySelectorAll("#results .result")].filter(r => /similarity/.test(r.textContent)); return rows.length ? rows[0].dataset.id : null; });
  if (viaMeaning) {
    await page.click(`#results .result[data-id="${viaMeaning.replace(/"/g, '\\"')}"] .rhead`); await page.waitForTimeout(1500);
    check("clicking a Meaning result shows its node in the graph", await page.evaluate(id => { const n = nodes.get(id); return !!n && (sel === id || n.ghost); }, viaMeaning));
  }
  await page.fill("#q", ""); await page.waitForTimeout(1200);
  // ---- legend pop-out ----
  check("legend is no longer in the right panel", await page.evaluate(() => !document.getElementById("panel").contains(document.getElementById("legendBody"))));
  const hb = await page.evaluate(() => { const b = document.getElementById("helpBtn").getBoundingClientRect(), s = document.getElementById("stage").getBoundingClientRect(); return {right: s.right - b.right, bottom: s.bottom - b.bottom, text: document.getElementById("helpBtn").textContent, hidden: document.getElementById("legendPop").classList.contains("hidden")}; });
  check("? button sits in the bottom-right corner of the graph, legend closed", hb.text === "?" && hb.right < 30 && hb.bottom < 30 && hb.hidden, JSON.stringify(hb));
  await page.click("#helpBtn"); await page.waitForTimeout(250);
  check("clicking ? shows the legend pop-out", await page.evaluate(() => { const p = document.getElementById("legendPop"), s = document.getElementById("stage").getBoundingClientRect(), r = p.getBoundingClientRect(); return !p.classList.contains("hidden") && r.right <= s.right && r.top >= s.top && p.textContent.includes("Function"); }));
  await page.click("#helpBtn"); await page.waitForTimeout(100);
  check("the ? button closes it again", await page.evaluate(() => document.getElementById("legendPop").classList.contains("hidden")));
  await page.click("#helpBtn"); await page.mouse.click(300, 300); await page.waitForTimeout(100);
  check("clicking the graph closes it", await page.evaluate(() => document.getElementById("legendPop").classList.contains("hidden")));
  await page.click("#helpBtn"); await page.mouse.click(1300, 400); await page.waitForTimeout(100);
  check("clicking the panel closes it", await page.evaluate(() => document.getElementById("legendPop").classList.contains("hidden")));
  await page.click("#helpBtn"); await page.keyboard.press("Escape"); await page.waitForTimeout(100);
  check("Esc closes it", await page.evaluate(() => document.getElementById("legendPop").classList.contains("hidden")));
  // ---- relationship filter highlights what it applies to and fades the rest ----
  check("no fading while the default filter is on", await page.evaluate(() => !act.on));
  const t0 = Date.now();
  await page.evaluate(() => { for (const k of META.edge_kinds) setPill(k, k === "READS" || k === "WRITES"); filtersChanged(); });
  await page.waitForFunction(() => act.on, null, {timeout: 60000});
  const rel = await page.evaluate(() => { const live = [...nodes.entries()].filter(([, n]) => !n.ghost); return {n: live.length, hl: live.filter(([id]) => act.top[id]).length, kinds: [...new Set(Object.values(act.top).map(v => v[0]))]}; });
  console.log("  READS+WRITES activity took " + (Date.now() - t0) + " ms", JSON.stringify(rel));
  check("READS/WRITES highlights the items they involve and fades the others", rel.n > 3 && rel.hl > 0 && rel.hl < rel.n && rel.kinds.every(k => k === "READS" || k === "WRITES"), JSON.stringify(rel));
  await page.evaluate(() => { for (const k of META.edge_kinds) setPill(k, !DOC_KINDS.has(k)); filtersChanged(); }); await page.waitForTimeout(400);
  check("restoring the default filter removes the fading", await page.evaluate(() => !act.on));
  // ---- entry points highlighted on first load ----
  await page.evaluate(async () => { await resetGraph(); }); await page.waitForTimeout(1800);
  const ent = await page.evaluate(() => { const live = [...nodes.entries()].filter(([, n]) => !n.ghost && !n.wait); return {on: entry.on, chip: document.getElementById("homeBtn").classList.contains("active"), entries: entry.set.size, total: live.length, names: [...entry.set].slice(0, 6).map(id => nodes.get(id).d.name)}; });
  check("the first view highlights a handful of main entry items and fades the rest", ent.on && ent.chip && ent.entries >= 3 && ent.entries <= 14 && ent.entries < ent.total, JSON.stringify(ent));
  await page.evaluate(() => select([...entry.set][0])); await page.waitForTimeout(150);
  check("the home button dims as soon as something is selected", await page.evaluate(() => !document.getElementById("homeBtn").classList.contains("active") && !entry.on));
  await page.click("#homeBtn"); await page.waitForTimeout(2200);
  const homed = await page.evaluate(() => { const r = cv.getBoundingClientRect(); project(); const inView = [...entry.set].every(id => { const n = nodes.get(id); return n && n.px > 0 && n.py > 0 && n.px < r.width && n.py < r.height; }); return {on: entry.on, active: document.getElementById("homeBtn").classList.contains("active"), sel, inView}; });
  check("the home button returns to the top level with the entry points highlighted and in view", homed.on && homed.active && homed.sel === null && homed.inView, JSON.stringify(homed));
  await page.evaluate(async () => { await resetGraph(); }); await page.waitForTimeout(1500);
  await page.evaluate(() => select([...entry.set][0])); await page.waitForTimeout(200);
  check("selecting something ends the entry-point emphasis", await page.evaluate(() => !entry.on));
  await page.evaluate(async () => { await resetGraph(); }); await page.waitForTimeout(1500); await page.evaluate(() => clearEntry());
  // ---- up one level: button, radial menu item and Esc ----
  await page.evaluate(async () => { await resetGraph(); }); await page.waitForTimeout(1800);
  check("no Up button on the untouched first view", await page.evaluate(() => getComputedStyle(document.getElementById("upBtn")).display === "none"));
  const d1 = await page.evaluate(() => [...nodes.entries()].find(([, n]) => n.d.t === "d" && !n.ghost && n.d.files > 3)?.[0]);
  await page.evaluate(async id => { await expand(id); }, d1); await page.waitForTimeout(2200);
  const d2 = await page.evaluate(() => [...nodes.entries()].find(([id, n]) => n.d.t === "d" && !n.ghost && n.parent && n.d.files > 1)?.[0]);
  check("Up button appears once something is open", await page.evaluate(() => getComputedStyle(document.getElementById("upBtn")).display !== "none"));
  if (d2) { await page.evaluate(async id => { await expand(id); }, d2); await page.waitForTimeout(2200); }
  const depth = await page.evaluate(() => [...nodes.values()].filter(n => n.ghost).length);
  await page.mouse.click(40, 600); await page.keyboard.press("Escape"); await page.waitForTimeout(1500);
  const afterOne = await page.evaluate(() => [...nodes.values()].filter(n => n.ghost).length);
  check("Esc goes up exactly one level", afterOne === depth - 1, depth + " -> " + afterOne);
  await page.click("#upBtn"); await page.waitForTimeout(1500);
  const afterTwo = await page.evaluate(() => [...nodes.values()].filter(n => n.ghost).length);
  check("the Up button goes up another level", afterTwo === Math.max(0, depth - 2), depth + " -> " + afterTwo);
  if (afterTwo === 0) {
    check("back at the top the folder is a plain icon again and the button still offers the way up", await page.evaluate(id => !!nodes.get(id) && !nodes.get(id).ghost && getComputedStyle(document.getElementById("upBtn")).display !== "none", d1));
    let clicks = 0; for (; clicks < 4; clicks++) { if (await page.evaluate(() => atHome())) break; await page.click("#upBtn"); await page.waitForTimeout(1800); }
    check("clicking it again and again always ends at the highlighted top-level view, and the button goes away", await page.evaluate(() => atHome() && getComputedStyle(document.getElementById("upBtn")).display === "none"), clicks + " clicks");
  }
  // radial menu offers it too
  await page.evaluate(async id => { await expand(id); }, d1); await page.waitForTimeout(2000);
  const kid = await page.evaluate(() => { const n = [...nodes.entries()].find(([, x]) => !x.ghost && !x.wait && x.parent); project(); const r = cv.getBoundingClientRect(); return n ? {x: r.left + n[1].px, y: r.top + n[1].py} : null; });
  if (kid) { await page.mouse.click(kid.x, kid.y, {button: "right"}); await page.waitForTimeout(250);
    check("the radial menu has an Up one level option", await page.evaluate(() => [...document.querySelectorAll("#radial .wedge")].some(w => w.getAttribute("aria-label") === "Up one level")));
    await page.keyboard.press("Escape"); await page.waitForTimeout(150);
    check("Esc closes the radial menu first without going up", await page.evaluate(() => document.getElementById("radial").classList.contains("hidden") && [...nodes.values()].some(n => n.ghost)));
  }
  await page.evaluate(async () => { await resetGraph(); }); await page.waitForTimeout(1500); await page.evaluate(() => clearEntry());
  // ---- relationships pop-out, tooltips, screenshot, group colours, labels, Esc to the top ----
  const relInfo = await page.evaluate(() => { const b = document.getElementById("relBtn").getBoundingClientRect(), l = document.getElementById("layerBtn").getBoundingClientRect(), s = document.getElementById("stage").getBoundingClientRect(); return {above: b.bottom <= l.top + 1, left: b.left - s.left < 30, noBar: !document.getElementById("filters"), rows: document.querySelectorAll("#kinds .relrow").length, kinds: META.edge_kinds.length, tips: [...document.querySelectorAll("#kinds .relrow")].every(r => r.dataset.tip && r.dataset.tip.length > 15)}; });
  check("relationships button sits above the layers button; the top bar is gone; each row has a tooltip", relInfo.above && relInfo.left && relInfo.noBar && relInfo.rows === relInfo.kinds && relInfo.tips, JSON.stringify(relInfo));
  await page.click("#relBtn"); await page.waitForTimeout(300);
  check("the relationships pop-out opens and shows every kind", await page.evaluate(() => !document.getElementById("relPop").classList.contains("hidden") && document.getElementById("relPop").getBoundingClientRect().height > 100));
  const toggled = await page.evaluate(() => { const k = META.edge_kinds[0], before = enabled.has(k); document.querySelector("#kinds .relrow").click(); return {before, after: enabled.has(k)}; });
  check("clicking a relationship row shows or hides that kind", toggled.before !== toggled.after, JSON.stringify(toggled));
  await page.click("#relDefault"); await page.waitForTimeout(200);
  await page.mouse.click(900, 300); await page.waitForTimeout(100);
  check("clicking the graph closes the relationships pop-out", await page.evaluate(() => document.getElementById("relPop").classList.contains("hidden")));
  await page.hover("#shotBtn"); await page.waitForTimeout(700);
  check("toolbar buttons have styled tooltips", await page.evaluate(() => { const t = document.getElementById("uiTip"); return t.classList.contains("show") && /Screenshot/.test(t.textContent); }));
  await page.mouse.move(700, 500); await page.waitForTimeout(150);
  const [download] = await Promise.all([page.waitForEvent("download", {timeout: 15000}), page.click("#shotBtn")]);
  const fileName = download.suggestedFilename(), saved = await download.path(); const png = saved ? (await import("node:fs")).readFileSync(saved).subarray(0, 8) : Buffer.alloc(0);
  check("the camera button downloads kortex-<project>-YYMMDD-HHmm.png", /^kortex-[A-Za-z0-9_]+-\d{6}-\d{4}\.png$/.test(fileName) && png.equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])), fileName);
  check("screenshot names replace spaces and symbols with underscores", await page.evaluate(() => { const old = META.name; META.name = "My App (v2) é"; const n = shotName(); META.name = old; return /^kortex-My_App_v2-\d{6}-\d{4}\.png$/.test(n); }));
  const grp = await page.evaluate(() => { const counts = new Map(); for (const n of nodes.values()) if (n.grp && !n.ghost) counts.set(n.grp, (counts.get(n.grp) || 0) + 1); const multi = [...counts].filter(([, c]) => c >= 2).map(([g]) => groupColor(g)); const dirs = [...nodes.values()].filter(n => n.d.t === "d" && !n.ghost).map(n => nodeStyle(n.d).color); return {groups: multi.length, distinct: new Set(multi).size, dirsInPalette: dirs.every(c => GROUP_PAL.includes(c))}; });
  check("items sit in several logical groups, each with its own colour (calm greens and purples)", grp.groups >= 3 && grp.distinct >= Math.min(grp.groups, 8) && grp.dirsInPalette, JSON.stringify(grp));
  await page.click("#helpBtn"); await page.waitForTimeout(300);
  const langs = await page.evaluate(() => [...document.querySelectorAll("#legendBody .leg-chip")].map(c => c.textContent));
  check("the legend lists many languages including C, C++, C# and Java", ["c C", "c+ C++", "c# C#", "jv Java"].every(x => langs.includes(x)) && langs.length >= 20, langs.slice(0, 8).join(" | "));
  await page.keyboard.press("Escape"); await page.waitForTimeout(100);
  const names = await page.evaluate(async () => {
    const id = [...nodes.entries()].find(([k, n]) => !n.ghost && edges.some(e => (e.a === k || e.b === k) && enabledKinds(e).length))?.[0]; await select(id); project();
    const nb = new Set(); for (const e of edges) { if (e.a === id) nb.add(e.b); if (e.b === id) nb.add(e.a); }
    const drawn = []; const o = CanvasRenderingContext2D.prototype.fillText; CanvasRenderingContext2D.prototype.fillText = function (t, ...r) { drawn.push([t, this.globalAlpha]); return o.call(this, t, ...r); }; paint(); CanvasRenderingContext2D.prototype.fillText = o;
    const rc = cv.getBoundingClientRect(), selName = nodes.get(id).d.name, nbNames = [...nb].map(k => nodes.get(k)).filter(n => n && !n.ghost && !n.wait && n.px > 0 && n.py > 0 && n.px < rc.width && n.py < rc.height).map(n => n.d.name);
    const selAlpha = Math.max(...drawn.filter(d => d[0] === selName).map(d => d[1]), 0), faded = nbNames.filter(nm => drawn.some(d => d[0] === nm && d[1] > 0.2 && d[1] < 0.9));
    await select(null); return {selAlpha, neighbours: nbNames.length, fadedLabels: faded.length};
  });
  check("a selected item's name is solid and its connected items' names are shown half-faded", names.selAlpha >= 0.95 && names.neighbours > 0 && names.fadedLabels >= Math.ceil(names.neighbours * 0.8), JSON.stringify(names));
  // Esc, pressed repeatedly, always ends at the top level
  await page.evaluate(async () => { await resetGraph(); }); await page.waitForTimeout(1500);
  const dd = await page.evaluate(() => [...nodes.entries()].find(([, n]) => n.d.t === "d" && !n.ghost && n.d.files > 3)?.[0]);
  await page.evaluate(async id => { await expand(id); }, dd); await page.waitForTimeout(2000);
  await page.evaluate(() => { const k = [...nodes.entries()].find(([, n]) => !n.ghost && n.parent); if (k) select(k[0]); }); await page.waitForTimeout(300);
  await page.mouse.click(40, 600);
  let presses = 0; for (; presses < 10; presses++) { if (await page.evaluate(() => atHome())) break; await page.keyboard.press("Escape"); await page.waitForTimeout(1300); }
  const top = await page.evaluate(() => ({home: atHome(), active: document.getElementById("homeBtn").classList.contains("active"), ghosts: [...nodes.values()].filter(n => n.ghost).length, upHidden: getComputedStyle(document.getElementById("upBtn")).display === "none"}));
  check("pressing Esc repeatedly always returns to the top-level view", top.home && top.active && top.ghosts === 0 && top.upHidden && presses <= 6, JSON.stringify(top) + " after " + presses + " presses");
  await page.evaluate(async () => { await resetGraph(); }); await page.waitForTimeout(1500); await page.evaluate(() => clearEntry());
  // ---- search: docked, filenames, reveal, details, clear ----
  const startCount = await page.evaluate(async () => (await api("/api/start")).nodes.length);
  const dock = await page.evaluate(() => { const q = document.getElementById("q").getBoundingClientRect(), t = document.querySelector("#panel .tabs").getBoundingClientRect(), p = document.getElementById("panel").getBoundingClientRect(); return {above: q.bottom <= t.top + 1, top: q.top - p.top < 20, vis: q.height > 10}; });
  check("search is docked at the top of the right panel", dock.above && dock.top && dock.vis, JSON.stringify(dock));
  await page.evaluate(() => showTab("details")); 
  check("search stays visible on the Details tab", await page.evaluate(() => document.getElementById("q").getBoundingClientRect().height > 10));
  await page.fill("#q", "search"); await page.waitForSelector("#results .result", {timeout: 15000});
  const rows = await page.$$eval("#results .result", rs => rs.slice(0, 20).map(r => ({file: r.textContent, t: r.querySelector(".rtitle").textContent})));
  check("every search result shows a file name", rows.length > 5 && rows.every(r => /\w+\.\w+/.test(r.file)), JSON.stringify(rows.slice(0, 2)));
  const ids = await page.$$eval("#results .result", rs => rs.slice(0, 12).map(r => r.dataset.id));
  let allShown = true, lastInfo = null;
  for (const id of ids) {
    await page.click(`#results .result[data-id="${id.replace(/"/g, '\\"')}"] .rhead`); await page.waitForTimeout(1400);
    const st = await page.evaluate(id => { const n = nodes.get(id); if (!n) return {missing: true}; const r = cv.getBoundingClientRect(); return {x: n.px, y: n.py, w: r.width, h: r.height, sel: sel === id, ghost: !!n.ghost, detail: !!document.querySelector("#results .result.sel .rdetail .pathbox"), tab: document.getElementById("explore").classList.contains("hidden")}; }, id);
    if (st.missing || !(st.x > 0 && st.y > 0 && st.x < st.w && st.y < st.h) || (!st.sel && !st.ghost) || !st.detail) { allShown = false; console.log("  not shown:", id, JSON.stringify(st)); }
  }
  check("clicking a result always shows and selects its node in the graph", allShown, ids.length + " results");
  lastInfo = await page.evaluate(() => { const d = document.querySelector("#results .result.sel .rdetail"); return d ? {path: d.querySelector(".pathbox span")?.textContent, copy: !!d.querySelector(".pathbox .copy"), text: d.textContent} : null; });
  check("the selected result expands with path, copy button, type, size, modified and connection counts", !!lastInfo && lastInfo.copy && /Type/.test(lastInfo.text) && /[Ss]ize/.test(lastInfo.text) && /Modified/.test(lastInfo.text) && /Outgoing/.test(lastInfo.text) && /Incoming/.test(lastInfo.text), JSON.stringify(lastInfo && lastInfo.path));
  check("the result list stays on screen (tab is not switched away)", await page.evaluate(() => !document.getElementById("explore").classList.contains("hidden")));
  await page.fill("#q", ""); await page.waitForTimeout(1500);
  const cleared = await page.evaluate(() => ({m: matches.size, n: [...nodes.values()].filter(x => !x.ghost).length, sel, rows: document.querySelectorAll("#results .result").length}));
  check("clearing the search resets the graph and highlights", cleared.m === 0 && cleared.sel === null && cleared.rows === 0 && cleared.n === startCount, JSON.stringify(cleared) + " start " + startCount);
  // ---- clicking a line moves to the node at its other end ----
  await page.evaluate(() => { fit(); }); await page.waitForTimeout(800);
  const hop = await page.evaluate(async () => {
    project();
    for (const e of edges) {
      if (!enabledKinds(e).length) continue; const A = nodes.get(e.a), B = nodes.get(e.b); if (!A || !B || A.ghost || B.ghost) continue;
      for (const f of [0.5, 0.4, 0.6, 0.3, 0.7]) {
        const x = A.px + (B.px - A.px) * f, y = A.py + (B.py - A.py) * f, r = cv.getBoundingClientRect();
        if (x < 20 || y < 20 || x > r.width - 20 || y > r.height - 20 || pick(x, y)) continue;
        await select(e.a); glideId = null; project();
        const x2 = A.px + (B.px - A.px) * f, y2 = A.py + (B.py - A.py) * f; if (pick(x2, y2) || !pickEdge(x2, y2)) continue;
        return {a: e.a, b: e.b, x: r.left + x2, y: r.top + y2};
      }
    }
    return null;
  });
  check("found a clickable line", !!hop);
  if (hop) {
    await page.mouse.move(hop.x, hop.y); await page.waitForTimeout(100);
    const tipTxt = await page.evaluate(() => document.getElementById("tip").textContent);
    await page.mouse.click(hop.x, hop.y); await page.waitForTimeout(1200);
    check("clicking a line from the selected node selects the node at its other end", await page.evaluate(b => sel === b, hop.b), "tooltip: " + tipTxt);
  }
  // ---- radial menu ----
  await page.evaluate(() => { fit(); }); await page.waitForTimeout(800);
  const kinds = {};
  for (const t of ["d", "f", "s"]) {
    let target = await page.evaluate(t => { const e = [...nodes.entries()].find(([, n]) => !n.ghost && n.d.t === t && n.px > 30 && n.py > 30 && n.px < cv.getBoundingClientRect().width - 30 && n.py < cv.getBoundingClientRect().height - 30); return e ? e[0] : null; }, t);
    if (!target && t === "s") { const f = await page.evaluate(() => [...nodes.keys()].find(k => k.startsWith("f:") && !nodes.get(k).ghost)); await page.evaluate(async id => { await expand(id); }, f); await page.waitForTimeout(1500); await page.evaluate(() => fit()); await page.waitForTimeout(600);
      target = await page.evaluate(() => { const e = [...nodes.entries()].find(([, n]) => !n.ghost && n.d.t === "s"); return e ? e[0] : null; }); }
    if (!target) continue;
    const pos = await page.evaluate(id => { const n = nodes.get(id), r = cv.getBoundingClientRect(); return {x: r.left + n.px, y: r.top + n.py}; }, target);
    await page.mouse.click(pos.x, pos.y, {button: "right"}); await page.waitForTimeout(250);
    kinds[t] = await page.evaluate(() => { const r = document.getElementById("radial"); return {shown: !r.classList.contains("hidden"), labels: [...r.querySelectorAll(".wedge")].map(w => w.getAttribute("aria-label"))}; });
    if (t === "d") { await page.screenshot({path: "/tmp/radial.png"}); }
    await page.mouse.click(40, 600); await page.waitForTimeout(150);
    check("radial menu closes on a click elsewhere (" + t + ")", await page.evaluate(() => document.getElementById("radial").classList.contains("hidden")));
  }
  check("right-click opens a radial menu for folders, files and symbols", ["d", "f", "s"].every(t => kinds[t] && kinds[t].shown && kinds[t].labels.length >= 5), JSON.stringify(kinds));
  check("radial menu options depend on the item", kinds.d && kinds.f && kinds.s && kinds.d.labels.includes("Open folder") && kinds.f.labels.includes("Show symbols") && kinds.s.labels.includes("Copy name") && !kinds.d.labels.includes("Copy name"));
  // Menu: export and report entries, the Markdown report API and the PDF generator.
  await page.click("#menuBtn");
  const items = await page.$$eval("#menu button", bs => bs.map(b => ({t: b.textContent, tip: b.dataset.tip || ""})));
  check("menu offers Export to PDF and Create report with tooltips", ["Export to PDF", "Create report"].every(n => items.some(i => i.t.startsWith(n) && i.tip.length > 20)), JSON.stringify(items.map(i => i.t)));
  await page.hover("#menu button:has-text(\"Export to PDF\")"); await page.waitForTimeout(700); await page.screenshot({path: "/tmp/menu.png", clip: {x: 0, y: 0, width: 700, height: 420}});
  await page.keyboard.press("Escape");
  const rep = await page.evaluate(async () => { const t = performance.now(); const r = await api("/api/report"); return {md: r.markdown, ms: Math.round(performance.now() - t)}; });
  check("/api/report returns a Markdown report", rep.md.startsWith("# ") && rep.md.includes("## Overview") && /```mermaid\nflowchart/.test(rep.md) && ["## Architecture graph", "## Areas", "## Entry points and routes", "## Most connected / highest-risk symbols", "## External dependencies", "## Documentation", "## Tests", "## Index details"].every(h => rep.md.includes(h)), `${rep.md.length} bytes in ${rep.ms} ms`);
  const pdf = await page.evaluate(async () => { await select([...nodes.keys()].find(k => !nodes.get(k).ghost)); const b = await buildViewPdf(); let s = ""; for (let i = 0; i < b.length; i += 0x8000) s += String.fromCharCode(...b.subarray(i, i + 0x8000)); return btoa(s); });
  const buf = Buffer.from(pdf, "base64"), txt = buf.toString("latin1");
  const sx = /startxref\n(\d+)\n%%EOF\n$/.exec(txt), xo = sx ? +sx[1] : -1, xm = /^xref\n0 (\d+)\n/.exec(txt.slice(xo));
  let xrefOk = !!xm; if (xm) { const rows = txt.slice(xo + xm[0].length).split("\n").slice(1, +xm[1]); xrefOk = rows.length === +xm[1] - 1 && rows.every((r, i) => r.length === 19 && txt.slice(+r.slice(0, 10), +r.slice(0, 10) + String(i + 1).length + 6) === `${i + 1} 0 obj`); }
  check("PDF export is a valid PDF with a consistent xref", txt.startsWith("%PDF-") && txt.trimEnd().endsWith("%%EOF") && xrefOk && /\/Filter \/DCTDecode/.test(txt), `${buf.length} bytes`);
  require("node:fs").writeFileSync("/tmp/kortex-view.pdf", buf);
  // Tutorial: every step highlights its target, and ending restores the real view.
  const before = await page.evaluate(() => JSON.stringify({n: nodes.size, name: META.name, m: mode3d, e: [...enabled].sort()}));
  await page.click("#menuBtn"); await page.click("#menu >> text=Tutorial"); await page.waitForSelector("#tour:not(.hidden)");
  const total = await page.evaluate(() => STEPS.length); let okSteps = 0;
  for (let i = 0; i < total; i++) {
    await page.waitForFunction(i => document.getElementById("tour-count").textContent === "Step " + (i + 1) + " of " + STEPS.length, i, {timeout: 10000}); await page.waitForTimeout(250);
    const stepOk = await page.evaluate(() => { const s = STEPS[tour.i], t = s.target && document.querySelector(s.target); if (!t) return 1; const a = document.getElementById("tour-spot").getBoundingClientRect(), b = t.getBoundingClientRect(); return a.left <= b.left && a.top <= b.top && a.right >= b.right && a.bottom >= b.bottom ? 1 : 0; });
    okSteps += stepOk; if (!stepOk) console.log('  step not highlighted:', i + 1, await page.evaluate(() => STEPS[tour.i].title));
    if (i < total - 1) await page.click("#tour-next");
  }
  check("tutorial highlights every step's target", okSteps === total, `${okSteps}/${total}`);
  await page.click("#tour-end"); await page.waitForTimeout(400);
  check("ending the tutorial restores the real view", before === await page.evaluate(() => JSON.stringify({n: nodes.size, name: META.name, m: mode3d, e: [...enabled].sort()})));
  check("no JavaScript errors", errors.length === 0, JSON.stringify(errors));
} finally { await browser.close(); server.kill(); }
process.exit(failed ? 1 : 0);
