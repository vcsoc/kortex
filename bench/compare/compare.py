#!/usr/bin/env python3
"""Measure Kortex and GitNexus on one repository and write the raw results as JSON.

    compare.py PROJECT OUT.json [--reindex]

PROJECT is `athena` or `waypoint` (see PROJECTS). Everything is measured by running the two
command-line tools; nothing is estimated. Ground truth comes from git and the file system, never
from either tool's own graph, except for the trace chains (see `trace_chains`), which are taken
from BOTH tools' graphs so that neither tool is judged only on paths it proved itself.

Read-only unless --reindex is given (that rebuilds both indexes and records build times).
"""
import json
import os
import re
import shutil
import sqlite3
import statistics
import subprocess
import sys
import time

KORTEX = os.environ.get("KORTEX", shutil.which("kortex") or "kortex")
GITNEXUS = os.environ.get("GITNEXUS", shutil.which("gitnexus") or "gitnexus")

PROJECTS = {
    "athena": dict(
        root="/Users/chris/projects/sites/athena",
        gn="athena-local-date106",
        scope="apps",
        truth_globs=["*.ts", "*.tsx", "*.js", "*.cjs", "*.mjs"],
        symbols=[
            "markdownToHtml", "sanitizeMarkdownHtml", "restoreTablesFromBackup", "getRuntimeTables",
            "TenancyStorageService", "ConfirmDialog", "JwtAuthGuard", "ActorThrottlerGuard",
            "PaginationQueryDto", "ExtractUser", "TenantId", "MaintenanceAccessGuard",
        ],
        queries=[
            ("markdown sanitization", ["markdown"]),
            ("restore tables from backup", ["admin-restore", "restore"]),
            ("jwt authentication guard", ["jwt-auth.guard"]),
            ("throttle requests per actor", ["actor-throttler"]),
            ("confirmation dialog", ["ConfirmDialog"]),
            ("tenant id request decorator", ["tenant-id.decorator"]),
            ("pagination query parameters", ["pagination-query"]),
            ("maintenance mode access check", ["maintenance-access"]),
        ],
        route_truth=r"@(Get|Post|Put|Patch|Delete)\(",
        route_globs=["apps/**/*.ts"],
        route_exclude=r"(spec|test|e2e)",
        trace_seed_from="DocumentsPage", trace_seed_to="markdownToHtml",
    ),
    "waypoint": dict(
        root="/Users/chris/projects/vcsoc/waypoint",
        gn="waypoint",
        scope=".",
        truth_globs=["*.py"],
        symbols=[
            "feature_enabled", "encode_url_path_segment", "supports_reasoning", "decrypt_value_helper",
            "read_request_body", "exception_type", "get_team_object", "get_secret_bool",
        ],
        queries=[
            ("redis cache implementation", ["caching/redis_cache.py", "caching/redis_cluster_cache.py"]),
            ("encrypt and decrypt stored api keys", ["encrypt_decrypt_utils.py"]),
            ("aws bedrock request signing sigv4", ["bedrock/base_aws_llm.py"]),
            ("calculate completion cost from token usage", ["cost_calculator.py", "llm_cost_calc/utils.py"]),
            ("redact sensitive message content from logs", ["redact_messages.py"]),
            ("parallel request rate limiter per api key", ["parallel_request_limiter"]),
            ("single sign on login callback", ["ui_sso.py"]),
            ("map openai exception types from provider errors", ["exception_mapping_utils.py"]),
            ("least busy routing strategy", ["router_strategy/least_busy.py"]),
            ("read and parse the http request body", ["http_parsing_utils.py"]),
        ],
        route_truth=r"@(router|app)\.(get|post|put|patch|delete)\(",
        route_globs=["*.py"],
        route_exclude=r"(^|/)(tests?|test_.*|.*_test\.py|cookbook|docs)(/|$)",
        trace_seed_from=None, trace_seed_to=None,
    ),
}


def run(cmd, cwd=None, timeout=900, env=None):
    t0 = time.time()
    try:
        p = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout, env=env)
        return p.stdout, p.stderr, p.returncode, time.time() - t0
    except subprocess.TimeoutExpired:
        return "", "timeout", 124, time.time() - t0


def jload(text):
    i = text.find("{")
    if i < 0:
        return None
    try:
        return json.loads(text[i:])
    except Exception:
        try:
            return json.JSONDecoder().raw_decode(text[i:])[0]
        except Exception:
            return None


def median_ms(fn, n=3):
    times, last = [], None
    for _ in range(n):
        last, t = fn()
        times.append(t)
    return last, int(statistics.median(times) * 1000)


class Tools:
    def __init__(self, cfg):
        self.cfg = cfg
        self.root = cfg["root"]
        self.gn = cfg["gn"]

    # ---- Kortex
    def k(self, args, timeout=900):
        out, err, rc, t = run([KORTEX, *args, "--json"], cwd=self.root, timeout=timeout)
        return jload(out), t, rc, err

    # ---- GitNexus
    def g(self, args, timeout=900):
        out, err, rc, t = run([GITNEXUS, *args, "--repo", self.gn], cwd=self.root, timeout=timeout)
        return jload(out), t, rc, out + err

    def gcy(self, query, limit=5000):
        d, t, rc, raw = self.g(["cypher", query, "-l", str(limit)])
        return d, t

    def gcy_all(self, query, page=300):
        """All rows of a query, fetched in pages because GitNexus cuts its stdout at about 64 KB."""
        rows = []
        skip = 0
        while True:
            d, _, _, _ = self.g(["cypher", f"{query} SKIP {skip} LIMIT {page}", "-l", str(page)])
            got = rows_of(d)
            rows += got
            if len(got) < page or skip > 200000:
                return rows
            skip += page


def git_files(root, globs=None):
    cmd = ["git", "ls-files", "-z"] + (["--"] + globs if globs else [])
    out, _, _, _ = run(cmd, cwd=root)
    return [f for f in out.split("\0") if f]


def is_test_path(p):
    p = p.lower()
    return bool(re.search(r"(^|/)(tests?|__tests__|e2e|spec)(/|$)|\.(spec|test)\.|(^|/)test_|_test\.", p))


# ---------------------------------------------------------------------------------------------
def measure_index(T, reindex):
    root = T.root
    res = {"kortex": {}, "gitnexus": {}}
    kdb = os.path.join(root, ".kortex", "index.db")
    gdir = os.path.join(root, ".gitnexus")
    if reindex or "--gn-reindex-only" in sys.argv:
        if "--gn-reindex-only" in sys.argv:
            # Kortex was rebuilt in an earlier run: its time is the committed generation's own clock.
            con0 = sqlite3.connect(f"file:{kdb}?mode=ro&immutable=1", uri=True)
            row = con0.execute("select cast((julianday(committed_at)-julianday(started_at))*86400 as real) from generations where status='committed' order by committed_at desc limit 1").fetchone()
            res["kortex"]["index_seconds"] = round(row[0], 1) if row and row[0] else None
            res["kortex"]["index_rc"] = 0
            res["kortex"]["index_note"] = "generation start to commit (parse, resolve, save); excludes compaction"
            con0.close()
        else:
            out, err, rc, t = run([KORTEX, "index", ".", "--full", "--compact"], cwd=root, timeout=7200)
            res["kortex"]["index_seconds"] = round(t, 1)
            res["kortex"]["index_rc"] = rc
        out, err, rc, t = run([GITNEXUS, "analyze", "--force", "--no-parse-cache", "--skip-agents-md", "--skip-skills", root], cwd=root, timeout=7200)
        res["gitnexus"]["index_seconds"] = round(t, 1)
        res["gitnexus"]["index_rc"] = rc
        res["gitnexus"]["index_tail"] = (out + err)[-400:]
    st, _, _, _ = T.k(["status"])
    res["kortex"]["status"] = st
    res["kortex"]["db_bytes"] = os.path.getsize(kdb) if os.path.exists(kdb) else None
    out, _, _, _ = run(["du", "-sk", os.path.join(root, ".kortex")])
    res["kortex"]["dir_bytes"] = int(out.split()[0]) * 1024 if out else None
    out, _, _, _ = run(["du", "-sk", gdir])
    res["gitnexus"]["dir_bytes"] = int(out.split()[0]) * 1024 if out.strip() else None
    # Kortex graph composition straight from SQLite (read-only).
    if os.path.exists(kdb):
        con = sqlite3.connect(f"file:{kdb}?mode=ro&immutable=1", uri=True)
        q = lambda sql: con.execute(sql).fetchall()
        res["kortex"]["nodes"] = q("select count(*) from nodes")[0][0]
        res["kortex"]["edges"] = q("select count(*) from edges")[0][0]
        res["kortex"]["node_kinds"] = dict(q("select kind,count(*) from nodes group by 1 order by 2 desc"))
        res["kortex"]["edge_kinds"] = dict(q("select kind,count(*) from edges group by 1 order by 2 desc"))
        res["kortex"]["call_resolution"] = dict(q("select resolution,count(*) from edges where kind='CALLS' group by 1"))
        res["kortex"]["indexed_paths"] = [r[0] for r in q("select path from files where facts_json not like '%resource budget: file not indexed%' and facts_json not like '%generated file not indexed%'")]
        con.execute("create temp table linked(id text primary key) without rowid")
        con.execute("insert or ignore into linked select source_id from edges where kind not in('DECLARES','CONTAINS')")
        con.execute("insert or ignore into linked select target_id from edges where kind not in('DECLARES','CONTAINS') and target_id is not null")
        res["kortex"]["orphans"] = q("select count(*) from nodes n where n.kind in('function','method') and n.id not in (select id from linked)")[0][0]
        res["kortex"]["callables"] = q("select count(*) from nodes where kind in('function','method')")[0][0]
        res["kortex"]["tables"] = {
            k: v for k, v in q("select kind,count(*) from nodes where kind in('table','column','config_key','index','view','doc_section') group by 1")
        }
        con.close()
    d, _ = T.gcy("MATCH (n) RETURN label(n) AS label, count(*) AS c ORDER BY c DESC")
    res["gitnexus"]["node_labels"] = parse_rows(d)
    d, _ = T.gcy("MATCH ()-[r:CodeRelation]->() RETURN r.type AS t, count(*) AS c ORDER BY c DESC")
    res["gitnexus"]["edge_types"] = parse_rows(d)
    res["gitnexus"]["indexed_paths"] = [r[0] for r in T.gcy_all("MATCH (f:File) RETURN f.filePath AS p ORDER BY p")]
    d, _ = T.gcy("MATCH (n:Function) WHERE NOT EXISTS { MATCH (n)-[r:CodeRelation]-() WHERE r.type IN ['CALLS','IMPORTS','USES','ACCESSES','STEP_IN_PROCESS','HANDLES_ROUTE'] } RETURN count(n) AS c")
    res["gitnexus"]["orphans"] = first_value(d)
    d, _ = T.gcy("MATCH (n:Function) RETURN count(n) AS c")
    res["gitnexus"]["callables"] = first_value(d)
    gn_nodes = sum(res["gitnexus"]["node_labels"].values()) if res["gitnexus"]["node_labels"] else None
    gn_edges = sum(res["gitnexus"]["edge_types"].values()) if res["gitnexus"]["edge_types"] else None
    res["gitnexus"]["nodes"], res["gitnexus"]["edges"] = gn_nodes, gn_edges
    res["gitnexus"]["processes"] = res["gitnexus"]["node_labels"].get("Process", 0)
    res["gitnexus"]["communities"] = res["gitnexus"]["node_labels"].get("Community", 0)
    res["gitnexus"]["routes"] = res["gitnexus"]["node_labels"].get("Route", 0)
    return res


def rows_of(d):
    """Rows of a GitNexus `cypher` answer, which arrives as a Markdown table."""
    if not d:
        return []
    md = d.get("markdown")
    if not isinstance(md, str):
        return []
    lines = [l for l in md.split("\n") if l.startswith("|")]
    rows = []
    for l in lines[2:]:
        rows.append([c.strip() for c in l.strip().strip("|").split("|")])
    return rows


def parse_rows(d):
    out = {}
    for r in rows_of(d):
        if len(r) >= 2:
            try:
                out[str(r[0])] = int(r[1])
            except ValueError:
                pass
    return out


def first_value(d):
    rows = rows_of(d)
    if rows:
        v = rows[0][0]
        try:
            return int(v)
        except Exception:
            return None
    return None


# ---------------------------------------------------------------------------------------------
def measure_coverage(T, idx):
    cfg = T.cfg
    tracked = git_files(T.root)
    src_ext = (".py", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".rs", ".go", ".sql", ".java", ".rb", ".php", ".cs")
    source = [f for f in tracked if f.endswith(src_ext)]
    kset, gset = set(idx["kortex"]["indexed_paths"]), set(idx["gitnexus"]["indexed_paths"])
    def cov(files, s):
        return round(100.0 * sum(1 for f in files if f in s) / max(1, len(files)), 1)
    prod = [f for f in source if not is_test_path(f)]
    tests = [f for f in source if is_test_path(f)]
    return {
        "tracked": len(tracked), "source": len(source), "production": len(prod), "tests": len(tests),
        "kortex": {"all_tracked": cov(tracked, kset), "source": cov(source, kset), "production": cov(prod, kset), "tests": cov(tests, kset), "indexed": len(kset)},
        "gitnexus": {"all_tracked": cov(tracked, gset), "source": cov(source, gset), "production": cov(prod, gset), "tests": cov(tests, gset), "indexed": len(gset)},
    }


# ---------------------------------------------------------------------------------------------
COMMENT_LINE = re.compile(r"^\s*(//|/\*|\*|#|--|<!--)")


_PY_CALLS = {}


def python_call_sites(root):
    """name -> files that call something of that name, from a Python `ast` walk of every tracked .py file."""
    import ast
    import collections
    import warnings
    if root in _PY_CALLS:
        return _PY_CALLS[root]
    warnings.filterwarnings("ignore")
    calls = collections.defaultdict(set)
    for f in git_files(root, ["*.py"]):
        try:
            tree = ast.parse(open(os.path.join(root, f), encoding="utf8").read())
        except Exception:
            continue
        for n in ast.walk(tree):
            if isinstance(n, ast.Call):
                c = n.func
                name = c.id if isinstance(c, ast.Name) else c.attr if isinstance(c, ast.Attribute) else None
                if name:
                    calls[name].add(f)
    _PY_CALLS[root] = calls
    return calls


def truth_files(T, sym):
    """Files that really use `sym`. Python: files containing a call to a function of that name (an
    `ast` walk, so strings, comments and attribute names do not count). Other languages: files that
    mention the name as a whole word on at least one non-comment line."""
    cfg = T.cfg
    if cfg["scope"] == ".":
        return set(python_call_sites(T.root).get(sym, set()))
    cmd = ["git", "grep", "-nw", sym, "--"] + ([cfg["scope"]] if cfg["scope"] != "." else cfg["truth_globs"])
    out, _, _, _ = run(cmd, cwd=T.root)
    exts = (".ts", ".tsx", ".js", ".cjs", ".mjs", ".jsx") if cfg["scope"] != "." else (".py",)
    files = set()
    for line in out.splitlines():
        parts = line.split(":", 2)
        if len(parts) < 3 or not parts[0].endswith(exts):
            continue
        if not COMMENT_LINE.match(parts[2]):
            files.add(parts[0])
    return files


def measure_impact(T):
    rows = []
    for sym in T.cfg["symbols"]:
        truth = truth_files(T, sym)
        row = {"symbol": sym}
        # Kortex
        d, t, rc, err = T.k(["impact", sym, "--depth", "1"])
        friction = []
        if not d or "error" in (d or {}):
            code = (d or {}).get("error", {}).get("code", f"rc{rc}")
            friction.append(f"kortex:{code}")
            d = None
        kfiles, kdirect, krisk, ktests = set(), 0, None, set()
        defining = None
        if d:
            data = d["data"]
            defining = (data.get("target") or {}).get("file_path")
            for f in data.get("affected_files", []):
                kfiles.add(f["path"])
            krisk, kdirect = data.get("risk"), data.get("direct")
            ktests = {f["path"] for f in data.get("affected_files", []) if f.get("is_test")}
        row["k_ms"] = int(t * 1000)
        row["k_risk"] = krisk
        row["k_total_files"] = len(kfiles)
        # GitNexus (a large --limit is cut off by its 64 KB stdout on hub symbols; retry smaller)
        t2 = 0.0
        d2 = None
        for limit in ("1000", "100"):
            args = ["impact", sym, "--depth", "1", "-l", limit, "--include-tests"]
            d2, tt, rc2, raw = T.g(args)
            t2 += tt
            if d2 and (d2.get("status") == "ambiguous" or "candidates" in d2):
                friction.append("gitnexus:ambiguous")
                cands = d2.get("candidates") or []
                if cands:
                    fp = cands[0].get("filePath") or cands[0].get("file_path")
                    d2, tt, rc2, raw = T.g(args + ["-f", fp])
                    t2 += tt
            if d2 and isinstance(d2.get("byDepth"), dict):
                break
            if limit == "1000":
                friction.append("gitnexus:output-cut")
        gfiles, grisk, gdef = set(), None, None
        if d2 and isinstance(d2.get("byDepth"), dict):
            for item in d2["byDepth"].get("1", []):
                gfiles.add(item.get("filePath"))
            grisk = d2.get("risk")
            gdef = (d2.get("target") or {}).get("filePath")
        else:
            friction.append("gitnexus:error")
        row["g_ms"] = int(t2 * 1000)
        row["g_risk"] = grisk
        defs = {x for x in (defining, gdef) if x}
        truth = truth - defs
        tprod = {f for f in truth if not is_test_path(f)}
        ttest = truth - tprod
        row["truth"] = len(truth)
        row["truth_tests"] = len(ttest)
        row["k_hit"] = len(truth & kfiles)
        row["g_hit"] = len(truth & gfiles)
        row["k_test_hit"] = len(ttest & kfiles)
        row["g_test_hit"] = len(ttest & gfiles)
        row["k_precision"] = round(len(truth & kfiles) / len(kfiles), 2) if kfiles else None
        row["g_precision"] = round(len(truth & gfiles) / len(gfiles), 2) if gfiles else None
        row["friction"] = friction
        rows.append(row)
    return rows


# ---------------------------------------------------------------------------------------------
def rank_of(paths, expected):
    seen = []
    for p in paths:
        if p and p not in seen:
            seen.append(p)
    for i, p in enumerate(seen):
        if any(e in p for e in expected):
            return i + 1
    return None


def measure_search(T):
    rows = []
    for q, expected in T.cfg["queries"]:
        d, t, rc, _ = T.k(["query", q, "--limit", "20"])
        kpaths = []
        if d and "data" in d:
            best = (d["data"].get("layers") or {}).get("best") or []
            kpaths = [b.get("path") for b in best] + [i["symbol"]["file_path"] for i in d["data"].get("items", []) if i.get("symbol")]
        d2, t2, rc2, _ = T.g(["query", q, "-l", "20"])
        gpaths = []
        if d2:
            gpaths = [x.get("filePath") for x in d2.get("definitions", [])] + [x.get("filePath") for x in d2.get("process_symbols", [])]
        rows.append({"query": q, "expected": expected, "k_rank": rank_of(kpaths, expected), "g_rank": rank_of(gpaths, expected), "k_ms": int(t * 1000), "g_ms": int(t2 * 1000)})
    return rows


# ---------------------------------------------------------------------------------------------
def measure_routes(T):
    cfg = T.cfg
    cmd = ["git", "grep", "-nE", cfg["route_truth"], "--"] + cfg["route_globs"]
    out, _, _, _ = run(cmd, cwd=T.root)
    exclude = re.compile(cfg["route_exclude"])
    truth = [l for l in out.splitlines() if not exclude.search(l.split(":")[0])]
    truth_files = {l.split(":")[0] for l in truth}
    k_items, total, t_total, rc, cursor = [], None, 0.0, 0, None
    for _ in range(40):
        args = ["routes", "--limit", "2000"] + (["--cursor", cursor] if cursor else [])
        d, t, rc, err = T.k(args, timeout=300)
        t_total += t
        if not d or "data" not in d:
            break
        k_items += d["data"].get("items", [])
        total = d["data"].get("total", total)
        cursor = (d.get("page") or {}).get("next_cursor")
        if not cursor:
            break
    t = t_total
    k_files = {(i.get("location") or {}).get("path") for i in k_items}
    gd, gt = T.gcy("MATCH (r:Route) RETURN count(r) AS c, count(DISTINCT r.filePath) AS f")
    rows = rows_of(gd)
    g_count, g_files = (None, None)
    if rows:
        g_count, g_files = int(rows[0][0]), int(rows[0][1])
    return {
        "truth_decorators": len(truth), "truth_files": len(truth_files),
        "k_routes": total if total is not None else len(k_items), "k_files": len({f for f in k_files if f}), "k_ms": int(t * 1000), "k_rc": rc,
        "k_file_recall": round(len(truth_files & k_files) / max(1, len(truth_files)), 2),
        "g_routes": g_count, "g_files": g_files, "g_ms": int(gt * 1000),
    }


def measure_flows(T):
    out = {}
    d, t, rc, err = T.k(["flows", "--limit", "20"], timeout=300)
    summary = ((d or {}).get("data", {}) or {}).get("summary", {}) if d else {}
    out["k_flows"] = summary.get("flows_total")
    out["k_flows_total"] = summary.get("flows_total")
    out["k_flows_ms"] = int(t * 1000)
    out["k_flows_rc"] = rc
    out["k_flow_entries"] = summary.get("by_entry_kind")
    d, t, rc, err = T.k(["communities", "--limit", "20"], timeout=300)
    summary = ((d or {}).get("data", {}) or {}).get("summary", {}) if d else {}
    out["k_communities"] = summary.get("communities_total")
    out["k_communities_total"] = summary.get("communities_total")
    out["k_modularity"] = summary.get("modularity")
    out["k_communities_ms"] = int(t * 1000)
    out["k_communities_rc"] = rc
    return out


# ---------------------------------------------------------------------------------------------
def trace_chains(T, idx):
    """Chains of three call edges between distinct production files, taken from each tool's own graph."""
    chains = []
    kdb = os.path.join(T.root, ".kortex", "index.db")
    if os.path.exists(kdb):
        con = sqlite3.connect(f"file:{kdb}?mode=ro&immutable=1", uri=True)
        gen = con.execute("select active_generation_id from index_state").fetchone()[0]
        prod = lambda p: p and "test" not in p.lower() and "spec" not in p.lower()
        def callees(node):
            return con.execute(
                "select t.id,t.name,t.file_path,t.kind from edges e join nodes t on t.id=e.target_id and t.generation_id=e.generation_id "
                "where e.generation_id=? and e.source_id=? and e.kind='CALLS' and e.resolution='exact' and t.kind in('function','method') limit 12",
                (gen, node)).fetchall()
        starts = con.execute(
            "select id,name,file_path from nodes where generation_id=? and kind in('function','method') order by id limit 3000",
            (gen,)).fetchall()
        picked, step = [], 0
        for sid, sname, sfile in starts:
            if not prod(sfile):
                continue
            step += 1
            if step % 7:
                continue
            found = None
            for b in callees(sid):
                if not prod(b[2]):
                    continue
                for c in callees(b[0]):
                    if prod(c[2]) and c[2] != sfile and c[0] != sid and c[1] != sname:
                        found = c
                        break
                if found:
                    break
            if found:
                picked.append({"source": "kortex-graph", "from": sname, "from_file": sfile, "to": found[1], "to_file": found[2]})
            if len(picked) >= 3:
                break
        chains += picked
        con.close()
    d, _ = T.gcy(
        "MATCH (a:Function)-[r1:CodeRelation {type:'CALLS'}]->(b:Function)-[r2:CodeRelation {type:'CALLS'}]->(c:Function) "
        "WHERE a.filePath <> c.filePath AND NOT a.filePath CONTAINS 'test' AND NOT c.filePath CONTAINS 'test' AND NOT a.filePath CONTAINS 'spec' AND NOT c.filePath CONTAINS 'spec' AND a.id <> c.id "
        "RETURN a.name, a.filePath, c.name, c.filePath LIMIT 150"
    )
    gc = []
    for r in rows_of(d):
        v = r
        if len(v) >= 4 and v[0] != v[2]:
            gc.append({"source": "gitnexus-graph", "from": v[0], "from_file": v[1], "to": v[2], "to_file": v[3]})
    step = max(1, len(gc) // 3)
    chains += gc[::step][:3]
    return chains


def gn_uid(T, name, file):
    for label in ("Function", "Method"):
        uid = f"{label}:{file}:{name}"
        d, _ = T.gcy(f"MATCH (n:{label} {{name:'{name}', filePath:'{file}'}}) RETURN n.id")
        rows = rows_of(d)
        if rows:
            return rows[0][0]
    return None


def measure_trace(T, idx):
    rows = []
    for ch in trace_chains(T, idx):
        d, t, rc, err = T.k(["trace", "--from", f"{ch['from_file']}:{ch['from']}", "--to", f"{ch['to_file']}:{ch['to']}"])
        k_found = bool(d and d.get("data", {}).get("found"))
        fu, tu = gn_uid(T, ch["from"], ch["from_file"]), gn_uid(T, ch["to"], ch["to_file"])
        g_found, t2 = False, 0.0
        if fu and tu:
            d2, t2, rc2, raw = T.g(["trace", "x", "y", "--from-uid", fu, "--to-uid", tu])
            g_found = bool(d2 and d2.get("status") not in ("not_found", "no_path", "error") and (d2.get("found") or d2.get("path") or d2.get("paths") or d2.get("hops") or d2.get("steps")))
            ch["g_raw"] = (raw or "")[:200]
        else:
            ch["g_raw"] = "symbol not found in GitNexus graph"
        rows.append({**ch, "k_found": k_found, "g_found": g_found, "k_ms": int(t * 1000), "g_ms": int(t2 * 1000)})
    return rows


# ---------------------------------------------------------------------------------------------
def measure_callees(T):
    """Callee recall for Python: the call names inside each battery function's body (an `ast` walk) against
    the callees each tool lists. Kortex lists unresolved and dynamic calls too, each labelled."""
    import ast
    import warnings
    if T.cfg["scope"] != ".":
        return {"measured": False, "reason": "ground truth needs a Python `ast` walk; this repository is TypeScript"}
    warnings.filterwarnings("ignore")
    rows = []
    defs = {}
    for f in git_files(T.root, ["*.py"]):
        try:
            tree = ast.parse(open(os.path.join(T.root, f), encoding="utf8").read())
        except Exception:
            continue
        for n in ast.walk(tree):
            if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef)) and n.name in T.cfg["symbols"]:
                names = set()
                for m in ast.walk(n):
                    if isinstance(m, ast.Call):
                        c = m.func
                        nm = c.id if isinstance(c, ast.Name) else c.attr if isinstance(c, ast.Attribute) else None
                        if nm:
                            names.add(nm)
                defs.setdefault(n.name, []).append((f, names))
    for sym, found in defs.items():
        if len(found) != 1:
            continue  # ambiguous definition: skip rather than guess which one is meant
        f, truth = found[0]
        if not truth:
            continue
        d, t, rc, _ = T.k(["context", f"{f}:{sym}"])
        k_names, k_resolved = set(), set()
        for e in ((d or {}).get("data", {}) or {}).get("callees", []):
            ev = e.get("evidence", "")
            name = ev.split(": ", 2)[-1].split(" (")[0].split("::")[-1]
            k_names.add(name)
            if e.get("resolution") in ("exact", "inferred"):
                k_resolved.add(name)
        d2, t2, rc2, _ = T.g(["context", sym, "-f", f, "-l", "500"])
        g_names = {c.get("name") for c in (((d2 or {}).get("outgoing") or {}).get("calls") or [])}
        rows.append({
            "symbol": sym, "truth": len(truth),
            "k_listed": round(len(k_names & truth) / len(truth), 2), "k_resolved": round(len(k_resolved & truth) / len(truth), 2),
            "g_listed": round(len(g_names & truth) / len(truth), 2),
        })
    return {"measured": True, "rows": rows}


def measure_changes(T):
    out, _, _, _ = run(["git", "diff", "--name-only", "HEAD~3", "HEAD"], cwd=T.root)
    changed = {f for f in out.split() if f.endswith((".py", ".ts", ".tsx", ".js", ".rs", ".go", ".sql"))}
    d, t, rc, err = T.k(["changes", "--base", "HEAD~3", "--head", "HEAD"], timeout=300)
    k_text = json.dumps(d) if d else ""
    k_files = {f for f in changed if f in k_text}
    d2, t2, rc2, raw = T.g(["detect-changes", "--scope", "compare", "--base-ref", "HEAD~3"], timeout=300)
    g_text = raw
    g_files = {f for f in changed if f in g_text}
    return {
        "changed_source_files": len(changed), "k_files": len(k_files), "g_files": len(g_files),
        "k_ms": int(t * 1000), "g_ms": int(t2 * 1000), "k_rc": rc, "g_rc": rc2,
        "k_symbols": len((d or {}).get("data", {}).get("changes", []) or []) if d else None,
    }


def measure_latency(T):
    sym = T.cfg["symbols"][len(T.cfg["symbols"]) // 2]
    q = T.cfg["queries"][0][0]
    ops = {}
    def timed(fn):
        def go():
            t0 = time.time()
            fn()
            return None, time.time() - t0
        return go
    ops["impact"] = (lambda: T.k(["impact", sym, "--depth", "1"]), lambda: T.g(["impact", sym, "--depth", "1", "-l", "100"]))
    ops["search"] = (lambda: T.k(["query", q, "--limit", "10"]), lambda: T.g(["query", q, "-l", "10"]))
    ops["context"] = (lambda: T.k(["context", sym]), lambda: T.g(["context", sym, "-l", "100"]))
    ops["status"] = (lambda: T.k(["status"]), lambda: run([GITNEXUS, "status", "--repo", T.gn], cwd=T.root))
    ops["changes"] = (lambda: T.k(["changes", "--base", "HEAD~1", "--head", "HEAD"]), lambda: T.g(["detect-changes", "--scope", "compare", "--base-ref", "HEAD~1"]))
    res = {}
    for name, (kf, gf) in ops.items():
        _, km = median_ms(timed(kf))
        _, gm = median_ms(timed(gf))
        res[name] = {"k_ms": km, "g_ms": gm}
    return res


# ---------------------------------------------------------------------------------------------
def measure_probes(T):
    """Capabilities exercised for real. Values: 1 works, 0.5 partial, 0 absent; with the evidence."""
    P = {}
    d, t, rc, _ = T.k(["docs"])
    P["docs"] = {"kortex": rc == 0 and bool(d), "evidence": "kortex docs inventory"}
    d, t, rc, _ = T.k(["drift"])
    P["drift"] = {"kortex": rc == 0 and bool(d)}
    d, t, rc, _ = T.k(["graph", T.cfg["symbols"][0], "--depth", "1", "--format", "json"])
    P["graph_export"] = {"kortex": rc == 0}
    d, t, rc, _ = T.k(["check", "--cycles"])
    P["cycles"] = {"kortex": rc in (0, 10) and bool(d), "kortex_rc": rc}
    out, err, rc, _ = run([GITNEXUS, "check", "--cycles", "--repo", T.gn, "--json"], cwd=T.root)
    P["cycles"]["gitnexus"] = rc in (0, 1) and "cycle" in (out + err).lower()
    d, t, rc, _ = T.k(["report", "--output", "/private/tmp/kortex-probe-report.md"])
    P["report"] = {"kortex": rc == 0 and os.path.exists("/private/tmp/kortex-probe-report.md") and os.path.getsize("/private/tmp/kortex-probe-report.md") > 2000}
    out, _, rc, _ = run([GITNEXUS, "wiki", "--help"], cwd=T.root)
    P["report"]["gitnexus"] = rc == 0 and "wiki" in out.lower()
    P["report"]["gitnexus_note"] = "needs an LLM provider; not run"
    out, _, rc, _ = run([GITNEXUS, "group", "--help"], cwd=T.root)
    P["groups"] = {"gitnexus": rc == 0}
    d, t, rc, _ = T.k(["repos"])
    out2, _, rc2, _ = run([KORTEX, "impact", "--help"], cwd=T.root)
    P["groups"]["kortex"] = "--also" in out2
    return P


def main():
    if len(sys.argv) < 3 or sys.argv[1] not in PROJECTS:
        print(__doc__)
        sys.exit(2)
    project, out_path = sys.argv[1], sys.argv[2]
    reindex = "--reindex" in sys.argv
    T = Tools(PROJECTS[project])
    out, _, _, _ = run([KORTEX, "--version"])
    gv, _, _, _ = run([GITNEXUS, "--version"])
    head, _, _, _ = run(["git", "rev-parse", "--short", "HEAD"], cwd=T.root)
    res = {"project": project, "kortex_version": out.strip(), "gitnexus_version": gv.strip(), "commit": head.strip(), "root": T.root}
    steps = [
        ("index", lambda: measure_index(T, reindex)),
    ]
    results = {}
    for name, fn in steps:
        print("measuring", name, flush=True)
        results[name] = fn()
    idx = results["index"]
    if "--index-times" in sys.argv:
        # Build times recorded by an earlier --reindex run (rebuilding takes tens of minutes).
        times = json.load(open(sys.argv[sys.argv.index("--index-times") + 1]))
        for side in ("kortex", "gitnexus"):
            for key in ("index_seconds", "index_rc", "index_note"):
                if key in times.get(side, {}):
                    idx[side][key] = times[side][key]
    for name, fn in [
        ("coverage", lambda: measure_coverage(T, idx)),
        ("impact", lambda: measure_impact(T)),
        ("search", lambda: measure_search(T)),
        ("routes", lambda: measure_routes(T)),
        ("flows", lambda: measure_flows(T)),
        ("trace", lambda: measure_trace(T, idx)),
        ("callees", lambda: measure_callees(T)),
        ("changes", lambda: measure_changes(T)),
        ("latency", lambda: measure_latency(T)),
        ("probes", lambda: measure_probes(T)),
    ]:
        print("measuring", name, flush=True)
        try:
            results[name] = fn()
        except Exception as e:  # keep going: a failed probe is itself a finding
            results[name] = {"error": repr(e)}
    res.update(results)
    for side in ("kortex", "gitnexus"):
        res["index"][side].pop("indexed_paths", None)
    json.dump(res, open(out_path, "w"), indent=1, default=str)
    print("wrote", out_path)


if __name__ == "__main__":
    main()
