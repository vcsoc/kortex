const invoke = window.__TAURI__.core.invoke;
let generation = "",
  offset = 0,
  origin = null,
  serial = 0,
  searchSerial = 0,
  selection = 0,
  filter = "",
  loading = false;
const say = (text) => ($("message").textContent = text);
function element(tag, text) {
  const node = document.createElement(tag);
  node.textContent = text;
  return node;
}
function row(n, label = n.name) {
  const b = element("button", label);
  b.className = "row";
  b.title = n.file_path;
  b.append(element("small", `${n.kind} / ${n.file_path}:${n.span.start_line}`));
  b.onclick = () => selectNode(n);
  return b;
}
function results(items) {
  $("results").replaceChildren(...items.map((n) => row(n)));
  if (!items.length) $("results").textContent = "No matching symbols";
}
async function request(op, args = {}) {
  const repo = $("repo").value,
    version = serial;
  try {
    const result = await invoke("inspect", {
      repo,
      op,
      args: { ...args, ...(generation ? { generation_id: generation } : {}) },
    });
    if (version !== serial) return null;
    if (result.data) {
      say(
        [
          result.index_status,
          result.partial ? "Partial evidence" : "",
          result.truncated ? "Result limited" : "",
          ...(result.warnings || []),
        ]
          .filter(Boolean)
          .join(" · "),
      );
    }
    return result;
  } catch (e) {
    if (version === serial) say(String(e));
    return null;
  }
}
function unpin() {
  origin = null;
  $("tracebar").hidden = true;
}
function resetInspector() {
  selected = null;
  selection++;
  $("actions").hidden = true;
  $("source").replaceChildren();
  $("neighbors").replaceChildren();
  $("analysis").replaceChildren();
  $("name").textContent = "Select a symbol";
  $("meta").textContent =
    "Click for source · Double-click to focus a neighborhood.";
}
async function overview(start = 0, reset = false) {
  const version = ++serial;
  searchSerial++;
  offset = start;
  loading = true;
  resetInspector();
  if (reset) {
    generation = "";
    unpin();
    $("folder").value = filter = "";
    $("stats").textContent = "";
    $("live").textContent = "Loading…";
  }
  $("search").value = "";
  $("results").replaceChildren();
  layout([], []);
  say("Reading local index…");
  const r = await request("overview", { offset, prefix: filter });
  if (version !== serial) return;
  loading = false;
  if (!r) {
    $("live").textContent = "Unavailable";
    return;
  }
  generation = r.generation_id;
  $("live").textContent = `${r.index_status} / ${generation.slice(0, 8)}`;
  $("stats").textContent =
    `${r.files} files · ${r.symbols} symbols · ${r.relationships} relationships · ${r.diagnostics} diagnostics`;
  $("prev").disabled = !offset;
  $("next").disabled = !r.more;
  $("page").textContent = 1 + offset / 180;
  results(r.nodes);
  layout(r.nodes, r.edges);
  say(
    `Page ${1 + offset / 180} · Links between displayed symbols only${r.truncated ? " · Edge limit reached" : ""} · Focus a symbol to follow cross-page links.`,
  );
}
async function selectNode(n) {
  selected = n;
  const id = ++selection;
  draw();
  $("name").textContent = n.name;
  $("meta").textContent = `${n.kind} / ${n.file_path}:${n.span.start_line}`;
  $("actions").hidden = false;
  $("analysis").replaceChildren();
  $("source").replaceChildren();
  neighbors();
  const s = await request("source", { symbol: n.symbol_id });
  if (!s || id !== selection) return;
  const pre = element("pre", "");
  s.lines.forEach((line, i) => {
    pre.append(element("small", String(i + s.first).padStart(4) + "  "));
    for (const token of line
      .split(
        /(\b(?:pub|fn|func|let|var|class|def|function|import|use|from|struct|const|return|if|else|for|while|match|enum|impl|async|await|export|extends|type|new|self|mut|true|false)\b|"[^"]*"|'[^']*')/g,
      )
      .entries()) {
      const [index, t] = token;
      pre.append(
        index % 2
          ? element(/^["']/.test(t) ? "em" : "b", t)
          : document.createTextNode(t),
      );
    }
    pre.append("\n");
  });
  $("source").replaceChildren(
    element("h3", s.symbol.language + " / Source"),
    pre,
  );
}
function neighbors() {
  const panel = $("neighbors");
  panel.replaceChildren();
  if (!selected) return;
  const type = $("relation").value;
  for (const e of edges) {
    if (type && type !== e.kind) continue;
    const out = e.source_id === selected.symbol_id;
    if (!out && e.target_id !== selected.symbol_id) continue;
    const n = out ? e.b : e.a;
    panel.append(
      row(
        n,
        `${out ? "→" : "←"} ${e.kind} · ${n.name} (${Math.round(e.confidence * 100)}%)`,
      ),
    );
  }
}
async function analyze(op) {
  if (!selected) return;
  const id = selection,
    args = { depth: Number($("depth").value), max_nodes: 180 };
  if (op === "trace") {
    if (!origin) return;
    Object.assign(args, { from: origin.symbol_id, to: selected.symbol_id });
  } else args.symbol = selected.symbol_id;
  const r = await request(op, args);
  if (!r || id !== selection) return;
  const d = r.data,
    panel = $("analysis");
  panel.replaceChildren();
  if (op === "graph") {
    layout(d.nodes, d.edges);
    results(d.nodes);
    neighbors();
    panel.textContent = `Focused · ${d.unresolved_relationships} unresolved / ${d.ambiguous_relationships} ambiguous`;
  }
  if (op === "impact") {
    panel.textContent = `Upstream · ${d.direct} direct / ${d.indirect} indirect · ${d.risk} estimated risk`;
    panel.append(...d.symbols.map((n) => row(n)));
  }
  if (op === "trace") {
    panel.textContent = d.found
      ? `${origin.name} → ${selected.name} · ${d.path.length} steps`
      : "No path found within the selected depth";
    for (const e of d.path || [])
      panel.append(
        element(
          "p",
          `${e.kind} · line ${e.source_span.start_line} · ${e.evidence}`,
        ),
      );
  }
}
const focusGraph = () => analyze("graph");
$("expand").onclick = focusGraph;
$("impact").onclick = () => analyze("impact");
$("pin").onclick = () => {
  origin = selected;
  $("tracebar").hidden = false;
  $("from").textContent = "From " + origin.name + " · select a destination";
};
$("trace").onclick = () => analyze("trace");
$("clear").onclick = unpin;
$("home").onclick = () => {
  filter = $("folder").value = "";
  overview();
};
$("refresh").onclick = () => overview(0, true);
$("repo").onchange = () => overview(0, true);
$("prev").onclick = () => overview(Math.max(0, offset - 180));
$("next").onclick = () => overview(offset + 180);
$("folder").onkeydown = (e) => {
  if (e.key === "Enter") {
    filter = e.target.value;
    overview();
  }
};
let debounce;
$("search").oninput = () => {
  clearTimeout(debounce);
  const text = $("search").value.trim(),
    seq = ++searchSerial;
  if (!text) {
    results(nodes);
    return;
  }
  debounce = setTimeout(async () => {
    if (seq !== searchSerial) return;
    const r = await request("query", { text, limit: 80, path_prefix: filter });
    if (r && seq === searchSerial) {
      results(r.data.items.map((i) => i.symbol));
      if (r.page?.next_cursor) say("First 80 matches · refine your search");
    }
  }, 250);
};
document.onkeydown = (e) => {
  if (e.key === "/" && e.target.tagName !== "INPUT") {
    e.preventDefault();
    $("search").focus();
  }
};
$("theme").onclick = () => {
  $("theme").textContent = document.body.classList.toggle("light")
    ? "Dark"
    : "Light";
  draw();
};
async function projects(first = false) {
  try {
    const { rows, initial } = await invoke("projects");
    const id = first && initial ? initial : $("repo").value || rows[0]?.[0];
    if (!rows.length || !rows.some((r) => r[0] === id)) {
      say("Project unavailable. Run kortex index . first.");
      return;
    }
    if (
      first ||
      JSON.stringify(rows.map((r) => r[0])) !==
        JSON.stringify([...$("repo").options].map((o) => o.value))
    ) {
      $("repo").replaceChildren(
        ...rows.map(([key, path]) => new Option(path, key)),
      );
      $("repo").value = id;
    }
    if (first || (!loading && rows.find((r) => r[0] === id)[2] !== generation))
      await overview(0, true);
  } catch (e) {
    say(String(e));
  }
}
projects(true);
setInterval(() => {
  if (!document.hidden) projects();
}, 5000);
