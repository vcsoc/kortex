const $ = (id) => document.getElementById(id);
// WebGL batches dependency lines; Canvas also handles software-only webviews.
function lineRenderer() {
  const gl = $("links").getContext("webgl");
  if (!gl) return null;
  const program = gl.createProgram();
  for (const [kind, src] of [
    [
      gl.VERTEX_SHADER,
      "attribute vec2 p; void main(){gl_Position=vec4(p,0.,1.);}",
    ],
    [
      gl.FRAGMENT_SHADER,
      "precision mediump float; void main(){gl_FragColor=vec4(.32,.57,.59,.65);}",
    ],
  ]) {
    const shader = gl.createShader(kind);
    gl.shaderSource(shader, src);
    gl.compileShader(shader);
    gl.attachShader(program, shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  gl.useProgram(program);
  const a = gl.getAttribLocation(program, "p");
  gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
  gl.enableVertexAttribArray(a);
  gl.vertexAttribPointer(a, 2, gl.FLOAT, false, 0, 0);
  return (vertices) => {
    gl.viewport(0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(vertices), gl.DYNAMIC_DRAW);
    gl.drawArrays(gl.LINES, 0, vertices.length / 2);
  };
}
const renderLines = lineRenderer(),
  canvas = $("map"),
  ctx = canvas.getContext("2d");
let nodes = [],
  edges = [],
  selected = null,
  scale = 1,
  dx = 0,
  dy = 0,
  w = 1,
  h = 1,
  drag = null;
function layout(items, links) {
  nodes = items.map((n, i) => ({
    ...n,
    x: 60 * Math.sqrt(i) * Math.cos(i * 2.4),
    y: 60 * Math.sqrt(i) * Math.sin(i * 2.4),
  }));
  const lookup = new Map(nodes.map((n) => [n.symbol_id, n]));
  edges = links
    .map((e) => ({
      ...e,
      a: lookup.get(e.source_id),
      b: lookup.get(e.target_id),
    }))
    .filter((e) => e.a && e.b);
  const type = $("relation");
  type.replaceChildren(
    new Option("All relationships", ""),
    ...[...new Set(edges.map((e) => e.kind))].map((k) => new Option(k, k)),
  );
  // Deterministic repulsion with weak springs along indexed edges.
  for (let pass = 0; pass < 55; pass++) {
    for (let i = 0; i < nodes.length; i++)
      for (let j = i + 1; j < nodes.length; j++) {
        const a = nodes[i],
          b = nodes[j],
          x = b.x - a.x,
          y = b.y - a.y,
          d = Math.hypot(x, y) || 1;
        if (d > 140) continue;
        const k = ((140 - d) * 0.18) / d;
        a.x -= k * x;
        a.y -= k * y;
        b.x += k * x;
        b.y += k * y;
      }
    for (const { a, b } of edges) {
      const x = b.x - a.x,
        y = b.y - a.y,
        k = Math.min(0.035, Math.max(0, (Math.hypot(x, y) - 140) * 0.0002));
      a.x += x * k;
      b.x -= x * k;
      a.y += y * k;
      b.y -= y * k;
    }
  }
  fit();
}
function fit() {
  const xs = nodes.map((n) => n.x),
    ys = nodes.map((n) => n.y);
  if (!nodes.length) {
    draw();
    return;
  }
  const l = Math.min(...xs),
    r = Math.max(...xs),
    t = Math.min(...ys),
    b = Math.max(...ys);
  scale = Math.max(0.04, Math.min(1.45, w / (r - l + 170), h / (b - t + 110)));
  dx = (w - (l + r) * scale) / 2;
  dy = (h - (t + b) * scale) / 2;
  draw();
}
function draw() {
  const css = getComputedStyle(document.body),
    color = (k) => css.getPropertyValue("--" + k),
    vertices = [];
  ctx.clearRect(0, 0, w, h);
  ctx.textAlign = "center";
  ctx.font = "12px monospace";
  ctx.strokeStyle = "#518b90";
  const visible = edges.filter(
    (e) => !$("relation").value || e.kind === $("relation").value,
  );
  for (const n of nodes) {
    n.sx = n.x * scale + dx;
    n.sy = n.y * scale + dy;
    n.r = Math.max(4, Math.min(14, 11 * scale));
  }
  for (const { a, b } of visible) {
    const angle = Math.atan2(b.sy - a.sy, b.sx - a.sx),
      x = b.sx - Math.cos(angle) * b.r,
      y = b.sy - Math.sin(angle) * b.r;
    const line = (u, v) => {
      if (renderLines)
        vertices.push(
          (u * 2) / w - 1,
          1 - (v * 2) / h,
          (x * 2) / w - 1,
          1 - (y * 2) / h,
        );
      else {
        ctx.beginPath();
        ctx.moveTo(u, v);
        ctx.lineTo(x, y);
        ctx.stroke();
      }
    };
    line(a.sx, a.sy);
    for (const d of [-0.45, 0.45])
      line(x - 7 * Math.cos(angle + d), y - 7 * Math.sin(angle + d));
  }
  renderLines?.(vertices);
  for (const n of nodes) {
    const active = n.symbol_id === selected?.symbol_id;
    ctx.fillStyle = color(
      active ? "amber" : n.kind === "file" ? "sky" : "mint",
    );
    ctx.beginPath();
    ctx.arc(n.sx, n.sy, n.r, 0, Math.PI * 2);
    ctx.fill();
    if (active) {
      ctx.strokeStyle = color("amber");
      ctx.beginPath();
      ctx.arc(n.sx, n.sy, n.r + 5, 0, Math.PI * 2);
      ctx.stroke();
    }
    if (scale > 0.48 || active || nodes.length < 12) {
      ctx.fillStyle = color("ink");
      ctx.fillText(n.name.slice(0, 24), n.sx, n.sy + n.r + 17, 128);
    }
  }
  $("counts").textContent =
    `${nodes.length} nodes / ${visible.length} links in view`;
}
function zoom(f, x = w / 2, y = h / 2) {
  const z = Math.min(6, Math.max(0.04, scale * f));
  dx = x - ((x - dx) * z) / scale;
  dy = y - ((y - dy) * z) / scale;
  scale = z;
  draw();
}
const hit = (e) =>
  nodes.find((n) => Math.hypot(n.sx - e.offsetX, n.sy - e.offsetY) < n.r + 5);
canvas.onwheel = (e) => {
  e.preventDefault();
  zoom(Math.exp(-e.deltaY * 0.002), e.offsetX, e.offsetY);
};
canvas.onpointerdown = (e) => {
  canvas.setPointerCapture(e.pointerId);
  drag = { node: hit(e), x: e.offsetX, y: e.offsetY, moved: false };
};
canvas.onpointermove = (e) => {
  let tip = $("tip");
  tip.hidden = true;
  if (!drag) {
    const n = hit(e);
    canvas.style.cursor = n ? "pointer" : "grab";
    if (n) {
      tip.textContent = n.name + " / " + n.kind;
      tip.hidden = false;
      tip.style.left = Math.max(0, Math.min(w - 225, e.offsetX + 14)) + "px";
      tip.style.top = Math.max(0, e.offsetY - 44) + "px";
    }
    return;
  }
  let x = e.offsetX - drag.x,
    y = e.offsetY - drag.y;
  if (!drag.moved && Math.hypot(x, y) < 3) return;
  drag.moved = true;
  drag.x = e.offsetX;
  drag.y = e.offsetY;
  if (drag.node) {
    drag.node.x += x / scale;
    drag.node.y += y / scale;
  } else {
    dx += x;
    dy += y;
  }
  draw();
};
canvas.onpointerup = () => {
  if (drag?.node && !drag.moved) selectNode(drag.node);
  drag = null;
};
canvas.onpointercancel = () => (drag = null);
canvas.onpointerleave = () => ($("tip").hidden = true);
canvas.ondblclick = (e) => {
  if (hit(e)) focusGraph();
};
$("plus").onclick = () => zoom(1.35);
$("minus").onclick = () => zoom(1 / 1.35);
$("fit").onclick = fit;
$("relation").onchange = () => {
  draw();
  neighbors();
};
new ResizeObserver(() => {
  w = canvas.clientWidth;
  h = canvas.clientHeight;
  for (const c of [canvas, $("links")]) {
    c.width = w * devicePixelRatio;
    c.height = h * devicePixelRatio;
  }
  ctx.scale(devicePixelRatio, devicePixelRatio);
  fit();
}).observe($("stage"));
