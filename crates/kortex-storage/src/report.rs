//! Markdown project report built from the graph overview (in memory, a few MB) plus bounded SQL
//! aggregates. Never loads the snapshot; symbol-level lookups are limited to a few dozen rows.
//! Mounted as a child of `graphview` so it can read the view's private overview.
use super::{GraphView, NON_CODE, NONE, utc_string};
use crate::db_error;
use kortex_core::Result;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

const CODE_KINDS: &str = "'function','method','constructor','class','struct','enum','trait','interface','type_alias','module','namespace'";
/// (id, name, kind, line, incoming count)
type FileSymbol = (String, String, String, i64, i64);
/// (name, kind, path, line, incoming, files depending on its file)
type TopSymbol = (String, String, String, i64, i64, i64);
const MAX_AREAS: usize = 40;

struct Area {
    name: String,
    dir: u32,
    files: Vec<u32>,
    symbols: usize,
    langs: HashMap<String, usize>,
    tests: usize,
    docs: usize,
}

fn esc(s: &str) -> String {
    s.replace('|', "\\|").replace(['\n', '\r'], " ")
}
fn mm(s: &str) -> String {
    s.chars()
        .map(|c| if c == '"' || c == '\n' { '\'' } else { c })
        .collect()
}
fn pct(a: usize, b: usize) -> String {
    if b == 0 {
        "0%".into()
    } else {
        format!("{:.0}%", a as f64 * 100.0 / b as f64)
    }
}
fn human(bytes: i64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} KB", b / 1e3)
    } else {
        format!("{bytes} B")
    }
}
fn is_test_path(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    let name = l.rsplit('/').next().unwrap_or("");
    l.split('/').any(|s| {
        matches!(
            s,
            "test" | "tests" | "__tests__" | "spec" | "specs" | "e2e" | "testing"
        )
    }) || name.contains(".test.")
        || name.contains(".spec.")
        || name.contains("_test.")
        || name.starts_with("test_")
        || name.ends_with("test.java")
        || name.ends_with("tests.cs")
}
fn is_doc_file(path: &str, lang: &str) -> bool {
    let l = path.to_ascii_lowercase();
    matches!(lang, "markdown" | "rst" | "asciidoc")
        || [".md", ".mdx", ".rst", ".adoc"]
            .iter()
            .any(|e| l.ends_with(e))
}
fn is_entry_name(name: &str) -> bool {
    matches!(
        name,
        "main.rs"
            | "lib.rs"
            | "main.py"
            | "__main__.py"
            | "app.py"
            | "manage.py"
            | "wsgi.py"
            | "asgi.py"
            | "main.go"
            | "main.c"
            | "main.cpp"
            | "main.ts"
            | "main.js"
            | "index.ts"
            | "index.tsx"
            | "index.js"
            | "index.php"
            | "server.js"
            | "server.ts"
            | "app.js"
            | "app.ts"
            | "App.tsx"
            | "App.vue"
            | "Program.cs"
            | "Main.java"
            | "artisan"
            | "Dockerfile"
            | "Cargo.toml"
            | "package.json"
            | "pyproject.toml"
            | "go.mod"
            | "composer.json"
            | "Makefile"
    )
}
fn hint(name: &str) -> Option<&'static str> {
    let n = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    Some(match n.as_str() {
        "src" | "lib" | "source" => "main source code",
        "app" | "apps" => "application code",
        "test" | "tests" | "spec" | "__tests__" | "e2e" => "automated tests",
        "doc" | "docs" | "documentation" => "documentation",
        "scripts" | "script" | "bin" | "tools" | "tooling" => "scripts and command-line tools",
        "web" | "frontend" | "ui" | "client" | "public" | "static" | "assets" => {
            "front-end and static assets"
        }
        "api" | "server" | "backend" | "routes" | "controllers" => "server and API code",
        "config" | "configs" | "conf" | ".github" | "deploy" | "infra" | "docker" | "k8s" => {
            "configuration, CI and deployment"
        }
        "crates" | "packages" | "modules" | "libs" | "services" => {
            "a collection of separately built components"
        }
        "migrations" | "db" | "database" | "schema" | "sql" => "database schema and migrations",
        "examples" | "example" | "samples" | "fixtures" => "examples and sample data",
        "vendor" | "third_party" | "node_modules" | "external" => "third-party code",
        "models" | "model" => "data models",
        "components" => "reusable UI components",
        "benches" | "benchmarks" => "benchmarks",
        _ => return None,
    })
}

impl GraphView {
    /// Whole-project Markdown report. Reads the in-memory overview and bounded SQL aggregates.
    pub fn report(&self) -> Result<String> {
        let conn = &self.store.conn;
        let gen_id = &self.generation;
        let name = self
            .root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("project");
        let (nfiles, nsyms, nedges) = self.counts;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);

        // ---- bounded SQL aggregates ---------------------------------------------------------
        let mut size_by_lang: HashMap<String, (usize, i64)> = HashMap::new();
        let mut total_size = 0i64;
        {
            let mut st = conn
                .prepare("SELECT coalesce(language,''),count(*),coalesce(sum(size_bytes),0) FROM files WHERE generation_id=?1 GROUP BY 1")
                .map_err(db_error)?;
            let rows = st
                .query_map([gen_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                })
                .map_err(db_error)?;
            for r in rows {
                let (l, n, s) = r.map_err(db_error)?;
                total_size += s;
                size_by_lang.insert(l, (n as usize, s));
            }
        }
        let kind_counts: Vec<(String, i64)> = {
            let mut st = conn
                .prepare("SELECT kind,count(*) FROM nodes WHERE generation_id=?1 GROUP BY kind ORDER BY 2 DESC")
                .map_err(db_error)?;
            st.query_map([gen_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db_error)?
                .collect::<std::result::Result<_, _>>()
                .map_err(db_error)?
        };
        let kc = |k: &str| {
            kind_counts
                .iter()
                .find(|(n, _)| n == k)
                .map_or(0, |(_, c)| *c)
        };
        let resolutions: Vec<(String, i64)> = {
            let mut st = conn
                .prepare("SELECT resolution,count(*) FROM edges WHERE generation_id=?1 GROUP BY resolution ORDER BY 2 DESC")
                .map_err(db_error)?;
            st.query_map([gen_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db_error)?
                .collect::<std::result::Result<_, _>>()
                .map_err(db_error)?
        };
        let (committed, git_head, grammar): (String, String, String) = conn
            .query_row(
                "SELECT coalesce(committed_at,''),coalesce(git_head,''),coalesce(grammar_hash,'') FROM generations WHERE id=?1",
                [gen_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap_or_default();
        let with_problems: i64 = conn
            .query_row(
                "SELECT count(*) FROM read_file_diagnostics WHERE generation_id=?1 AND has_diagnostics=1",
                [gen_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let code_symbols: i64 = conn
            .query_row(
                &format!(
                    "SELECT count(*) FROM nodes WHERE generation_id=?1 AND kind IN ({CODE_KINDS})"
                ),
                [gen_id],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        let documented: i64 = conn
            .query_row(
                "SELECT count(DISTINCT target_id) FROM edges WHERE generation_id=?1 AND kind='DOCUMENTS' AND resolution IN ('exact','inferred') AND target_id IS NOT NULL",
                [gen_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let externals: Vec<(String, i64, i64)> = {
            let mut st = conn
                .prepare("SELECT label,sum(n),count(DISTINCT file_path) FROM graph_external WHERE generation_id=?1 GROUP BY label ORDER BY 2 DESC LIMIT 40")
                .map_err(db_error)?;
            st.query_map([gen_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .map_err(db_error)?
                .collect::<std::result::Result<_, _>>()
                .map_err(db_error)?
        };
        let routes: Vec<(String, String, String, i64)> = {
            let mut st = conn
                .prepare("SELECT name,coalesce(qualified_name,name),coalesce(file_path,''),coalesce(start_line,0) FROM nodes WHERE generation_id=?1 AND kind='route' ORDER BY name LIMIT 60")
                .map_err(db_error)?;
            st.query_map([gen_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .map_err(db_error)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_error)?
        };
        let mains: Vec<(String, i64)> = {
            let mut st = conn
                .prepare("SELECT coalesce(file_path,''),coalesce(start_line,0) FROM nodes WHERE generation_id=?1 AND kind IN ('function','method') AND name='main' LIMIT 25")
                .map_err(db_error)?;
            st.query_map([gen_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(db_error)?
                .collect::<std::result::Result<_, _>>()
                .map_err(db_error)?
        };

        // ---- areas ---------------------------------------------------------------------------
        // Top-level folders; a lone dominant folder (src/, crates/) is opened one level further.
        let mut own: Vec<u32> = vec![0];
        let mut area_dirs: Vec<u32> = self.dirs[0].subdirs.clone();
        for _ in 0..3 {
            let total: usize = self.dirs[0].nfiles.max(1);
            let big = area_dirs
                .iter()
                .copied()
                .max_by_key(|&d| self.dirs[d as usize].nfiles);
            let Some(big) = big else { break };
            let dominant = self.dirs[big as usize].nfiles * 2 >= total;
            if (area_dirs.len() >= 4 && !dominant) || self.dirs[big as usize].subdirs.is_empty() {
                break;
            }
            area_dirs.retain(|&d| d != big);
            own.push(big);
            area_dirs.extend(self.dirs[big as usize].subdirs.iter().copied());
        }
        let mut areas: Vec<Area> = vec![];
        let mut area_of: HashMap<u32, usize> = HashMap::new();
        for &d in &own {
            area_of.insert(d, areas.len());
            let p = &self.dirs[d as usize].path;
            areas.push(Area {
                name: if p.is_empty() {
                    "(root files)".into()
                } else {
                    format!("{p}/ (loose files)")
                },
                dir: d,
                files: vec![],
                symbols: 0,
                langs: HashMap::new(),
                tests: 0,
                docs: 0,
            });
        }
        for &d in &area_dirs {
            area_of.insert(d, areas.len());
            areas.push(Area {
                name: self.dirs[d as usize].path.clone(),
                dir: d,
                files: vec![],
                symbols: 0,
                langs: HashMap::new(),
                tests: 0,
                docs: 0,
            });
        }
        let mut memo: HashMap<u32, usize> = area_of.clone();
        let mut area_for_dir = |mut d: u32| -> usize {
            let mut path = vec![];
            let found = loop {
                if let Some(&a) = memo.get(&d) {
                    break a;
                }
                path.push(d);
                let p = self.dirs[d as usize].parent;
                if p == NONE {
                    break 0;
                }
                d = p;
            };
            for p in path {
                memo.insert(p, found);
            }
            found
        };
        let mut file_area = vec![0usize; self.files.len()];
        let (mut test_files, mut doc_files) = (0usize, 0usize);
        for (i, f) in self.files.iter().enumerate() {
            let a = area_for_dir(self.file_dir[i]);
            file_area[i] = a;
            let ar = &mut areas[a];
            ar.files.push(i as u32);
            ar.symbols += f.symbols;
            *ar.langs.entry(f.lang.clone()).or_default() += 1;
            if is_test_path(&f.path) {
                ar.tests += 1;
                test_files += 1;
            }
            if is_doc_file(&f.path, &f.lang) {
                ar.docs += 1;
                doc_files += 1;
            }
        }
        // Area dependency weights from the file-level overview (documentation links excluded).
        let non_code: Vec<bool> = self
            .kinds
            .iter()
            .map(|k| NON_CODE.contains(&k.as_str()))
            .collect();
        let mut area_edges: HashMap<(usize, usize), u64> = HashMap::new();
        let mut internal = vec![0u64; areas.len()];
        for e in &self.file_edges {
            if non_code[e.kind as usize] {
                continue;
            }
            let (a, b) = (file_area[e.src as usize], file_area[e.dst as usize]);
            if a == b {
                internal[a] += u64::from(e.n);
            } else {
                *area_edges.entry((a, b)).or_default() += u64::from(e.n);
            }
        }
        let mut order: Vec<usize> = (0..areas.len())
            .filter(|&i| !areas[i].files.is_empty())
            .collect();
        order.sort_by_key(|&i| std::cmp::Reverse(areas[i].files.len()));
        let shown: Vec<usize> = order.iter().copied().take(MAX_AREAS).collect();
        let hidden = order.len().saturating_sub(shown.len());

        // ---- document ------------------------------------------------------------------------
        let mut o = String::new();
        let _ = writeln!(o, "# {name} - Kortex report\n");
        let _ = writeln!(
            o,
            "_Generated {} from the Kortex index (generation `{}`)._\n",
            utc_string(now),
            &gen_id[..gen_id.len().min(12)]
        );
        let _ = writeln!(o, "## Overview\n");
        let mut langs: Vec<(&String, &(usize, i64))> =
            size_by_lang.iter().filter(|(l, _)| !l.is_empty()).collect();
        langs.sort_by_key(|(l, (n, _))| (std::cmp::Reverse(*n), (*l).clone()));
        let lang_text = langs
            .iter()
            .take(4)
            .map(|(l, (n, _))| format!("{l} ({})", pct(*n, nfiles)))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(
            o,
            "**{name}** is made of {nfiles} indexed files ({}) holding {nsyms} symbols connected by {nedges} relationships{}. It is organised into {} top-level areas{}.\n",
            human(total_size),
            if lang_text.is_empty() {
                String::new()
            } else {
                format!(", written mostly in {lang_text}")
            },
            shown.len() + hidden,
            if hidden > 0 {
                format!(" ({hidden} small ones are folded into the totals)")
            } else {
                String::new()
            }
        );
        let _ = writeln!(
            o,
            "### Languages\n\n| Language | Files | Share | Size |\n|---|---:|---:|---:|"
        );
        for (l, (n, s)) in langs.iter().take(15) {
            let _ = writeln!(
                o,
                "| {} | {n} | {} | {} |",
                esc(l),
                pct(*n, nfiles),
                human(*s)
            );
        }
        let other = size_by_lang.get("").map_or(0, |v| v.0);
        if other > 0 {
            let _ = writeln!(
                o,
                "| (unclassified) | {other} | {} | {} |",
                pct(other, nfiles),
                human(size_by_lang[""].1)
            );
        }
        let _ = writeln!(o, "\n### Size and shape\n");
        let _ = writeln!(
            o,
            "- Files: {nfiles}; symbols: {nsyms}; relationships: {nedges}."
        );
        let kinds_text = kind_counts
            .iter()
            .take(8)
            .map(|(k, c)| format!("{c} {k}"))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = writeln!(o, "- Symbol kinds: {kinds_text}.");
        let _ = writeln!(o, "\n### Top-level folders\n");
        for &i in shown.iter().take(20) {
            let a = &areas[i];
            let _ = writeln!(o, "- `{}` - {}", a.name, self.describe(a));
        }
        let _ = writeln!(o, "\n### Entry points\n");
        let mut entries: Vec<&str> = self
            .files
            .iter()
            .map(|f| f.path.as_str())
            .filter(|p| is_entry_name(p.rsplit('/').next().unwrap_or(p)))
            .collect();
        entries.sort_by_key(|p| (p.matches('/').count(), p.to_string()));
        if entries.is_empty() && mains.is_empty() && routes.is_empty() {
            let _ = writeln!(o, "No conventional entry points were detected.");
        }
        for p in entries.iter().take(12) {
            let _ = writeln!(o, "- `{p}`");
        }
        for (p, l) in mains.iter().take(8) {
            let _ = writeln!(o, "- `main` in `{p}:{l}`");
        }
        if !routes.is_empty() {
            let _ = writeln!(o, "- {} HTTP routes (see below).", routes.len());
        }
        // most connected files
        let mut by_deg: Vec<usize> = (0..self.files.len()).collect();
        by_deg.sort_by_key(|&i| std::cmp::Reverse(self.file_code_deg[i]));
        let _ = writeln!(o, "\n### Most connected files\n");
        for &i in by_deg
            .iter()
            .filter(|&&i| self.file_code_deg[i] > 0)
            .take(8)
        {
            let _ = writeln!(
                o,
                "- `{}` - {} code relationships",
                self.files[i].path, self.file_code_deg[i]
            );
        }
        // symbols
        let top_syms = self.top_symbols(&by_deg)?;
        let _ = writeln!(o, "\n### Most connected symbols\n");
        for s in top_syms.iter().take(8) {
            let _ = writeln!(
                o,
                "- `{}` ({}) in `{}:{}` - {} incoming; {} files depend on its file",
                s.0, s.1, s.2, s.3, s.4, s.5
            );
        }
        let _ = writeln!(o, "\n### Other facts\n");
        let ext_pkgs = externals
            .iter()
            .filter(|e| e.0.starts_with("package"))
            .count();
        let _ = writeln!(
            o,
            "- External dependencies: {}.",
            if externals.is_empty() {
                "none detected".into()
            } else {
                format!(
                    "{} distinct targets reached from the code ({ext_pkgs} packages in the top list)",
                    externals.len()
                )
            }
        );
        let _ = writeln!(
            o,
            "- Documentation: {doc_files} document files, {} sections/requirements; {documented} of {code_symbols} code symbols ({}) are linked from documentation.",
            kc("doc_section") + kc("doc_requirement"),
            pct(documented as usize, code_symbols as usize)
        );
        let _ = writeln!(
            o,
            "- Tests: {}.",
            if test_files + kc("test") as usize == 0 {
                "none detected".into()
            } else {
                format!(
                    "{test_files} test files and {} indexed test symbols",
                    kc("test")
                )
            }
        );
        let current = self.current_generation().ok();
        let fresh = match &current {
            Some(c) if c == gen_id => "current at the time of the report".to_owned(),
            Some(_) => "STALE: the index was updated after this view loaded".to_owned(),
            None => "freshness could not be checked".to_owned(),
        };
        let _ = writeln!(o, "- Index: committed {committed}; {fresh}.");
        let caveats = [
            (with_problems > 0).then(|| format!("{with_problems} files were parsed with problems, so their symbols may be partial")),
            resolutions.iter().find(|r| r.0 == "unresolved").filter(|r| r.1 > 0).map(|r| format!("{} relationships could not be resolved to a target", r.1)),
            resolutions.iter().find(|r| r.0 == "ambiguous").filter(|r| r.1 > 0).map(|r| format!("{} relationships are ambiguous (several possible targets)", r.1)),
        ];
        let caveats: Vec<String> = caveats.into_iter().flatten().collect();
        if caveats.is_empty() {
            let _ = writeln!(o, "- Caveats: none recorded.");
        } else {
            let _ = writeln!(o, "- Caveats: {}.", caveats.join("; "));
        }

        // ---- architecture --------------------------------------------------------------------
        let _ = writeln!(o, "\n## Architecture graph\n");
        let _ = writeln!(
            o,
            "Each box is a top-level area (files in brackets); an arrow means code in one area uses code in another, labelled with the number of relationships.\n"
        );
        let pos: HashMap<usize, usize> = shown.iter().enumerate().map(|(n, &i)| (i, n)).collect();
        let mut edges: Vec<(usize, usize, u64)> = area_edges
            .iter()
            .filter_map(|(&(a, b), &w)| Some((*pos.get(&a)?, *pos.get(&b)?, w)))
            .collect();
        edges.sort_by_key(|&(a, b, w)| (std::cmp::Reverse(w), a, b));
        edges.truncate(80);
        let _ = writeln!(o, "```mermaid\nflowchart LR");
        for (n, &i) in shown.iter().enumerate() {
            let _ = writeln!(
                o,
                "    a{n}[\"{} ({})\"]",
                mm(&areas[i].name),
                areas[i].files.len()
            );
        }
        for (a, b, w) in &edges {
            let _ = writeln!(o, "    a{a} -->|{w}| a{b}");
        }
        let _ = writeln!(o, "```\n");
        let _ = writeln!(o, "| From | To | Relationships |\n|---|---|---:|");
        for (a, b, w) in &edges {
            let _ = writeln!(
                o,
                "| {} | {} | {w} |",
                esc(&areas[shown[*a]].name),
                esc(&areas[shown[*b]].name)
            );
        }
        if edges.is_empty() {
            let _ = writeln!(o, "| (no dependencies between areas found) | | |");
        }

        // ---- areas ---------------------------------------------------------------------------
        let _ = writeln!(o, "\n## Areas\n");
        for &i in shown.iter().take(12) {
            let a = &areas[i];
            let _ = writeln!(o, "### {}\n", a.name);
            let _ = writeln!(o, "- Purpose: {}.", self.describe(a));
            let mut fl = a.files.clone();
            fl.sort_by_key(|&f| std::cmp::Reverse(self.file_code_deg[f as usize]));
            let keys: Vec<&u32> = fl
                .iter()
                .filter(|&&f| self.file_code_deg[f as usize] > 0)
                .take(5)
                .collect();
            if !keys.is_empty() {
                let _ = writeln!(
                    o,
                    "- Key files: {}.",
                    keys.iter()
                        .map(|&&f| format!("`{}`", self.files[f as usize].path))
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                let mut syms = vec![];
                for &&f in keys.iter().take(2) {
                    let path = self.files[f as usize].path.clone();
                    for c in self.file_symbols(&path, 60)?.into_iter().take(3) {
                        syms.push((c.1, c.2));
                    }
                }
                if !syms.is_empty() {
                    let _ = writeln!(
                        o,
                        "- Key symbols: {}.",
                        syms.iter()
                            .map(|s| format!("`{}` ({})", s.0, s.1))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                }
            }
            let list = |outgoing: bool| {
                let mut v: Vec<(usize, u64)> = area_edges
                    .iter()
                    .filter(|((x, y), _)| if outgoing { *x == i } else { *y == i })
                    .map(|(&(x, y), &w)| (if outgoing { y } else { x }, w))
                    .collect();
                v.sort_by_key(|&(k, w)| (std::cmp::Reverse(w), k));
                if v.is_empty() {
                    "none".to_owned()
                } else {
                    v.iter()
                        .take(5)
                        .map(|&(k, w)| format!("`{}` ({w})", areas[k].name))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            };
            let _ = writeln!(o, "- Depends on: {}.", list(true));
            let _ = writeln!(o, "- Used by: {}.", list(false));
            let _ = writeln!(
                o,
                "- Size: {} files, {} symbols, {} internal relationships.",
                a.files.len(),
                a.symbols,
                internal[i]
            );
            let _ = writeln!(
                o,
                "- Tests: {}.",
                if a.tests > 0 {
                    format!("{} test files", a.tests)
                } else {
                    "none inside this area".into()
                }
            );
            let _ = writeln!(
                o,
                "- Docs: {}.\n",
                if a.docs > 0 {
                    format!("{} document files", a.docs)
                } else {
                    "none inside this area".into()
                }
            );
        }
        if shown.len() > 12 {
            let _ = writeln!(
                o,
                "_{} more areas are listed in the architecture table above._\n",
                shown.len() - 12
            );
        }

        // ---- entry points and routes ---------------------------------------------------------
        let _ = writeln!(o, "## Entry points and routes\n");
        if routes.is_empty() && entries.is_empty() && mains.is_empty() {
            let _ = writeln!(o, "None detected.\n");
        }
        for p in entries.iter().take(20) {
            let _ = writeln!(o, "- File `{p}`");
        }
        for (p, l) in &mains {
            let _ = writeln!(o, "- `main` function at `{p}:{l}`");
        }
        if !routes.is_empty() {
            let _ = writeln!(o, "\n| Route | Defined in |\n|---|---|");
            for (n, q, p, l) in &routes {
                let _ = writeln!(
                    o,
                    "| {} | `{p}:{l}` |",
                    esc(if q.is_empty() { n } else { q })
                );
            }
        }

        // ---- risk ----------------------------------------------------------------------------
        let _ = writeln!(o, "\n## Most connected / highest-risk symbols\n");
        let _ = writeln!(
            o,
            "Changing these affects the most callers. Counts are incoming code relationships and the number of distinct files with a code relationship into the symbol's file.\n"
        );
        let _ = writeln!(
            o,
            "| Symbol | Kind | Location | Incoming | Files depending on its file |\n|---|---|---|---:|---:|"
        );
        for s in &top_syms {
            let _ = writeln!(
                o,
                "| `{}` | {} | `{}:{}` | {} | {} |",
                esc(&s.0),
                s.1,
                s.2,
                s.3,
                s.4,
                s.5
            );
        }
        if top_syms.is_empty() {
            let _ = writeln!(o, "| (no connected symbols found) | | | | |");
        }

        // ---- externals, docs, tests ----------------------------------------------------------
        let _ = writeln!(o, "\n## External dependencies\n");
        if externals.is_empty() {
            let _ = writeln!(
                o,
                "No calls to code outside the repository were recorded.\n"
            );
        } else {
            let _ = writeln!(o, "| Dependency | Uses | Files |\n|---|---:|---:|");
            for (l, n, f) in &externals {
                let _ = writeln!(o, "| {} | {n} | {f} |", esc(l));
            }
        }
        let _ = writeln!(o, "\n## Documentation\n");
        let _ = writeln!(
            o,
            "{doc_files} documentation files, {} sections and {} requirements. {documented} of {code_symbols} code symbols ({}) are the target of a documentation link.\n",
            kc("doc_section"),
            kc("doc_requirement"),
            pct(documented as usize, code_symbols as usize)
        );
        let mut docs: Vec<&str> = self
            .files
            .iter()
            .filter(|f| is_doc_file(&f.path, &f.lang))
            .map(|f| f.path.as_str())
            .collect();
        docs.sort_by_key(|p| (p.matches('/').count(), p.to_string()));
        for p in docs.iter().take(15) {
            let _ = writeln!(o, "- `{p}`");
        }
        let _ = writeln!(o, "\n## Tests\n");
        let _ = writeln!(
            o,
            "{test_files} test files ({} of all files) and {} indexed test symbols.\n",
            pct(test_files, nfiles),
            kc("test")
        );
        let mut tdirs: HashMap<String, usize> = HashMap::new();
        for f in self.files.iter().filter(|f| is_test_path(&f.path)) {
            let d = f.path.rsplit_once('/').map_or(".", |x| x.0);
            *tdirs.entry(d.to_owned()).or_default() += 1;
        }
        let mut tdirs: Vec<_> = tdirs.into_iter().collect();
        tdirs.sort_by_key(|(d, n)| (std::cmp::Reverse(*n), d.clone()));
        for (d, n) in tdirs.iter().take(12) {
            let _ = writeln!(o, "- `{d}` - {n} test files");
        }
        let untested: Vec<&str> = shown
            .iter()
            .filter(|&&i| {
                areas[i].tests == 0
                    && areas[i].files.len() > 3
                    && !is_test_path(&areas[i].name)
                    && areas[i].docs * 2 < areas[i].files.len()
            })
            .map(|&i| areas[i].name.as_str())
            .take(10)
            .collect();
        if !untested.is_empty() {
            let _ = writeln!(
                o,
                "\nAreas with no test files of their own: {}.",
                untested
                    .iter()
                    .map(|s| format!("`{s}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }

        // ---- index details -------------------------------------------------------------------
        let _ = writeln!(o, "\n## Index details\n");
        let _ = writeln!(o, "- Generation: `{gen_id}`\n- Committed: {committed}");
        if !git_head.is_empty() {
            let _ = writeln!(o, "- Git head at indexing: `{git_head}`");
        }
        let _ = writeln!(o, "- Parser: `{grammar}`\n- Index freshness: {fresh}");
        let _ = writeln!(
            o,
            "- Languages: {}",
            if langs.is_empty() {
                "none".into()
            } else {
                langs
                    .iter()
                    .map(|(l, (n, _))| format!("{l} ({n})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        );
        let _ = writeln!(
            o,
            "- Relationship resolution: {}",
            resolutions
                .iter()
                .map(|(r, c)| format!("{r} {c}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let _ = writeln!(o, "- Files parsed with problems: {with_problems}");
        let _ = writeln!(
            o,
            "- Files larger than {} bytes are skipped by the indexer.",
            self.max_file_bytes
        );
        let _ = writeln!(o, "- Project root: `{}`", self.root.display());
        let _ = writeln!(
            o,
            "\nTo reproduce: run `kortex index <project> --verify`, then `kortex report <project> --output report.md`. Figures come from the index only; nothing was executed."
        );
        Ok(o)
    }

    fn describe(&self, a: &Area) -> String {
        let mut l: Vec<(&String, &usize)> = a.langs.iter().filter(|(k, _)| !k.is_empty()).collect();
        l.sort_by_key(|(k, n)| (std::cmp::Reverse(**n), (*k).clone()));
        let mix = l
            .iter()
            .take(2)
            .map(|(k, n)| format!("{k} {}", pct(**n, a.files.len())))
            .collect::<Vec<_>>()
            .join(", ");
        let base = self.dirs[a.dir as usize].path.clone();
        let what = hint(&base)
            .map(str::to_owned)
            .or_else(|| (a.tests * 2 > a.files.len()).then(|| "automated tests".to_owned()))
            .or_else(|| (a.docs * 2 > a.files.len()).then(|| "documentation".to_owned()))
            .unwrap_or_else(|| {
                if base.is_empty() {
                    "files at the top of the project".to_owned()
                } else {
                    "code and files grouped under this folder".to_owned()
                }
            });
        format!(
            "{what}; {} files, {} symbols{}",
            a.files.len(),
            a.symbols,
            if mix.is_empty() {
                String::new()
            } else {
                format!(" ({mix})")
            }
        )
    }

    /// Up to `limit` code symbols of a file as (id, name, kind, line, incoming count capped at 300),
    /// most depended-on first. Cheap: one indexed range scan per symbol.
    fn file_symbols(&self, path: &str, limit: usize) -> Result<Vec<FileSymbol>> {
        let mut st = self
            .store
            .conn
            .prepare_cached(&format!("SELECT n.id,n.name,n.kind,coalesce(n.start_line,0),(SELECT count(*) FROM (SELECT 1 FROM edges e WHERE e.generation_id=n.generation_id AND e.target_id=n.id AND e.kind NOT IN ({}) LIMIT 300)) FROM nodes n WHERE n.generation_id=?1 AND n.file_path=?2 AND n.kind IN ({CODE_KINDS}) LIMIT {limit}", crate::overview::STRUCTURAL_KINDS))
            .map_err(db_error)?;
        let mut v: Vec<_> = st
            .query_map(rusqlite::params![self.generation, path], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .map_err(db_error)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_error)?;
        v.sort_by_key(|c: &(String, String, String, i64, i64)| {
            (std::cmp::Reverse(c.4), c.1.clone())
        });
        Ok(v)
    }

    /// (name, kind, path, line, incoming, distinct files) for the most depended-on symbols,
    /// looked up only inside the most connected files.
    fn top_symbols(&self, by_deg: &[usize]) -> Result<Vec<TopSymbol>> {
        let mut cands: Vec<(String, String, String, String, i64, i64)> = vec![];
        for &f in by_deg
            .iter()
            .filter(|&&f| self.file_code_deg[f] > 0)
            .take(12)
        {
            let path = self.files[f].path.clone();
            for c in self.file_symbols(&path, 80)? {
                cands.push((c.0, c.1, c.2, path.clone(), c.3, c.4));
            }
        }
        cands.sort_by_key(|c| std::cmp::Reverse(c.5));
        // Distinct dependent files per file, from the in-memory file overview (no symbol joins).
        let mut dependents: HashMap<u32, HashSet<u32>> = HashMap::new();
        let wanted: HashSet<u32> = cands
            .iter()
            .take(30)
            .filter_map(|c| self.file_ix.get(&c.3).copied())
            .collect();
        for e in &self.file_edges {
            if wanted.contains(&e.dst) && !NON_CODE.contains(&self.kinds[e.kind as usize].as_str())
            {
                dependents.entry(e.dst).or_default().insert(e.src);
            }
        }
        let mut out = vec![];
        let mut st = self
            .store
            .conn
            .prepare_cached(&format!("SELECT count(*) FROM (SELECT 1 FROM edges e WHERE e.generation_id=?1 AND e.target_id=?2 AND e.kind NOT IN ({}) LIMIT 100000)", crate::overview::STRUCTURAL_KINDS))
            .map_err(db_error)?;
        for c in cands.into_iter().take(30) {
            let n: i64 = st
                .query_row(rusqlite::params![self.generation, c.0], |r| r.get(0))
                .map_err(db_error)?;
            let files = self
                .file_ix
                .get(&c.3)
                .and_then(|f| dependents.get(f))
                .map_or(0, |d| d.len() as i64);
            out.push((c.1, c.2, c.3, c.4, n, files));
        }
        out.sort_by_key(|o| (std::cmp::Reverse(o.4), o.0.clone()));
        out.truncate(20);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn helpers() {
        assert!(
            is_test_path("src/foo_test.go")
                && is_test_path("tests/a.rs")
                && !is_test_path("src/latest.rs")
        );
        assert_eq!(pct(1, 4), "25%");
        assert_eq!(esc("a|b"), "a\\|b");
    }
}
