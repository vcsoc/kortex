// Browser-level regression checks for the shared explorer UI (served by `kortex view --browser`).
// Usage: node explorer.mjs <indexed-project-dir>
// Env:   KORTEX_BIN (default: target/release/kortex), CHROME (Chrome/Chromium executable),
//        PLAYWRIGHT_CORE (path to playwright-core's index.mjs; default web/node_modules).
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import path from "node:path";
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
  await page.mouse.move(700, 62); await page.waitForTimeout(100);
  check("no tooltip over the filter pills", await page.evaluate(() => document.getElementById("tip").style.display !== "block"));
  await page.mouse.move(700, 400); await page.waitForTimeout(100);
  // Tutorial: every step highlights its target, and ending restores the real view.
  const before = await page.evaluate(() => JSON.stringify({n: nodes.size, name: META.name, m: mode3d, e: [...enabled].sort()}));
  await page.click("#menuBtn"); await page.click("#menu >> text=Tutorial"); await page.waitForSelector("#tour:not(.hidden)");
  const total = await page.evaluate(() => STEPS.length); let okSteps = 0;
  for (let i = 0; i < total; i++) {
    await page.waitForFunction(i => document.getElementById("tour-count").textContent === "Step " + (i + 1) + " of " + STEPS.length, i, {timeout: 10000}); await page.waitForTimeout(250);
    okSteps += await page.evaluate(() => { const s = STEPS[tour.i], t = s.target && document.querySelector(s.target); if (!t) return 1; const a = document.getElementById("tour-spot").getBoundingClientRect(), b = t.getBoundingClientRect(); return a.left <= b.left && a.top <= b.top && a.right >= b.right && a.bottom >= b.bottom ? 1 : 0; });
    if (i < total - 1) await page.click("#tour-next");
  }
  check("tutorial highlights every step's target", okSteps === total, `${okSteps}/${total}`);
  await page.click("#tour-end"); await page.waitForTimeout(400);
  check("ending the tutorial restores the real view", before === await page.evaluate(() => JSON.stringify({n: nodes.size, name: META.name, m: mode3d, e: [...enabled].sort()})));
  check("no JavaScript errors", errors.length === 0, JSON.stringify(errors));
} finally { await browser.close(); server.kill(); }
process.exit(failed ? 1 : 0);
