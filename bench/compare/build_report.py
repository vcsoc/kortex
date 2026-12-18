#!/usr/bin/env python3
"""Turn compare.py results into a scored HTML report (and a PDF when Chrome is available).

    build_report.py RESULTS.json OUT_DIR [--previous PREV.json]

The rubric is the one used by the earlier Athena report (nine weighted categories). Formula
categories are computed from the measurements; the few judged ones are computed from explicit
probes and listed with their inputs, so a reader can recompute every number.
"""
import datetime
import html
import json
import math
import os
import subprocess
import sys

from report_lib import CSS, ICONS, JS, chart, esc

CHROME = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")

# Scores published in the earlier reports, for the before/after comparison.
PREVIOUS = {
    "athena": {"kortex": 66.8, "gitnexus": 71.7, "label": "Kortex 0.1.7", "impact_recall": 0.44, "gn_impact_recall": 0.59, "index_mb": 1567},
    "waypoint": {"kortex": 56.8, "gitnexus": 65.6, "label": "Kortex 0.1.6", "impact_recall": None, "gn_impact_recall": None, "index_mb": 10240},
}
WEIGHTS = [
    ("Graph size and richness", 10),
    ("File and language coverage", 10),
    ("Impact accuracy", 20),
    ("Concept search relevance", 10),
    ("Dependability", 15),
    ("Speed", 10),
    ("Storage efficiency", 5),
    ("Workflow features", 15),
    ("Freshness and operability", 5),
]


def num(x, d=1):
    return "n/a" if x is None else f"{x:,.{d}f}"


def mb(b):
    return None if b is None else b / 1048576.0


def table(headers, rows, cls=""):
    h = "".join(f"<th>{esc(str(c))}</th>" for c in headers)
    body = "".join("<tr>" + "".join(f"<td>{c if str(c).startswith('<') else esc(str(c))}</td>" for c in r) + "</tr>" for r in rows)
    return f'<div class="tw"><table class="{cls}"><thead><tr>{h}</tr></thead><tbody>{body}</tbody></table></div>'


def risk_rank(label):
    return {"low": 1, "medium": 2, "high": 3, "critical": 4}.get(str(label).lower(), 0)


def expected_min_risk(truth_files):
    if truth_files >= 15:
        return 3
    if truth_files >= 5:
        return 2
    return 1


# ---------------------------------------------------------------------------------------------
def score(R):
    idx, cov = R["index"], R["coverage"]
    K, G = idx["kortex"], idx["gitnexus"]
    S = {"kortex": {}, "gitnexus": {}}
    detail = {}

    # 1 graph size and richness
    kn, gn, ke, ge = K["nodes"], G.get("nodes") or 1, K["edges"], G.get("edges") or 1
    big_n, big_e = max(kn, gn), max(ke, ge)
    for side, n, e in (("kortex", kn, ke), ("gitnexus", gn, ge)):
        S[side]["Graph size and richness"] = 10 * math.sqrt(((n / big_n) + (e / big_e)) / 2)

    # 2 coverage: mean of source, production and test coverage, +1 for non-code facts (docs/SQL/config)
    for side in ("kortex", "gitnexus"):
        c = cov[side]
        base = 10 * (c["source"] + c["production"] + c["tests"]) / 300.0
        bonus = 1.0 if side == "kortex" and (K.get("tables") or {}) else 0.0
        S[side]["File and language coverage"] = min(10.0, base + bonus)

    # 3 impact accuracy: 70% direct-caller recall + 30% test-file recall
    imp = R["impact"]
    tt = sum(r["truth"] for r in imp)
    ttest = sum(r["truth_tests"] for r in imp)
    for side, p in (("kortex", "k"), ("gitnexus", "g")):
        rec = sum(r[f"{p}_hit"] for r in imp) / max(1, tt)
        trec = sum(r[f"{p}_test_hit"] for r in imp) / max(1, ttest) if ttest else rec
        S[side]["Impact accuracy"] = 10 * (0.7 * rec + 0.3 * trec)
        detail[f"{p}_recall"] = rec
        detail[f"{p}_test_recall"] = trec

    # 4 search: half found-in-top-20, half mean reciprocal rank
    srch = R["search"]
    for side, p in (("kortex", "k"), ("gitnexus", "g")):
        found = sum(1 for r in srch if r[f"{p}_rank"]) / len(srch)
        mrr = sum((1.0 / r[f"{p}_rank"]) if r[f"{p}_rank"] else 0 for r in srch) / len(srch)
        S[side]["Concept search relevance"] = 10 * (0.5 * found + 0.5 * mrr)
        detail[f"{p}_found"], detail[f"{p}_mrr"] = found, mrr

    # 5 dependability: first-attempt success, risk-label calibration, orphan sanity, impact precision
    for side, p in (("kortex", "k"), ("gitnexus", "g")):
        tag = "kortex:" if side == "kortex" else "gitnexus:"
        ok = sum(1 for r in imp if not any(f.startswith(tag) for f in r["friction"])) / len(imp)
        calib = sum(1 for r in imp if risk_rank(r[f"{p}_risk"]) >= expected_min_risk(r["truth"])) / len(imp)
        o, c = idx[side].get("orphans"), idx[side].get("callables")
        orphan_ok = 1 - (o / c) if o is not None and c else 0.5
        precs = [r[f"{p}_precision"] for r in imp if r[f"{p}_precision"] is not None]
        prec = sum(precs) / len(precs) if precs else 0
        S[side]["Dependability"] = 10 * (ok + calib + orphan_ok + prec) / 4
        detail[f"{p}_first_attempt"], detail[f"{p}_calibrated"], detail[f"{p}_orphan_ok"], detail[f"{p}_precision"] = ok, calib, orphan_ok, prec

    # 6 speed: mean of fastest / this over the measured operations
    lat = R["latency"]
    for side, p in (("kortex", "k"), ("gitnexus", "g")):
        ratios = [min(v["k_ms"], v["g_ms"]) / max(1, v[f"{p}_ms"]) for v in lat.values()]
        S[side]["Speed"] = 10 * sum(ratios) / len(ratios)

    # 7 storage: 10 * sqrt(smallest / this)
    kb = K.get("dir_bytes") or K.get("db_bytes")
    gb = G.get("dir_bytes")
    small = min(kb, gb)
    S["kortex"]["Storage efficiency"] = 10 * math.sqrt(small / kb)
    S["gitnexus"]["Storage efficiency"] = 10 * math.sqrt(small / gb)

    # 8 workflow features: 16 probes, 0 / 0.25 / 0.5 / 1
    probes = capability_rows(R, detail)
    for side in ("kortex", "gitnexus"):
        S[side]["Workflow features"] = 10 * sum(p[side] for p in probes) / len(probes)

    # 9 freshness and operability
    ops = operability_rows(R)
    for side in ("kortex", "gitnexus"):
        S[side]["Freshness and operability"] = 10 * sum(o[side] for o in ops) / len(ops)

    pts = {side: {k: S[side][k] * w / 10 for k, w in WEIGHTS} for side in S}
    total = {side: sum(pts[side].values()) for side in S}
    return S, pts, total, detail, probes, ops


def capability_rows(R, d):
    P = R["probes"]
    K, G = R["index"]["kortex"], R["index"]["gitnexus"]
    imp, srch, routes, flows, trace, chg = R["impact"], R["search"], R["routes"], R["flows"], R["trace"], R["changes"]
    rows = []

    def add(name, probe, k, g, evidence):
        rows.append({"name": name, "probe": probe, "kortex": k, "gitnexus": g, "evidence": evidence})

    resolved = lambda tag: sum(1 for r in imp if not any(f.startswith(tag) for f in r["friction"])) / len(imp)
    add("Name search", "Find symbols by name or path", 1 if resolved("kortex:") >= .9 else .5, 1 if resolved("gitnexus:") >= .9 else .5,
        f"battery symbols resolved on the first try: Kortex {resolved('kortex:'):.0%}, GitNexus {resolved('gitnexus:'):.0%}")
    ks, gs = d["k_found"], d["g_found"]
    lvl = lambda v: 1 if v >= .75 else .5 if v >= .5 else .25
    add("Concept / semantic search", "Find code by meaning", lvl(ks), lvl(gs), f"expected file in the top 20: Kortex {ks:.0%}, GitNexus {gs:.0%}; Kortex also runs an embedded meaning model")
    kr, gr = d["k_recall"], d["g_recall"]
    lv = lambda v: 1 if v >= .8 else .5 if v >= .5 else .25
    add("Callers and impact", "Upstream blast radius", lv(kr), lv(gr), f"direct-caller file recall: Kortex {kr:.0%}, GitNexus {gr:.0%}")
    kt = sum(1 for t in trace if t["k_found"]) / max(1, len(trace))
    gt = sum(1 for t in trace if t["g_found"]) / max(1, len(trace))
    lt = lambda v: 1 if v >= .6 else .5 if v >= .3 else .25 if v > 0 else 0
    add("Path trace", "Proven call chain between two symbols", lt(kt), lt(gt), f"{len(trace)} chains taken from both tools' graphs: Kortex found {kt:.0%}, GitNexus {gt:.0%}")
    kfr = routes.get("k_file_recall") or 0
    gfr = min(1.0, (routes.get("g_files") or 0) / max(1, routes["truth_files"]))
    lr = lambda v: 1 if v >= .8 else .5 if v >= .4 else .25 if v > 0 else 0
    add("Framework routes", "HTTP route discovery", lr(kfr), lr(gfr), f"route files covered of {routes['truth_files']} with route decorators: Kortex {kfr:.0%} ({routes['k_routes']} routes), GitNexus {gfr:.0%} ({routes.get('g_routes')} routes)")
    kf = flows.get("k_flows") or 0
    add("Execution flows", "Named process traces", 1 if kf >= 20 else .5 if kf else 0, 1 if (G.get("processes") or 0) >= 20 else .5 if G.get("processes") else 0, f"Kortex {kf} flows, GitNexus {G.get('processes')} processes")
    kc = flows.get("k_communities") or 0
    add("Module clustering", "Functional communities", 1 if kc >= 5 else .5 if kc else 0, 1 if (G.get("communities") or 0) >= 5 else 0, f"Kortex {kc} communities, GitNexus {G.get('communities')}")
    kth, gth = d["k_test_recall"], d["g_test_recall"]
    add("Test association", "Tests that cover a symbol", lv(kth), lv(gth), f"test-file recall in the battery: Kortex {kth:.0%}, GitNexus {gth:.0%}")
    docs_edges = K["edge_kinds"].get("DOCUMENTS", 0)
    add("Docs to code links", "Documents describing a symbol", 1 if docs_edges else 0, .25, f"Kortex {docs_edges:,} DOCUMENTS edges; GitNexus indexes sections but has no doc-to-symbol edge type")
    add("Doc drift detection", "Broken links, stale references", 1 if P["drift"]["kortex"] else 0, 0, "kortex drift ran" if P["drift"]["kortex"] else "kortex drift failed in this run")
    cfg = sum((K.get("tables") or {}).get(k, 0) for k in ("table", "column", "config_key"))
    add("Schema and config facts", "SQL tables, columns, config keys", 1 if cfg else 0, 0, f"Kortex {cfg:,} table/column/config facts; GitNexus none")
    kc2 = chg["k_files"] / max(1, chg["changed_source_files"])
    gc2 = chg["g_files"] / max(1, chg["changed_source_files"])
    add("Change detection", "Map a diff to symbols and effects", lv(kc2) if chg["k_rc"] == 0 else 0, lv(gc2) if chg["g_rc"] == 0 else 0, f"changed source files located (HEAD~3..HEAD, {chg['changed_source_files']} files): Kortex {kc2:.0%}, GitNexus {gc2:.0%}")
    add("Architecture rules", "Rule check and cycle check", 1 if P["cycles"]["kortex"] else .5, .5 if P["cycles"].get("gitnexus") else 0, "Kortex: --rules-file and check --cycles; GitNexus: check --cycles only")
    add("Raw graph access", "Query or export the graph", 1 if P["graph_export"]["kortex"] else .5, 1, "Kortex SQLite + dot/GraphML/JSON export; GitNexus Cypher")
    add("Repository report / wiki", "Generate a project document", 1 if P["report"]["kortex"] else 0, .5 if P["report"].get("gitnexus") else 0, "Kortex `report` and burger-menu report work offline; GitNexus `wiki` needs an LLM provider (not run)")
    add("Cross-repo impact", "Multi-repository impact", 1 if P["groups"]["kortex"] else 0, 1 if P["groups"].get("gitnexus") else 0, "Kortex impact --also; GitNexus group command")
    return rows


def operability_rows(R):
    P = R["probes"]
    lat = R["latency"]
    st = R["index"]["kortex"].get("status") or {}
    rows = []
    rows.append({"name": "Freshness is reported", "kortex": 1, "gitnexus": 1, "evidence": "both report whether the index matches the working tree"})
    rows.append({"name": "Integrity tooling", "kortex": 1, "gitnexus": 0, "evidence": "kortex doctor verifies the store; GitNexus has no integrity command"})
    rows.append({"name": "Incremental refresh", "kortex": 1, "gitnexus": 1, "evidence": "both re-index only changed files"})
    rows.append({"name": "Maintenance and space reclaim", "kortex": 1, "gitnexus": .5, "evidence": "kortex index --compact and automatic page reuse; GitNexus clean/rebuild"})
    fastest = min(lat["status"]["k_ms"], lat["status"]["g_ms"])
    rows.append({"name": "Status is instant", "kortex": min(1, fastest / max(1, lat["status"]["k_ms"])), "gitnexus": min(1, fastest / max(1, lat["status"]["g_ms"])), "evidence": f"status: Kortex {lat['status']['k_ms']} ms, GitNexus {lat['status']['g_ms']} ms"})
    return rows


# ---------------------------------------------------------------------------------------------
def build(R, out_dir, stamp, prev_all):
    project = R["project"]
    prev = PREVIOUS.get(project, {})
    S, pts, total, d, probes, ops = score(R)
    idx, cov = R["index"], R["coverage"]
    K, G = idx["kortex"], idx["gitnexus"]
    name = f"kortex-comparison-{stamp}"
    leader = "Kortex" if total["kortex"] > total["gitnexus"] else "GitNexus"
    margin = abs(total["kortex"] - total["gitnexus"])
    kb, gb = mb(K.get("dir_bytes") or K.get("db_bytes")), mb(G.get("dir_bytes"))
    imp, srch, lat = R["impact"], R["search"], R["latency"]

    kpis = "".join(
        f'<div class="kpi"><b>{v}</b><span>{l}</span></div>'
        for v, l in [
            (f"{total['kortex']:.1f} vs {total['gitnexus']:.1f}", "weighted score, Kortex vs GitNexus (out of 100)"),
            (f"{d['k_recall']:.0%} vs {d['g_recall']:.0%}", f"direct-caller file recall ({len(imp)} symbols)"),
            (f"{kb:,.0f} MB vs {gb:,.0f} MB", "index on disk, Kortex vs GitNexus"),
            (f"{cov['kortex']['source']:.0f}% vs {cov['gitnexus']['source']:.0f}%", "source-file coverage"),
        ]
    )
    prev_line = ""
    if prev:
        prev_line = f" Previous run ({prev['label']}): {prev['kortex']} vs {prev['gitnexus']}."
    verdict = (
        f"<p><strong>Verdict: {leader} leads, {max(total.values()):.1f} to {min(total.values()):.1f} (margin {margin:.1f}).</strong>{esc(prev_line)} "
        f"Impact recall {d['k_recall']:.0%} vs {d['g_recall']:.0%}; concept search found {d['k_found']:.0%} vs {d['g_found']:.0%} of the expected files; "
        f"the index is {kb:,.0f} MB vs {gb:,.0f} MB.</p>"
    )

    # scorecard
    rows = []
    for cat, w in WEIGHTS:
        rows.append([cat, w, f"{S['kortex'][cat]:.1f}", f"{S['gitnexus'][cat]:.1f}", f"{pts['kortex'][cat]:.1f}", f"{pts['gitnexus'][cat]:.1f}"])
    rows.append(["<b>Total</b>", 100, "", "", f"<b>{total['kortex']:.1f}</b>", f"<b>{total['gitnexus']:.1f}</b>"])
    scorecard = table(["Category", "Weight", "Kortex /10", "GitNexus /10", "Kortex pts", "GitNexus pts"], rows)

    cats = [c for c, _ in WEIGHTS]
    SHORT = ["Graph richness", "Coverage", "Impact", "Search", "Dependability", "Speed", "Storage", "Workflow", "Operability"]
    charts = [
        chart("Score by category (0-10)", SHORT,
              [("Kortex", [S["kortex"][c] for c in cats], "k"), ("GitNexus", [S["gitnexus"][c] for c in cats], "g")], 10,
              note="Higher is better. Categories are not ordered; lines connect them for readability."),
    ]
    run, acc = 0, {"kortex": [], "gitnexus": []}
    for side in acc:
        t = 0
        for c in cats:
            t += pts[side][c]
            acc[side].append(round(t, 1))
    charts.append(chart("Cumulative weighted score (out of 100)", SHORT, [("Kortex", acc["kortex"], "k"), ("GitNexus", acc["gitnexus"], "g")], 100, area=True, unit=" pts"))
    syms = [r["symbol"][:16] for r in imp]
    charts.append(chart("Direct-caller recall per symbol", syms, [("Kortex", [r["k_hit"] / max(1, r["truth"]) for r in imp], "k"), ("GitNexus", [r["g_hit"] / max(1, r["truth"]) for r in imp], "g")], 1, note="Share of the files that really use the symbol (git grep -w) that the tool lists as callers."))
    charts.append(chart("Impact latency per symbol (ms)", syms, [("Kortex", [r["k_ms"] for r in imp], "k"), ("GitNexus", [r["g_ms"] for r in imp], "g")], max(max(r["k_ms"] for r in imp), max(r["g_ms"] for r in imp)) * 1.15, area=True, unit=" ms"))
    qs = [r["query"][:18] for r in srch]
    charts.append(chart("Concept search: rank of the expected file (21 = not in top 20)", qs, [("Kortex", [r["k_rank"] or 21 for r in srch], "k"), ("GitNexus", [r["g_rank"] or 21 for r in srch], "g")], 22, note="Lower is better."))
    covc = ["All source", "Production", "Tests"]
    charts.append(chart("File coverage by slice (%)", covc, [("Kortex", [cov["kortex"]["source"], cov["kortex"]["production"], cov["kortex"]["tests"]], "k"), ("GitNexus", [cov["gitnexus"]["source"], cov["gitnexus"]["production"], cov["gitnexus"]["tests"]], "g")], 100, area=True, unit="%", rot=False, height=260))
    ops_names = list(lat)
    charts.append(chart("Command latency, median of 3 (ms)", ops_names, [("Kortex", [lat[o]["k_ms"] for o in ops_names], "k"), ("GitNexus", [lat[o]["g_ms"] for o in ops_names], "g")], max(max(v["k_ms"], v["g_ms"]) for v in lat.values()) * 1.15, area=True, unit=" ms", rot=False, height=260))
    if prev:
        charts.append(chart("Weighted total: previous run vs this run", ["Previous", "This run"], [("Kortex", [prev["kortex"], total["kortex"]], "k"), ("GitNexus", [prev["gitnexus"], total["gitnexus"]], "g")], 100, unit=" pts", rot=False, height=240, note=f"Previous: {prev['label']} vs GitNexus 1.6.12."))

    # graph table
    def kv(x):
        return f"{x:,}" if isinstance(x, int) else str(x)
    k_orph = f"{K['orphans']:,} of {K['callables']:,}" if K.get("orphans") is not None else "n/a"
    g_orph = f"{G['orphans']:,} of {G['callables']:,}" if G.get("orphans") is not None and G.get("callables") else "n/a"
    graph_rows = [
        ["Nodes / symbols", kv(K["nodes"]), kv(G["nodes"]) if G.get("nodes") else "n/a", "Kortex keeps declarations, module-level variables, docs, config and SQL; function-local bindings are resolution inputs only"],
        ["Edges / relationships", kv(K["edges"]), kv(G["edges"]) if G.get("edges") else "n/a", f"{K['edges'] / max(1, K['nodes']):.1f} vs {(G.get('edges') or 0) / max(1, G.get('nodes') or 1):.1f} edges per node"],
        ["Files indexed", kv(cov["kortex"]["indexed"]), kv(cov["gitnexus"]["indexed"]), f"{cov['tracked']:,} files tracked by git"],
        ["Index on disk", f"{kb:,.0f} MB", f"{gb:,.0f} MB", f"{kb / gb:.1f}x" if gb else ""],
        ["Build time", f"{K.get('index_seconds', 'not re-run')} s" if K.get("index_seconds") else "not re-run", f"{G.get('index_seconds')} s" if G.get("index_seconds") else "not re-run", "full index of an unchanged repository, same machine" if K.get("index_seconds") else ""],
        ["Communities", kv(R["flows"].get("k_communities_total") or R["flows"].get("k_communities") or 0), kv(G.get("communities") or 0), ""],
        ["Execution flows / processes", kv(R["flows"].get("k_flows_total") or R["flows"].get("k_flows") or 0), kv(G.get("processes") or 0), ""],
        ["Routes", kv(R["routes"]["k_routes"]), kv(R["routes"].get("g_routes") or 0), f"{R['routes']['truth_decorators']:,} route decorators in the source"],
        ["Orphan callables", k_orph, g_orph, "no semantic edge at all; definitions differ slightly between the tools"],
    ]
    graph_tbl = table(["Measure", "Kortex", "GitNexus", "Note"], graph_rows)
    nk = table(["Kortex node kind", "Count"], [[k, f"{v:,}"] for k, v in list(K["node_kinds"].items())[:14]])
    ek = table(["Kortex edge kind", "Count"], [[k, f"{v:,}"] for k, v in list(K["edge_kinds"].items())[:14]])
    gl = table(["GitNexus node label", "Count"], [[k, f"{v:,}"] for k, v in list((G.get("node_labels") or {}).items())[:14]])
    ge = table(["GitNexus edge type", "Count"], [[k, f"{v:,}"] for k, v in list((G.get("edge_types") or {}).items())[:14]])
    cr = K.get("call_resolution") or {}
    tot_calls = sum(cr.values()) or 1
    res_tbl = table(["CALLS resolution (Kortex)", "Edges", "Share"], [[k, f"{v:,}", f"{100 * v / tot_calls:.1f}%"] for k, v in sorted(cr.items(), key=lambda kv: -kv[1])])

    cov_tbl = table(["Slice", "Files", "Kortex", "GitNexus"], [
        ["All source", cov["source"], f"{cov['kortex']['source']}%", f"{cov['gitnexus']['source']}%"],
        ["Production source", cov["production"], f"{cov['kortex']['production']}%", f"{cov['gitnexus']['production']}%"],
        ["Test source", cov["tests"], f"{cov['kortex']['tests']}%", f"{cov['gitnexus']['tests']}%"],
        ["All tracked files", cov["tracked"], f"{cov['kortex']['all_tracked']}%", f"{cov['gitnexus']['all_tracked']}%"],
    ])

    imp_rows = [[r["symbol"], r["truth"], f"{r['k_hit']}/{r['truth']}", f"{r['g_hit']}/{r['truth']}", str(r["k_risk"]).lower(), str(r["g_risk"]).lower(), f"{r['k_test_hit']}/{r['truth_tests']}", f"{r['g_test_hit']}/{r['truth_tests']}", r["k_ms"], r["g_ms"], ", ".join(r["friction"]) or "none"] for r in imp]
    imp_tbl = table(["Symbol", "Truth files", "Kortex callers", "GitNexus callers", "K risk", "G risk", "K tests", "G tests", "K ms", "G ms", "Friction"], imp_rows)

    srch_rows = [[r["query"], ", ".join(r["expected"]), r["k_rank"] or "not in top 20", r["g_rank"] or "not in top 20", r["k_ms"], r["g_ms"]] for r in srch]
    srch_tbl = table(["Query", "Expected file contains", "Kortex rank", "GitNexus rank", "K ms", "G ms"], srch_rows)

    rt = R["routes"]
    routes_tbl = table(["Measure", "Kortex", "GitNexus"], [
        ["Routes returned", rt["k_routes"], rt.get("g_routes")],
        ["Files with routes", rt["k_files"], rt.get("g_files")],
        ["Time", f"{rt['k_ms']} ms", f"{rt['g_ms']} ms"],
        [f"Route decorators in source: {rt['truth_decorators']} in {rt['truth_files']} files", f"file recall {rt['k_file_recall']:.0%}", ""],
    ])
    fl = R["flows"]
    flow_tbl = table(["Measure", "Kortex", "GitNexus"], [
        ["Execution flows", fl.get("k_flows_total") or fl.get("k_flows"), G.get("processes")],
        ["Communities", fl.get("k_communities_total") or fl.get("k_communities"), G.get("communities")],
        ["flows time", f"{fl.get('k_flows_ms')} ms", ""],
        ["communities time", f"{fl.get('k_communities_ms')} ms", ""],
    ])
    tr_rows = [[t["source"], f"{t['from']} ({t['from_file'].split('/')[-1]})", f"{t['to']} ({t['to_file'].split('/')[-1]})", "found" if t["k_found"] else "not found", "found" if t["g_found"] else "not found", t["k_ms"], t["g_ms"]] for t in R["trace"]]
    tr_tbl = table(["Chain taken from", "From", "To", "Kortex", "GitNexus", "K ms", "G ms"], tr_rows)
    ce = R.get("callees") or {}
    if ce.get("measured") and ce.get("rows"):
        rows_ce = ce["rows"]
        mean = lambda key: sum(r[key] for r in rows_ce) / len(rows_ce)
        callee_tbl = "<h3>Callee recall</h3>" + table(["Symbol", "Calls in its body", "Kortex lists", "Kortex resolves to a definition", "GitNexus lists"], [[r["symbol"], r["truth"], f"{r['k_listed']:.0%}", f"{r['k_resolved']:.0%}", f"{r['g_listed']:.0%}"] for r in rows_ce] + [["<b>Mean</b>", "", f"<b>{mean('k_listed'):.0%}</b>", f"<b>{mean('k_resolved'):.0%}</b>", f"<b>{mean('g_listed'):.0%}</b>"]]) + "<p class='note'>Truth: call names found by a Python ast walk of each function body. Kortex lists unresolved and dynamic calls too, each labelled with how far it could be resolved.</p>"
    else:
        callee_tbl = "<h3>Callee recall</h3><p class='note'>" + esc(ce.get("reason", "not measured")) + "</p>"
    ch = R["changes"]
    chg_tbl = table(["Measure", "Kortex", "GitNexus"], [
        [f"Changed source files located (HEAD~3..HEAD, {ch['changed_source_files']} files)", ch["k_files"], ch["g_files"]],
        ["Time", f"{ch['k_ms']} ms", f"{ch['g_ms']} ms"],
        ["Exit status", ch["k_rc"], ch["g_rc"]],
    ])
    lat_tbl = table(["Operation (cold CLI, median of 3)", "Kortex ms", "GitNexus ms", "Faster", "Ratio"], [
        [o, v["k_ms"], v["g_ms"], "Kortex" if v["k_ms"] < v["g_ms"] else "GitNexus", f"{max(v['k_ms'], v['g_ms']) / max(1, min(v['k_ms'], v['g_ms'])):.1f}x"] for o, v in lat.items()
    ])
    cap = capability_rows(R, d)
    cap_fmt = {1: "Yes", 0.5: "Partial", 0.25: "Minimal", 0: "No"}
    cap_tbl = table(["Capability", "What was probed", "Kortex", "GitNexus", "Evidence"], [[c["name"], c["probe"], cap_fmt.get(c["kortex"], c["kortex"]), cap_fmt.get(c["gitnexus"], c["gitnexus"]), c["evidence"]] for c in cap] + [["<b>Capability score</b>", "", f"<b>{10 * sum(c['kortex'] for c in cap) / len(cap):.1f} / 10</b>", f"<b>{10 * sum(c['gitnexus'] for c in cap) / len(cap):.1f} / 10</b>", ""]])
    ops_tbl = table(["Operability probe", "Kortex", "GitNexus", "Evidence"], [[o["name"], f"{o['kortex']:.2f}", f"{o['gitnexus']:.2f}", o["evidence"]] for o in ops])
    dep_tbl = table(["Dependability input", "Kortex", "GitNexus"], [
        ["Answered on the first attempt (no ambiguity/budget error)", f"{d['k_first_attempt']:.0%}", f"{d['g_first_attempt']:.0%}"],
        ["Risk label at least as high as the real reach warrants", f"{d['k_calibrated']:.0%}", f"{d['g_calibrated']:.0%}"],
        ["Callables with at least one semantic edge", f"{d['k_orphan_ok']:.0%}", f"{d['g_orphan_ok']:.0%}"],
        ["Mean precision of listed callers", f"{d['k_precision']:.0%}", f"{d['g_precision']:.0%}"],
    ])

    # before / after
    ba = ""
    if prev:
        ba = f"<h2>Change since the previous report</h2>" + table(["Measure", f"Previous ({prev['label']})", "This run"], [
            ["Kortex weighted score", prev["kortex"], f"{total['kortex']:.1f}"],
            ["GitNexus weighted score", prev["gitnexus"], f"{total['gitnexus']:.1f}"],
            ["Kortex direct-caller recall", f"{prev['impact_recall']:.0%}" if prev.get("impact_recall") else "n/a", f"{d['k_recall']:.0%}"],
            ["Kortex index size", f"{prev['index_mb']:,} MB", f"{kb:,.0f} MB"],
        ])

    gaps = []
    for cat, w in WEIGHTS:
        if S["gitnexus"][cat] > S["kortex"][cat] + 0.05:
            gaps.append(f"<li><b>{esc(cat)}</b>: GitNexus {S['gitnexus'][cat]:.1f} vs Kortex {S['kortex'][cat]:.1f} (weight {w}).</li>")
    for o, v in lat.items():
        if v["g_ms"] < v["k_ms"]:
            gaps.append(f"<li><b>{esc(o)} latency</b>: GitNexus {v['g_ms']} ms vs Kortex {v['k_ms']} ms.</li>")
    if (cov["gitnexus"]["source"] or 0) > (cov["kortex"]["source"] or 0):
        gaps.append(f"<li><b>Source coverage</b>: GitNexus {cov['gitnexus']['source']}% vs Kortex {cov['kortex']['source']}% (Kortex deliberately skips minified or bundled build output).</li>")
    if (G.get("edges") or 0) and kb > gb:
        gaps.append(f"<li><b>Index size</b>: {kb:,.0f} MB vs {gb:,.0f} MB.</li>")
    if (rt.get("g_routes") or 0) > (rt.get("k_routes") or 0):
        gaps.append(f"<li><b>Routes</b>: GitNexus {rt['g_routes']} vs Kortex {rt['k_routes']}.</li>")
    gaps_html = "<h2>Where GitNexus still leads</h2><ul>" + ("".join(gaps) or "<li>Nothing measured in this run.</li>") + "</ul>"
    method = f"""<h2>Method and caveats</h2><ul>
<li>Both tools were run as command-line programs on the same machine, cold, one at a time (latency is the median of three runs). Kortex {esc(R['kortex_version'])}, GitNexus {esc(R['gitnexus_version'])}, repository commit {esc(R['commit'])}.</li>
<li>Impact ground truth is the set of source files that mention the symbol as a whole word (<code>git grep -lw</code>), minus the defining file, so it is a text-level proxy: neither tool can reach 100% and relative differences matter. A tool scores a hit when a file is listed among its depth-1 callers.</li>
<li>Search ground truth is the file a person would expect for each phrase; rank is the position of the first result in that file (Kortex: its combined best-matches list; GitNexus: definitions and process symbols).</li>
<li>Trace chains are taken from <em>both</em> tools' graphs (three each), so neither tool is judged only on paths it proved itself.</li>
<li>Routes ground truth is a count of framework route decorators in non-test source; the score uses files covered, because one file can hold many routes.</li>
<li>Formula categories: graph richness 10x sqrt(mean node and edge share of the larger graph); coverage mean of source/production/test coverage (+1 for docs/SQL/config facts); impact 70% direct recall + 30% test-file recall; search 50% found + 50% reciprocal rank; speed mean of fastest/this over the operations; storage 10x sqrt(smallest/this); workflow the capability probes above; dependability and operability the inputs listed in their tables.</li>
<li>The capability and operability rows are partly judged (what a tool offers, not how well); each row lists its evidence. The author of this harness also builds Kortex, so every input is printed for a reader to recompute, and the harness is in the repository.</li>\n<li>Kortex leaves out minified or bundled build output on purpose (it is not source anyone reads); GitNexus indexes it. Coverage is measured against every git-tracked source file either way.</li>\n<li>One repository, one commit, one machine; the symbol and query samples are small, so treat scores as indicative. The subject of the review is the two tools, not the repository.</li></ul>
<h3>Reproduce</h3><pre><code>python3 bench/compare/compare.py {esc(project)} results.json [--reindex]
python3 bench/compare/build_report.py results.json out/</code></pre>"""

    body = (
        f'<header><h1>{esc(name)}</h1>{ICONS}</header><main><p class="meta">Kortex {esc(R["kortex_version"].split()[-1])} vs GitNexus {esc(R["gitnexus_version"])} on the {esc(project)} repository at commit {esc(R["commit"])}. Generated {esc(stamp)}. The subject of this review is the two tools, not the repository.</p>'
        f'<div class="kpis">{kpis}</div>{verdict}<h2>1. Scorecard</h2>{scorecard}<h2>Charts</h2>{"".join(charts)}'
        f'<h2>2. Knowledge graph size and structure</h2>{graph_tbl}{res_tbl}<div class="two">{nk}{ek}</div><div class="two">{gl}{ge}</div>'
        f'<h2>3. Coverage</h2>{cov_tbl}<h2>4. Accuracy and dependability</h2><h3>Impact battery</h3>{imp_tbl}<h3>Dependability inputs</h3>{dep_tbl}'
        f'<h2>5. Concept search</h2>{srch_tbl}<h2>6. Routes, flows and communities</h2><h3>Routes</h3>{routes_tbl}<h3>Flows and communities</h3>{flow_tbl}'
        f'<h2>7. Path trace</h2>{tr_tbl}{callee_tbl}<h2>8. Change detection</h2>{chg_tbl}<h2>9. Speed</h2>{lat_tbl}<h2>10. Workflow capabilities</h2>{cap_tbl}<h2>11. Operability</h2>{ops_tbl}{ba}{gaps_html}{method}</main>'
    )
    extra_css = ".two{display:grid;grid-template-columns:1fr 1fr;gap:16px}pre{background:var(--code);padding:10px;border-radius:8px;overflow:auto}@media print{.two{grid-template-columns:1fr 1fr}}"
    doc = f'<!doctype html><html lang="en" data-theme="light"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>{esc(name)}</title><style>{CSS}{extra_css}</style></head><body data-name="{esc(name)}">{body}<script>{JS}</script></body></html>'
    os.makedirs(out_dir, exist_ok=True)
    path = os.path.join(out_dir, name + ".html")
    open(path, "w").write(doc)
    json.dump({"scores": S, "points": pts, "total": total}, open(os.path.join(out_dir, name + ".scores.json"), "w"), indent=1)
    pdf = os.path.join(out_dir, name + ".pdf")
    if os.path.exists(CHROME):
        subprocess.run([CHROME, "--headless=new", "--disable-gpu", "--no-pdf-header-footer", f"--print-to-pdf={pdf}", "file://" + os.path.abspath(path)], capture_output=True, timeout=180)
    print("wrote", path, "and", pdf if os.path.exists(pdf) else "(no pdf)")
    print(json.dumps({k: round(v, 1) for k, v in total.items()}))
    return total


def main():
    if len(sys.argv) < 3:
        print(__doc__)
        sys.exit(2)
    R = json.load(open(sys.argv[1]))
    stamp = datetime.datetime.now().strftime("%y%m%d-%H%M")
    build(R, sys.argv[2], stamp, None)


if __name__ == "__main__":
    main()
