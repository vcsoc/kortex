//! Human output: tables and key/value blocks. Presentation only; `--json` always carries the full
//! structured envelope, and nothing here changes what a command computes.
use serde_json::Value;
use std::{collections::HashMap, io::IsTerminal};

// ---------------------------------------------------------------------------------------------
// Theme: colour only on a terminal, width from the terminal
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(crate) struct Theme {
    pub color: bool,
    pub width: usize,
}
impl Theme {
    /// Colour when stdout is a terminal (and `NO_COLOR` is unset); width from the terminal.
    pub fn detect() -> Self {
        let tty = std::io::stdout().is_terminal();
        let color = tty
            && std::env::var_os("NO_COLOR").is_none()
            && std::env::var("TERM").map_or(true, |t| t != "dumb");
        let width = std::env::var("COLUMNS")
            .ok()
            .and_then(|c| c.parse::<usize>().ok())
            .or_else(terminal_width)
            .unwrap_or(110);
        Self {
            color,
            width: width.clamp(60, 220),
        }
    }
    #[cfg(test)]
    pub fn plain() -> Self {
        Self {
            color: false,
            width: 110,
        }
    }
    fn paint(&self, code: &str, s: &str) -> String {
        if self.color && !s.is_empty() {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_owned()
        }
    }
    pub fn bold(&self, s: &str) -> String {
        self.paint("1", s)
    }
    pub fn dim(&self, s: &str) -> String {
        self.paint("2", s)
    }
    pub fn red(&self, s: &str) -> String {
        self.paint("31", s)
    }
    pub fn green(&self, s: &str) -> String {
        self.paint("32", s)
    }
    pub fn yellow(&self, s: &str) -> String {
        self.paint("33", s)
    }
    pub fn cyan(&self, s: &str) -> String {
        self.paint("36", s)
    }
}
#[cfg(unix)]
fn terminal_width() -> Option<usize> {
    rustix::termios::tcgetwinsize(std::io::stdout())
        .ok()
        .map(|w| usize::from(w.ws_col))
        .filter(|w| *w > 0)
}
#[cfg(not(unix))]
fn terminal_width() -> Option<usize> {
    None
}

// ---------------------------------------------------------------------------------------------
// Tables
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Align {
    Left,
    Right,
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Cut {
    /// Keep the start, shorten the end: names, messages.
    End,
    /// Keep the end, shorten the start: file paths (the file name matters most).
    Start,
}
pub(crate) struct Table {
    head: Vec<&'static str>,
    align: Vec<Align>,
    cut: Vec<Cut>,
    rows: Vec<Vec<String>>,
}
impl Table {
    pub fn new(head: &[&'static str]) -> Self {
        Self {
            head: head.to_vec(),
            align: vec![Align::Left; head.len()],
            cut: vec![Cut::End; head.len()],
            rows: vec![],
        }
    }
    pub fn right(mut self, col: usize) -> Self {
        self.align[col] = Align::Right;
        self
    }
    pub fn path(mut self, col: usize) -> Self {
        self.cut[col] = Cut::Start;
        self
    }
    pub fn row<S: Into<String>>(&mut self, cells: impl IntoIterator<Item = S>) {
        let mut row: Vec<String> = cells.into_iter().map(Into::into).collect();
        row.resize(self.head.len(), String::new());
        self.rows.push(row);
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    /// Aligned columns under a rule, shrunk to fit the width by shortening the widest cells.
    pub fn render(&self, theme: &Theme, indent: usize) -> String {
        let n = self.head.len();
        let chars = |s: &str| visible(s);
        let mut widths: Vec<usize> = (0..n)
            .map(|c| {
                self.rows
                    .iter()
                    .map(|r| chars(&single_line(&r[c])))
                    .chain([chars(self.head[c])])
                    .max()
                    .unwrap_or(0)
            })
            .collect();
        let gap = 2;
        let budget = theme.width.saturating_sub(indent);
        let total = |w: &[usize]| w.iter().sum::<usize>() + gap * n.saturating_sub(1);
        while total(&widths) > budget {
            let (widest, w) = widths
                .iter()
                .copied()
                .enumerate()
                .max_by_key(|(_, w)| *w)
                .unwrap_or((0, 0));
            if w <= 10 {
                break;
            }
            widths[widest] -= 1;
        }
        let pad = " ".repeat(indent);
        let cell = |text: &str, c: usize| {
            let text = fit(&single_line(text), widths[c], self.cut[c]);
            let fill = widths[c].saturating_sub(chars(&text));
            match self.align[c] {
                Align::Left => format!("{text}{}", " ".repeat(fill)),
                Align::Right => format!("{}{text}", " ".repeat(fill)),
            }
        };
        let mut out = String::new();
        let head: Vec<String> = (0..n).map(|c| theme.bold(&cell(self.head[c], c))).collect();
        out.push_str(&format!("{pad}{}\n", head.join("  ").trim_end()));
        let rule: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();
        out.push_str(&format!("{pad}{}\n", theme.dim(&rule.join("  "))));
        for row in &self.rows {
            let cells: Vec<String> = (0..n).map(|c| cell(&row[c], c)).collect();
            out.push_str(&format!("{pad}{}\n", cells.join("  ").trim_end()));
        }
        out
    }
}
/// Characters on screen: colour codes take no room.
fn visible(s: &str) -> usize {
    if s.contains('\x1b') {
        strip(s).chars().count()
    } else {
        s.chars().count()
    }
}
fn strip(s: &str) -> String {
    let mut out = String::new();
    let mut skip = false;
    for c in s.chars() {
        match (skip, c) {
            (false, '\x1b') => skip = true,
            (true, 'm') => skip = false,
            (false, c) => out.push(c),
            _ => {}
        }
    }
    out
}
fn single_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn fit(s: &str, width: usize, cut: Cut) -> String {
    let n = s.chars().count();
    if n <= width || width < 2 || s.contains('\x1b') {
        return s.to_owned();
    }
    match cut {
        Cut::End => format!("{}…", s.chars().take(width - 1).collect::<String>()),
        Cut::Start => format!("…{}", s.chars().skip(n - (width - 1)).collect::<String>()),
    }
}

/// A block of `label  value` lines with aligned values.
fn facts(rows: &[(&str, String)], theme: &Theme) -> String {
    let width = rows
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for (key, value) in rows {
        out.push_str(&format!(
            "  {}  {}\n",
            theme.dim(&format!("{key:<width$}")),
            value
        ));
    }
    out
}
fn section(title: &str, count: Option<usize>, theme: &Theme) -> String {
    match count {
        Some(n) => format!(
            "\n  {} {}\n",
            theme.bold(title),
            theme.dim(&format!("({n})"))
        ),
        None => format!("\n  {}\n", theme.bold(title)),
    }
}

// ---------------------------------------------------------------------------------------------
// Symbols and names
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub(crate) struct Brief {
    pub name: String,
    pub kind: String,
    pub location: String,
}
impl Brief {
    pub fn of(symbol: &Value) -> Self {
        let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
        let name = if symbol["qualified_name"].is_string() {
            text(&symbol["qualified_name"])
        } else {
            text(&symbol["name"])
        };
        let location = match symbol["span"]["start_line"].as_u64() {
            Some(line) => format!("{}:{line}", text(&symbol["file_path"])),
            None => text(&symbol["file_path"]),
        };
        // A file's name already is its path.
        let location = if text(&symbol["kind"]) == "file" && name == text(&symbol["file_path"]) {
            String::new()
        } else {
            location
        };
        Self {
            name,
            kind: text(&symbol["kind"]),
            location,
        }
    }
}
/// Symbol facts by id, resolved before rendering so edge lists can show names, not hashes.
#[derive(Default)]
pub(crate) struct Names(pub HashMap<String, Brief>);
impl Names {
    fn name(&self, id: &str) -> String {
        self.0.get(id).map_or_else(|| short(id), |b| b.name.clone())
    }
    fn brief(&self, id: &str) -> Brief {
        self.0.get(id).cloned().unwrap_or_else(|| Brief {
            name: short(id),
            ..Default::default()
        })
    }
}
fn short(id: &str) -> String {
    id.chars().take(8).collect()
}
/// Ids of the symbols a human view of `value` will want names for.
pub(crate) fn wanted_ids(value: &Value) -> Vec<String> {
    fn edges(list: &Value, ids: &mut Vec<String>) {
        for e in list.as_array().into_iter().flatten() {
            for key in ["source_id", "target_id"] {
                if let Some(id) = e[key].as_str() {
                    ids.push(id.to_owned());
                }
            }
        }
    }
    let data = &value["data"];
    let mut ids: Vec<String> = vec![];
    for key in ["callers", "callees", "references", "types", "path", "edges"] {
        edges(&data[key], &mut ids);
    }
    for v in data["violations"].as_array().into_iter().flatten() {
        for key in ["source_id", "target_id"] {
            if let Some(id) = v[key].as_str() {
                ids.push(id.to_owned());
            }
        }
        edges(&v["edges"], &mut ids);
    }
    for id in data["changed_symbols"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(data["affected_symbols"].as_array().into_iter().flatten())
    {
        if let Some(id) = id.as_str() {
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    ids.dedup();
    ids.truncate(400);
    ids
}

// ---------------------------------------------------------------------------------------------
// The envelope
// ---------------------------------------------------------------------------------------------

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn count(v: &Value) -> usize {
    v.as_array().map_or(0, Vec::len)
}
fn num(v: &Value) -> String {
    v.as_u64()
        .map_or_else(|| v.to_string().trim_matches('"').to_owned(), group_digits)
}
fn group_digits(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Plain rendering without names (tests).
#[cfg(test)]
pub(crate) fn summary(value: &Value) -> Option<String> {
    render(value, &Names::default(), &Theme::plain())
}

fn header(value: &Value, title: &str, theme: &Theme) -> String {
    let index = text(&value["index_status"]);
    let state = match index {
        "fresh" => theme.green("fresh"),
        "stale" => theme.yellow("stale"),
        other => theme.dim(other),
    };
    let mut out = format!(
        "\n  {}  {}\n  {}{}{}\n",
        theme.bold("Kortex"),
        theme.cyan(title),
        theme.dim("index "),
        state,
        theme.dim(&format!(
            " · generation {} · repo {}",
            short(text(&value["generation_id"])),
            short(text(&value["repo_id"]))
        ))
    );
    if index == "stale" {
        out.push_str(&format!("  {}\n", theme.yellow("Source files, git HEAD or settings changed since this index was built, so answers describe the last indexed state. `kortex index` refreshes it (only changed files are re-parsed).")));
    }
    out
}
fn footer(value: &Value, theme: &Theme) -> String {
    let mut out = String::from("\n");
    if value["partial"] == true {
        out.push_str(&format!(
            "\n  {}\n",
            theme.dim("Partial: some files were skipped or have parser warnings, so results may be incomplete (see `kortex status`).")
        ));
    }
    if value["truncated"] == true {
        out.push_str(&format!(
            "  {}\n",
            theme.dim("Truncated: the result was cut at its configured bounds.")
        ));
    }
    if let Some(cursor) = value["page"]["next_cursor"].as_str() {
        out.push_str(&format!(
            "  {} {}\n",
            theme.dim("More results: repeat the command with"),
            theme.bold(&format!("--cursor {cursor}"))
        ));
    }
    for warning in value["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        if !warning.starts_with("Index does not match") {
            out.push_str(&format!("  {} {}\n", theme.yellow("note:"), warning));
        }
    }
    out.push_str(&format!(
        "  {}\n",
        theme.dim("Add --json for the complete structured result.")
    ));
    out
}

const ROW_CAP: usize = 40;
fn capped(table: &Table, total: usize, theme: &Theme) -> String {
    let mut out = table.render(theme, 2);
    if total > table.len() {
        out.push_str(&format!(
            "  {}\n",
            theme.dim(&format!(
                "… {} more (use --json for all)",
                total - table.len()
            ))
        ));
    }
    out
}

pub(crate) fn render(value: &Value, names: &Names, theme: &Theme) -> Option<String> {
    let data = &value["data"];
    let operation = data["operation"].as_str()?;
    let mut out = String::new();
    match operation {
        "status" => {
            out.push_str(&header(value, "status", theme));
            out.push('\n');
            out.push_str(&status_facts(data, theme));
        }
        "query" => out.push_str(&query_view(value, theme)),
        "context" => out.push_str(&context_view(value, names, theme)),
        "impact" => out.push_str(&impact_view(value, names, theme)),
        "trace" => out.push_str(&trace_view(value, names, theme)),
        "changes" => out.push_str(&changes_view(value, names, theme)),
        "graph" => out.push_str(&graph_view(value, names, theme)),
        "routes" => out.push_str(&routes_view(value, theme)),
        "communities" => out.push_str(&communities_view(value, theme)),
        "flows" => out.push_str(&flows_view(value, theme)),
        "docs" => out.push_str(&docs_view(value, theme)),
        "drift" => out.push_str(&drift_view(value, theme)),
        "check" => out.push_str(&check_view(value, names, theme)),
        "list_repos" => out.push_str(&repos_view(value, theme)),
        "files" => out.push_str(&files_view(value, theme)),
        _ => return None,
    }
    out.push_str(&footer(value, theme));
    Some(out)
}

fn status_facts(data: &Value, theme: &Theme) -> String {
    let mut rows: Vec<(&str, String)> = vec![];
    if data["root"].is_string() {
        rows.push(("Project", text(&data["root"]).to_owned()));
    }
    rows.push(("Files", num(&data["files"])));
    rows.push(("Symbols", num(&data["symbols"])));
    rows.push(("Relationships", num(&data["edges"])));
    if let Some(skipped) = data["skipped_files"].as_u64().filter(|n| *n > 0) {
        rows.push((
            "Skipped files",
            format!(
                "{} (over the resource budget; see `kortex status --json`)",
                group_digits(skipped)
            ),
        ));
    }
    rows.push(("Integrity", text(&data["integrity"]).to_owned()));
    rows.push((
        "Diagnostics",
        format!(
            "{} discovery · {} parser",
            num(&data["diagnostic_count"]),
            num(&data["parser_diagnostic_count"])
        ),
    ));
    if data["git_head"].is_string() {
        rows.push(("Git head", short(text(&data["git_head"]))));
    }
    facts(&rows, theme)
}

fn query_view(value: &Value, theme: &Theme) -> String {
    let data = &value["data"];
    let mut out = header(value, "query", theme);
    let items = data["items"].as_array().cloned().unwrap_or_default();
    let best = data["layers"]["best"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    if !best.is_empty() {
        out.push_str(&section(
            "Best matches (words and meaning combined)",
            Some(best.len()),
            theme,
        ));
        let mut t = Table::new(&["#", "KIND", "SYMBOL", "LOCATION", "FOUND BY"])
            .path(3)
            .right(0);
        for (i, item) in best.iter().enumerate() {
            let location = match item["line"].as_i64() {
                Some(line) => format!("{}:{line}", text(&item["path"])),
                None => text(&item["path"]).to_owned(),
            };
            let name = if item["qualified_name"].is_string() {
                text(&item["qualified_name"])
            } else {
                text(&item["name"])
            };
            let found_by = item["found_by"]
                .as_array()
                .map(|f| {
                    f.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" + ")
                })
                .unwrap_or_default();
            t.row([
                (i + 1).to_string(),
                text(&item["kind"]).to_owned(),
                name.to_owned(),
                location,
                found_by,
            ]);
        }
        out.push_str(&t.render(theme, 2));
    }
    out.push_str(&section(
        "Matches by name and path",
        Some(items.len()),
        theme,
    ));
    if items.is_empty() {
        out.push_str(&format!("  {}\n", theme.dim("none")));
    } else {
        let mut t = Table::new(&["#", "KIND", "SYMBOL", "LOCATION"])
            .path(3)
            .right(0);
        for (i, hit) in items.iter().enumerate() {
            let b = Brief::of(&hit["symbol"]);
            t.row([(i + 1).to_string(), b.kind, b.name, b.location]);
        }
        out.push_str(&t.render(theme, 2));
    }
    let layers = &data["layers"];
    if layers.is_object() {
        for (key, title, why) in [
            (
                "determined",
                "Determined: words, stems, concepts, documents",
                "WHY",
            ),
            ("meaning", "Meaning: embedded language model", "SIMILARITY"),
        ] {
            let list = layers[key].as_array().cloned().unwrap_or_default();
            if list.is_empty() {
                continue;
            }
            out.push_str(&section(title, Some(list.len()), theme));
            let mut t = Table::new(&["KIND", "SYMBOL", "LOCATION", why]).path(2);
            for item in &list {
                let location = match item["line"].as_i64() {
                    Some(line) => format!("{}:{line}", text(&item["path"])),
                    None => text(&item["path"]).to_owned(),
                };
                let name = if item["qualified_name"].is_string() {
                    text(&item["qualified_name"])
                } else {
                    text(&item["name"])
                };
                let detail = if key == "meaning" {
                    format!("{:.0}%", item["similarity"].as_f64().unwrap_or(0.0) * 100.0)
                } else {
                    item["why"]
                        .as_array()
                        .map(|w| {
                            w.iter()
                                .filter_map(Value::as_str)
                                .take(2)
                                .collect::<Vec<_>>()
                                .join("; ")
                        })
                        .unwrap_or_default()
                };
                t.row([
                    text(&item["kind"]).to_owned(),
                    name.to_owned(),
                    location,
                    detail,
                ]);
            }
            out.push_str(&t.render(theme, 2));
        }
        for note in layers["notes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            out.push_str(&format!("  {} {note}\n", theme.yellow("note:")));
        }
    }
    out
}

fn call_site(edge: &Value) -> String {
    // Evidence reads `path:line: name (...)`; the call site is its first two parts.
    let ev = text(&edge["evidence"]);
    let mut parts = ev.splitn(3, ':');
    match (parts.next(), parts.next()) {
        (Some(path), Some(line))
            if line.trim().chars().all(|c| c.is_ascii_digit()) && !line.trim().is_empty() =>
        {
            format!("{path}:{}", line.trim())
        }
        _ => String::new(),
    }
}
fn evidence_name(edge: &Value) -> String {
    let ev = text(&edge["evidence"]);
    ev.splitn(3, ':')
        .nth(2)
        .map_or_else(|| ev.to_owned(), |s| s.trim().to_owned())
}
/// Related symbols along edges: the other end of each edge, where it is defined, and where it is used.
fn edge_table(edges: &Value, names: &Names, incoming: bool, theme: &Theme) -> String {
    let list = edges.as_array().cloned().unwrap_or_default();
    let mut t = Table::new(&["SYMBOL", "KIND", "DEFINED AT", "USED AT", "RESOLUTION"])
        .path(2)
        .path(3);
    for e in list.iter().take(ROW_CAP) {
        let other = if incoming {
            e["source_id"].as_str()
        } else {
            e["target_id"].as_str()
        };
        match other {
            Some(id) => {
                let b = names.brief(id);
                t.row([
                    b.name,
                    b.kind,
                    b.location,
                    call_site(e),
                    text(&e["resolution"]).to_owned(),
                ]);
            }
            None => t.row([
                evidence_name(e),
                String::new(),
                String::new(),
                call_site(e),
                text(&e["resolution"]).to_owned(),
            ]),
        }
    }
    capped(&t, list.len(), theme)
}

fn context_view(value: &Value, names: &Names, theme: &Theme) -> String {
    let data = &value["data"];
    let s = &data["symbol"];
    let b = Brief::of(s);
    let mut out = header(value, &format!("context · {}", b.name), theme);
    out.push_str(&ambiguity_block(data, theme));
    out.push('\n');
    let mut rows = vec![
        ("Symbol", b.name.clone()),
        ("Kind", b.kind.clone()),
        ("Defined at", b.location.clone()),
    ];
    if !text(&s["signature"]).is_empty() {
        rows.push(("Signature", single_line(text(&s["signature"]))));
    }
    if data["owner"].is_object() && data["owner"]["kind"] != "file" {
        rows.push(("Inside", Brief::of(&data["owner"]).name));
    }
    if let Some(doc) = s["doc_comment"].as_str() {
        rows.push(("Doc comment", doc.lines().next().unwrap_or("").to_owned()));
    }
    out.push_str(&facts(&rows, theme));
    out.push_str(&section("Summary", None, theme));
    let mut t = Table::new(&[
        "CALLERS",
        "CALLEES",
        "REFERENCES",
        "USES TYPES",
        "TESTS",
        "DOCUMENTS",
    ])
    .right(0)
    .right(1)
    .right(2)
    .right(3)
    .right(4)
    .right(5);
    t.row(
        [
            count(&data["callers"]),
            count(&data["callees"]),
            count(&data["references"]),
            count(&data["types"]),
            count(&data["tests"]),
            count(&data["documentation"]),
        ]
        .map(|n| n.to_string()),
    );
    out.push_str(&t.render(theme, 2));
    for (title, key, incoming) in [
        ("Callers", "callers", true),
        ("Callees", "callees", false),
        ("References", "references", true),
        ("Uses types", "types", false),
    ] {
        if count(&data[key]) > 0 {
            out.push_str(&section(title, Some(count(&data[key])), theme));
            out.push_str(&edge_table(&data[key], names, incoming, theme));
        }
    }
    if count(&data["tests"]) > 0 {
        out.push_str(&section(
            "Related tests",
            Some(count(&data["tests"])),
            theme,
        ));
        let mut t = Table::new(&["TEST", "LOCATION"]).path(1);
        for test in data["tests"].as_array().into_iter().flatten().take(ROW_CAP) {
            let b = Brief::of(test);
            t.row([b.name, b.location]);
        }
        out.push_str(&t.render(theme, 2));
    }
    if count(&data["documentation"]) > 0 {
        out.push_str(&section(
            "Documentation",
            Some(count(&data["documentation"])),
            theme,
        ));
        out.push_str(&doc_refs(&data["documentation"], theme));
    }
    out
}
fn doc_refs(list: &Value, theme: &Theme) -> String {
    let mut t = Table::new(&["RELATIONSHIP", "RESOLUTION", "DOCUMENT", "LINE", "SECTION"])
        .path(2)
        .right(3);
    for d in list.as_array().into_iter().flatten().take(ROW_CAP) {
        let document = if d["document"].is_string() {
            text(&d["document"])
        } else {
            text(&d["path"])
        };
        let section = if d["section"].is_string() {
            text(&d["section"])
        } else {
            text(&d["name"])
        };
        t.row([
            text(&d["relationship"]).to_owned(),
            text(&d["resolution"]).to_owned(),
            document.to_owned(),
            num(&d["line"]),
            section.to_owned(),
        ]);
    }
    t.render(theme, 2)
}

fn symbols_table(list: &Value, theme: &Theme, total: usize) -> String {
    let mut t = Table::new(&["KIND", "SYMBOL", "LOCATION"]).path(2);
    for s in list.as_array().into_iter().flatten().take(ROW_CAP) {
        let b = Brief::of(s);
        t.row([b.kind, b.name, b.location]);
    }
    capped(&t, total, theme)
}
/// When a name matched several symbols: which one was used, which were passed over, and how to pick another.
fn ambiguity_block(data: &Value, theme: &Theme) -> String {
    let notes: Vec<&Value> = match &data["ambiguity"] {
        Value::Array(list) => list.iter().collect(),
        Value::Object(_) => vec![&data["ambiguity"]],
        _ => return String::new(),
    };
    let mut out = String::new();
    for note in notes {
        let chosen = &note["chosen"];
        out.push_str(&format!(
            "\n  {} {} matches {} symbols; using {} {} ({}:{}). {}\n",
            theme.yellow("note:"),
            theme.bold(text(&note["selector"])),
            num(&note["matches"]),
            text(&chosen["kind"]),
            text(&chosen["qualified_name"]),
            text(&chosen["file_path"]),
            num(&chosen["line"]),
            theme.dim("Others:")
        ));
        let mut t = Table::new(&["KIND", "SYMBOL", "LOCATION", "USED BY"])
            .path(2)
            .right(3);
        for o in note["others"].as_array().into_iter().flatten().take(6) {
            t.row([
                text(&o["kind"]).to_owned(),
                text(&o["qualified_name"]).to_owned(),
                format!("{}:{}", text(&o["file_path"]), num(&o["line"])),
                num(&o["inbound"]),
            ]);
        }
        out.push_str(&t.render(theme, 4));
        out.push_str(&format!(
            "  {}\n",
            theme.dim("Pick another with path:name, for example the location above.")
        ));
    }
    out
}

fn risk_painted(level: &str, theme: &Theme) -> String {
    let word = level.to_uppercase();
    match level {
        "critical" => theme.red(&theme.bold(&word)),
        "high" => theme.red(&word),
        "medium" => theme.yellow(&word),
        _ => theme.green(&word),
    }
}

fn impact_view(value: &Value, names: &Names, theme: &Theme) -> String {
    let _ = names;
    let data = &value["data"];
    let b = Brief::of(&data["target"]);
    let mut out = header(value, &format!("impact · {}", b.name), theme);
    out.push_str(&ambiguity_block(data, theme));
    out.push('\n');
    let files = &data["files"];
    let mut facts_rows = vec![
        ("Target", format!("{}  {}", b.name, theme.dim(&b.location))),
        (
            "Dependents",
            format!(
                "{} files ({} directly), {} test files, {} modules",
                num(&files["total"]),
                num(&files["direct"]),
                num(&files["tests"]),
                num(&files["modules"])
            ),
        ),
        (
            "Reach",
            format!(
                "{} direct · {} indirect symbols",
                num(&data["direct"]),
                num(&data["indirect"])
            ),
        ),
        (
            "Risk",
            format!(
                "{}  {}",
                risk_painted(text(&data["risk"]), theme),
                theme.dim(&format!(
                    "score {}/100: see the factors below",
                    num(&data["risk_score"])
                ))
            ),
        ),
    ];
    if let Some(targets) = data["targets"].as_array() {
        facts_rows.insert(
            1,
            (
                "Also merged",
                format!(
                    "{} more declarations of the same name",
                    targets.len().saturating_sub(1)
                ),
            ),
        );
    }
    out.push_str(&facts(&facts_rows, theme));
    let factors = data["risk_factors"].as_array().cloned().unwrap_or_default();
    if !factors.is_empty() {
        out.push_str(&section("Why this risk", Some(factors.len()), theme));
        let mut t = Table::new(&["FACTOR", "EVIDENCE", "POINTS"]).right(2);
        for f in &factors {
            let p = f["points"].as_i64().unwrap_or(0);
            t.row([
                text(&f["factor"]).to_owned(),
                text(&f["detail"]).to_owned(),
                if p > 0 {
                    format!("+{p}")
                } else {
                    p.to_string()
                },
            ]);
        }
        out.push_str(&t.render(theme, 2));
    }
    let dependents = data["affected_files"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    out.push_str(&section(
        "Files that depend on it",
        Some(dependents.len()),
        theme,
    ));
    if dependents.is_empty() {
        out.push_str(&format!(
            "  {}\n",
            theme.dim("none within the configured depth")
        ));
    } else {
        let mut t = Table::new(&["FILE", "DIRECT", "TOTAL", "TEST"])
            .path(0)
            .right(1)
            .right(2);
        for f in dependents.iter().take(ROW_CAP) {
            t.row([
                text(&f["path"]).to_owned(),
                num(&f["direct"]),
                num(&f["total"]),
                if f["is_test"] == true {
                    "yes".into()
                } else {
                    String::new()
                },
            ]);
        }
        out.push_str(&capped(&t, dependents.len(), theme));
    }
    if let Some(others) = data["other_repositories"].as_array() {
        out.push_str(&section(
            "Other projects (matched by name only)",
            Some(others.len()),
            theme,
        ));
        let mut t = Table::new(&["PROJECT", "RESULT", "RISK", "FILES", "DIRECT", "DEFINED IN"])
            .right(3)
            .right(4);
        for o in others {
            if o["found"] == true {
                t.row([
                    text(&o["project"]).to_owned(),
                    "found".into(),
                    text(&o["risk"]).to_owned(),
                    num(&o["files"]["total"]),
                    num(&o["files"]["direct"]),
                    format!(
                        "{}:{}",
                        text(&o["target"]["file_path"]),
                        num(&o["target"]["line"])
                    ),
                ]);
            } else {
                t.row([
                    text(&o["project"]).to_owned(),
                    format!("{}: {}", text(&o["error"]), text(&o["message"])),
                    String::new(),
                    String::new(),
                    String::new(),
                    String::new(),
                ]);
            }
        }
        out.push_str(&t.render(theme, 2));
        for o in others.iter().filter(|o| o["found"] == true) {
            let files = o["affected_files"].as_array().cloned().unwrap_or_default();
            if files.is_empty() {
                continue;
            }
            out.push_str(&format!(
                "\n  {}\n",
                theme.bold(&format!(
                    "Files in {} that depend on it",
                    text(&o["project"])
                ))
            ));
            let mut t = Table::new(&["FILE", "DIRECT", "TOTAL", "TEST"])
                .path(0)
                .right(1)
                .right(2);
            for f in files.iter().take(ROW_CAP) {
                t.row([
                    text(&f["path"]).to_owned(),
                    num(&f["direct"]),
                    num(&f["total"]),
                    if f["is_test"] == true {
                        "yes".into()
                    } else {
                        String::new()
                    },
                ]);
            }
            out.push_str(&t.render(theme, 2));
        }
    }
    let symbols = count(&data["symbols"]);
    if symbols > 0 {
        out.push_str(&section("Affected symbols", Some(symbols), theme));
        out.push_str(&symbols_table(&data["symbols"], theme, symbols));
    }
    if count(&data["likely_tests"]) > 0 {
        out.push_str(&section(
            "Likely tests",
            Some(count(&data["likely_tests"])),
            theme,
        ));
        out.push_str(&symbols_table(
            &data["likely_tests"],
            theme,
            count(&data["likely_tests"]),
        ));
    }
    if count(&data["affected_documents"]) > 0 {
        out.push_str(&section(
            "Documentation that mentions them",
            Some(count(&data["affected_documents"])),
            theme,
        ));
        out.push_str(&doc_refs(&data["affected_documents"], theme));
    }
    out
}

fn trace_view(value: &Value, names: &Names, theme: &Theme) -> String {
    let data = &value["data"];
    let from = Brief::of(&data["from"]);
    let to = Brief::of(&data["to"]);
    let mut out = header(
        value,
        &format!("trace · {} → {}", from.name, to.name),
        theme,
    );
    out.push('\n');
    if data["found"] == true {
        out.push_str(&format!(
            "  {} {} edges\n",
            theme.green("Path found:"),
            count(&data["path"])
        ));
        let mut t = Table::new(&["STEP", "FROM", "RELATION", "TO", "RESOLUTION", "CALL SITE"])
            .right(0)
            .path(5);
        for (i, e) in data["path"].as_array().into_iter().flatten().enumerate() {
            t.row([
                (i + 1).to_string(),
                names.name(text(&e["source_id"])),
                text(&e["kind"]).to_owned(),
                e["target_id"]
                    .as_str()
                    .map_or(String::new(), |id| names.name(id)),
                text(&e["resolution"]).to_owned(),
                call_site(e),
            ]);
        }
        out.push_str(&t.render(theme, 2));
    } else {
        out.push_str(&format!("  {} {}\n", theme.yellow("No path found"), theme.dim("within the configured depth and node bounds (raise them with --depth and --max-nodes).")));
    }
    out
}

fn changes_view(value: &Value, names: &Names, theme: &Theme) -> String {
    let data = &value["data"];
    let mut out = header(value, "changes", theme);
    out.push('\n');
    let side = |kind: &Value, rev: &Value| -> String {
        let r = text(rev);
        if r.is_empty() {
            text(kind).to_owned()
        } else {
            format!("{} ({})", text(kind), short(r))
        }
    };
    out.push_str(&facts(
        &[
            (
                "Compared",
                format!(
                    "{}  →  {}",
                    side(&data["diff_base_kind"], &data["resolved_diff_base"]),
                    side(&data["diff_head_kind"], &data["resolved_diff_head"])
                ),
            ),
            ("Changed files", num(&json_len(&data["changes"]))),
            ("Changed symbols", num(&json_len(&data["changed_symbols"]))),
            (
                "Affected symbols",
                num(&json_len(&data["affected_symbols"])),
            ),
            ("Likely tests", num(&json_len(&data["likely_tests"]))),
            ("Documents", num(&json_len(&data["affected_documents"]))),
        ],
        theme,
    ));
    let files = data["changes"].as_array().cloned().unwrap_or_default();
    if !files.is_empty() {
        out.push_str(&section("Changed files", Some(files.len()), theme));
        let mut t = Table::new(&["STATUS", "PATH", "SYMBOLS", "MAPPING"])
            .path(1)
            .right(2);
        for c in files.iter().take(ROW_CAP) {
            t.row([
                text(&c["status"]).to_owned(),
                text(&c["path"]).to_owned(),
                count(&c["symbol_ids"]).to_string(),
                text(&c["mapping_status"]).replace('_', " "),
            ]);
        }
        out.push_str(&capped(&t, files.len(), theme));
    }
    for (title, key) in [
        ("Changed symbols", "changed_symbols"),
        ("Affected symbols", "affected_symbols"),
    ] {
        let list = data[key].as_array().cloned().unwrap_or_default();
        if list.is_empty() {
            continue;
        }
        out.push_str(&section(title, Some(list.len()), theme));
        let mut t = Table::new(&["KIND", "SYMBOL", "LOCATION"]).path(2);
        for item in list.iter().take(ROW_CAP) {
            // Either full symbol objects or ids resolved through the symbol table.
            let b = if item.is_object() {
                Brief::of(item)
            } else {
                names.brief(text(item))
            };
            t.row([b.kind, b.name, b.location]);
        }
        out.push_str(&capped(&t, list.len(), theme));
    }
    if count(&data["likely_tests"]) > 0 {
        out.push_str(&section(
            "Likely tests",
            Some(count(&data["likely_tests"])),
            theme,
        ));
        out.push_str(&symbols_table(
            &data["likely_tests"],
            theme,
            count(&data["likely_tests"]),
        ));
    }
    if count(&data["affected_documents"]) > 0 {
        out.push_str(&section(
            "Documentation touched",
            Some(count(&data["affected_documents"])),
            theme,
        ));
        out.push_str(&doc_refs(&data["affected_documents"], theme));
    }
    for w in data["warnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(8)
    {
        out.push_str(&format!("  {} {w}\n", theme.yellow("note:")));
    }
    out
}
fn json_len(v: &Value) -> Value {
    Value::from(count(v) as u64)
}

fn graph_view(value: &Value, names: &Names, theme: &Theme) -> String {
    let _ = names;
    let data = &value["data"];
    let nodes = data["nodes"].as_array().cloned().unwrap_or_default();
    let edges = data["edges"].as_array().cloned().unwrap_or_default();
    let mut out = header(value, "graph", theme);
    out.push('\n');
    out.push_str(&facts(
        &[
            ("Symbols", num(&Value::from(nodes.len() as u64))),
            ("Relationships", num(&Value::from(edges.len() as u64))),
            ("Ambiguous", num(&data["ambiguous_relationships"])),
            ("Unresolved", num(&data["unresolved_relationships"])),
        ],
        theme,
    ));
    let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
    for e in &edges {
        *kinds.entry(text(&e["kind"]).to_owned()).or_default() += 1;
    }
    out.push_str(&section("Relationships by kind", Some(kinds.len()), theme));
    let mut t = Table::new(&["KIND", "COUNT"]).right(1);
    let mut sorted: Vec<_> = kinds.into_iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    for (k, n) in sorted {
        t.row([k, group_digits(n as u64)]);
    }
    out.push_str(&t.render(theme, 2));
    out.push_str(&section("Symbols", Some(nodes.len()), theme));
    out.push_str(&symbols_table(
        &Value::Array(nodes.clone()),
        theme,
        nodes.len(),
    ));
    out.push_str(&format!(
        "  {}\n",
        theme.dim("Export the graph with --format dot or --format graphml.")
    ));
    out
}

fn routes_view(value: &Value, theme: &Theme) -> String {
    let data = &value["data"];
    let items = data["items"].as_array().cloned().unwrap_or_default();
    let mut out = header(value, "routes", theme);
    out.push_str(&section(
        "Framework-evidenced routes",
        Some(items.len()),
        theme,
    ));
    if items.is_empty() {
        out.push_str(&format!(
            "  {}\n",
            theme.dim("none found (supported: FastAPI, Flask, Express, NestJS with literal paths)")
        ));
    } else {
        let mut t = Table::new(&["METHOD", "PATH", "FRAMEWORK", "BASIS", "LOCATION", "TESTS"])
            .path(4)
            .right(5);
        for r in &items {
            t.row([
                text(&r["http_method"]).to_owned(),
                text(&r["path"]).to_owned(),
                text(&r["framework"]).to_owned(),
                match (text(&r["resolution"]), &r["mounted"]) {
                    (_, Value::Bool(false)) => "unmounted".to_owned(),
                    (basis, _) => basis.to_owned(),
                },
                format!(
                    "{}:{}",
                    text(&r["location"]["path"]),
                    num(&r["location"]["line"])
                ),
                r["tests"].as_array().map_or(0, Vec::len).to_string(),
            ]);
        }
        out.push_str(&t.render(theme, 2));
    }
    let guessed = items
        .iter()
        .filter(|r| r["resolution"] != "exact" || r["mounted"] == false)
        .count();
    if guessed > 0 {
        out.push_str(&format!(
            "  {}\n",
            theme.dim(&format!(
                "{guessed} routes are inferred (router mounts resolved by name, or no mount found); see --json notes."
            ))
        ));
    }
    let diag = count(&data["diagnostics"]);
    if diag > 0 {
        out.push_str(&format!(
            "  {}\n",
            theme.dim(&format!(
                "{diag} registrations were not statically established (see --json diagnostics)."
            ))
        ));
    }
    out
}

fn first_names(list: &Value, n: usize) -> String {
    list.as_array()
        .into_iter()
        .flatten()
        .take(n)
        .map(|s| text(&s["name"]))
        .collect::<Vec<_>>()
        .join(", ")
}

fn communities_view(value: &Value, theme: &Theme) -> String {
    let data = &value["data"];
    let items = data["items"].as_array().cloned().unwrap_or_default();
    let summary = &data["summary"];
    let detail = data["mode"] == "detail";
    let title = if detail {
        format!("communities · {}", text(&data["community"]["name"]))
    } else {
        "communities".to_owned()
    };
    let mut out = header(value, &title, theme);
    out.push('\n');
    out.push_str(&facts(
        &[
            (
                "Communities",
                format!(
                    "{} found, {} of at least {} symbols listed",
                    num(&summary["communities_total"]),
                    num(&summary["communities_listed"]),
                    num(&summary["min_size"])
                ),
            ),
            (
                "Clustered",
                format!(
                    "{} of {} graph nodes (modularity {})",
                    num(&summary["symbols_clustered"]),
                    num(&summary["symbols_in_graph"]),
                    summary["modularity"]
                        .as_f64()
                        .map_or(String::new(), |m| format!("{m:.2}"))
                ),
            ),
        ],
        theme,
    ));
    if detail {
        let c = &data["community"];
        out.push_str(&facts(
            &[
                (
                    "Community",
                    format!(
                        "{}  {}",
                        text(&c["name"]),
                        theme.dim(text(&c["community_id"]))
                    ),
                ),
                (
                    "Shape",
                    format!(
                        "{} symbols in {} files, cohesion {:.2}",
                        num(&c["size"]),
                        num(&c["file_count"]),
                        c["cohesion"].as_f64().unwrap_or(0.0)
                    ),
                ),
                ("Most connected", first_names(&c["top_symbols"], 6)),
            ],
            theme,
        ));
        let near = c["neighbours"].as_array().cloned().unwrap_or_default();
        if !near.is_empty() {
            out.push_str(&section("Linked communities", Some(near.len()), theme));
            let mut t = Table::new(&["COMMUNITY", "SYMBOLS", "LINK WEIGHT"])
                .right(1)
                .right(2);
            for n in &near {
                t.row([
                    text(&n["community_id"]).to_owned(),
                    num(&n["size"]),
                    format!("{:.1}", n["link_weight"].as_f64().unwrap_or(0.0)),
                ]);
            }
            out.push_str(&t.render(theme, 2));
        }
        out.push_str(&section(
            "Members",
            Some(num_usize(&data["total_members"])),
            theme,
        ));
        let mut t = Table::new(&["SYMBOL", "KIND", "LOCATION"]).path(2);
        for m in &items {
            t.row([
                text(&m["name"]).to_owned(),
                text(&m["kind"]).to_owned(),
                format!("{}:{}", text(&m["file_path"]), num(&m["line"])),
            ]);
        }
        out.push_str(&capped(&t, num_usize(&data["total_members"]), theme));
        return out;
    }
    out.push_str(&section("Communities", Some(items.len()), theme));
    if items.is_empty() {
        out.push_str(&format!(
            "  {}\n",
            theme.dim("none (lower --min-size, or the index has too few resolved relationships)")
        ));
        return out;
    }
    let mut t = Table::new(&["ID", "NAME", "SYMBOLS", "FILES", "COHESION", "TOP SYMBOLS"])
        .right(2)
        .right(3)
        .right(4);
    for c in &items {
        t.row([
            text(&c["community_id"]).to_owned(),
            text(&c["name"]).to_owned(),
            num(&c["size"]),
            num(&c["file_count"]),
            format!("{:.2}", c["cohesion"].as_f64().unwrap_or(0.0)),
            first_names(&c["top_symbols"], 3),
        ]);
    }
    out.push_str(&t.render(theme, 2));
    out.push_str(&format!(
        "  {}\n",
        theme.dim("Members of one community: kortex communities <ID>.")
    ));
    out
}

fn num_usize(v: &Value) -> usize {
    v.as_u64().unwrap_or(0) as usize
}

fn flows_view(value: &Value, theme: &Theme) -> String {
    let data = &value["data"];
    let items = data["items"].as_array().cloned().unwrap_or_default();
    let summary = &data["summary"];
    let mut out = header(value, "flows", theme);
    out.push('\n');
    out.push_str(&facts(
        &[
            (
                "Flows",
                format!(
                    "{} from {} entry points (routes {}, main {}, exported {})",
                    num(&summary["flows_total"]),
                    num(&summary["entries_considered"]),
                    num(&summary["by_entry_kind"]["route"]),
                    num(&summary["by_entry_kind"]["main"]),
                    num(&summary["by_entry_kind"]["exported"])
                ),
            ),
            (
                "Bounds",
                format!(
                    "depth {}, at most {} steps, at least {} steps",
                    num(&summary["depth"]),
                    num(&summary["max_steps"]),
                    num(&summary["min_steps"])
                ),
            ),
        ],
        theme,
    ));
    out.push_str(&section("Execution flows", Some(items.len()), theme));
    if items.is_empty() {
        out.push_str(&format!(
            "  {}\n",
            theme.dim("none (lower --min-steps, raise --depth, or add --include-tests)")
        ));
        return out;
    }
    let mut t = Table::new(&["ENTRY", "KIND", "STEPS", "DEPTH", "FILES", "COMMUNITIES"])
        .right(2)
        .right(3)
        .right(4)
        .right(5);
    for f in &items {
        t.row([
            text(&f["name"]).to_owned(),
            text(&f["entry_kind"]).to_owned(),
            format!(
                "{}{}",
                num(&f["step_count"]),
                if f["truncated"] == true { "+" } else { "" }
            ),
            num(&f["depth"]),
            num(&f["file_count"]),
            num(&f["community_count"]),
        ]);
    }
    out.push_str(&t.render(theme, 2));
    if items.len() == 1 {
        let f = &items[0];
        out.push_str(&section("Steps", Some(count(&f["steps"])), theme));
        let mut t = Table::new(&["DEPTH", "SYMBOL", "LOCATION", "VIA"])
            .right(0)
            .path(2);
        for s in f["steps"].as_array().into_iter().flatten() {
            t.row([
                num(&s["depth"]),
                format!(
                    "{}{}",
                    "  ".repeat(s["depth"].as_u64().unwrap_or(0).min(8) as usize),
                    text(&s["name"])
                ),
                format!("{}:{}", text(&s["file_path"]), num(&s["line"])),
                match s["resolution"].as_str() {
                    Some(r) => format!("{r} ({:.2})", s["confidence"].as_f64().unwrap_or(0.0)),
                    None => "entry".to_owned(),
                },
            ]);
        }
        out.push_str(&t.render(theme, 2));
        let communities: Vec<&str> = f["communities"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| text(&c["name"]))
            .collect();
        if !communities.is_empty() {
            out.push_str(&format!(
                "  {} {}\n",
                theme.dim("Crosses:"),
                communities.join("; ")
            ));
        }
        if f["partial"] == true {
            out.push_str(&format!(
                "  {}\n",
                theme.dim(&format!(
                    "{} calls from these steps are unresolved and not followed.",
                    num(&f["unresolved_calls"])
                ))
            ));
        }
    } else {
        out.push_str(&format!(
            "  {}\n",
            theme.dim("Steps of one flow: kortex flows --entry <symbol>. \"+\" marks a flow cut at its bounds.")
        ));
    }
    out
}

fn docs_view(value: &Value, theme: &Theme) -> String {
    let data = &value["data"];
    if data["mode"] == "symbol" {
        let b = Brief::of(&data["symbol"]);
        let mut out = header(value, &format!("docs · {}", b.name), theme);
        out.push('\n');
        out.push_str(&facts(
            &[
                ("Symbol", format!("{}  {}", b.name, theme.dim(&b.location))),
                (
                    "Doc comment",
                    if data["has_doc_comment"] == true {
                        "yes".into()
                    } else {
                        "no".into()
                    },
                ),
                (
                    "Described by documents",
                    if data["documented_by_documents"] == true {
                        "yes".into()
                    } else {
                        "no".into()
                    },
                ),
            ],
            theme,
        ));
        let items = data["items"].as_array().cloned().unwrap_or_default();
        out.push_str(&section(
            "Documents and requirements",
            Some(items.len()),
            theme,
        ));
        if items.is_empty() {
            out.push_str(&format!("  {}\n", theme.dim("none")));
        } else {
            let mut t = Table::new(&["RELATIONSHIP", "RESOLUTION", "EVIDENCE"]);
            for i in &items {
                t.row([
                    text(&i["relationship"]).to_owned(),
                    text(&i["resolution"]).to_owned(),
                    text(&i["evidence"]).to_owned(),
                ]);
            }
            out.push_str(&t.render(theme, 2));
        }
        return out;
    }
    let mut out = header(value, "docs", theme);
    out.push('\n');
    out.push_str(&facts(
        &[
            ("Documents", num(&data["totals"]["documents"])),
            ("Sections", num(&data["totals"]["sections"])),
            ("Requirements", num(&data["totals"]["requirements"])),
        ],
        theme,
    ));
    let items = data["items"].as_array().cloned().unwrap_or_default();
    out.push_str(&section("Indexed documents", Some(items.len()), theme));
    let mut t = Table::new(&["DOCUMENT", "SECTIONS", "REQS", "RESOLVED", "UNRESOLVED"])
        .path(0)
        .right(1)
        .right(2)
        .right(3)
        .right(4);
    for d in &items {
        t.row([
            text(&d["path"]).to_owned(),
            num(&d["sections"]),
            num(&d["requirements"]),
            num(&d["resolved"]),
            num(&d["unresolved"]),
        ]);
    }
    out.push_str(&t.render(theme, 2));
    out
}

fn drift_view(value: &Value, theme: &Theme) -> String {
    let data = &value["data"];
    let s = &data["summary"];
    let mut out = header(value, "drift", theme);
    out.push('\n');
    out.push_str(&facts(
        &[
            ("Findings", num(&s["findings_total"])),
            ("Documents", num(&s["documents"])),
            ("Requirements", num(&s["requirements"])),
            (
                "Public symbols",
                format!(
                    "{}  ({} described by documents, {} with doc comments)",
                    num(&s["public_symbols"]),
                    num(&s["documented_by_documents"]),
                    num(&s["with_doc_comment"])
                ),
            ),
        ],
        theme,
    ));
    // The same finding is often reported several times (one link used in many places): group it.
    let mut groups: Vec<(String, String, String, String, bool, usize)> = vec![];
    for f in data["items"].as_array().into_iter().flatten() {
        let key = (
            text(&f["severity"]).to_owned(),
            format!(
                "{}{}",
                text(&f["kind"]),
                if f["heuristic"] == true {
                    " (heuristic)"
                } else {
                    ""
                }
            ),
            format!(
                "{}:{}",
                text(&f["subject"]["path"]),
                num(&f["subject"]["line"])
            ),
            text(&f["message"]).to_owned(),
        );
        if let Some(g) = groups
            .iter_mut()
            .find(|g| (&g.0, &g.1, &g.2, &g.3) == (&key.0, &key.1, &key.2, &key.3))
        {
            g.5 += 1;
        } else {
            groups.push((key.0, key.1, key.2, key.3, f["heuristic"] == true, 1));
        }
    }
    let rank = |s: &str| match s {
        "error" => 0,
        "warning" => 1,
        _ => 2,
    };
    groups.sort_by_key(|g| rank(&g.0));
    let shown: usize = groups.iter().map(|g| g.5).sum();
    out.push_str(&section(
        &format!("Findings on this page: {shown}, {} distinct", groups.len()),
        None,
        theme,
    ));
    let mut t = Table::new(&["SEVERITY", "KIND", "LOCATION", "FINDING", "×"])
        .path(2)
        .right(4);
    for g in &groups {
        let sev = match g.0.as_str() {
            "error" => theme.red(&g.0),
            "warning" => theme.yellow(&g.0),
            _ => theme.dim(&g.0),
        };
        // Colour codes must not count towards the column width, so paint after measuring is not possible here;
        // keep the plain word in the cell on non-colour output.
        t.row([
            if theme.color { sev } else { g.0.clone() },
            g.1.clone(),
            g.2.clone(),
            g.3.clone(),
            if g.5 > 1 {
                g.5.to_string()
            } else {
                String::new()
            },
        ]);
    }
    out.push_str(&t.render(theme, 2));
    out
}

fn check_view(value: &Value, names: &Names, theme: &Theme) -> String {
    let data = &value["data"];
    let mut out = header(value, "check", theme);
    out.push('\n');
    let verdict = if data["passed"] == true {
        theme.green("passed")
    } else if data["exit_code"] == 10 {
        theme.red("violations found")
    } else {
        theme.yellow("not proven (incomplete evidence)")
    };
    out.push_str(&facts(
        &[
            ("Result", verdict),
            ("Rules evaluated", num(&data["rules_evaluated"])),
            ("Violations", num(&json_len(&data["violations"]))),
            ("Uncertain edges", num(&json_len(&data["uncertain"]))),
            ("Complete", data["complete"].to_string()),
        ],
        theme,
    ));
    let evaluated = data["evaluated"].as_array().cloned().unwrap_or_default();
    if !evaluated.is_empty() {
        out.push_str(&section("Rules", Some(evaluated.len()), theme));
        let mut t = Table::new(&["RULE", "SOURCES", "EDGES", "COMPLETE"])
            .right(1)
            .right(2);
        for r in &evaluated {
            t.row([
                text(&r["rule_id"]).to_owned(),
                num(&r["sources_examined"]),
                num(&r["edges_examined"]),
                if r["complete"] == true {
                    "yes".into()
                } else {
                    "no".into()
                },
            ]);
        }
        out.push_str(&t.render(theme, 2));
    }
    let violations = data["violations"].as_array().cloned().unwrap_or_default();
    if !violations.is_empty() {
        out.push_str(&section("Violations", Some(violations.len()), theme));
        let mut t = Table::new(&["RULE", "SOURCE", "TARGET", "PATH LENGTH", "CONFIDENCE"])
            .right(3)
            .right(4);
        for v in violations.iter().take(ROW_CAP) {
            t.row([
                text(&v["rule_id"]).to_owned(),
                names.name(text(&v["source_id"])),
                names.name(text(&v["target_id"])),
                count(&v["edge_path"]).to_string(),
                format!("{:.2}", v["confidence"].as_f64().unwrap_or(0.0)),
            ]);
        }
        out.push_str(&capped(&t, violations.len(), theme));
        // Import cycles: name every file in each cycle, since the table above shows only its ends.
        let cycles: Vec<&Value> = violations
            .iter()
            .filter(|v| v["files"].is_array())
            .collect();
        if !cycles.is_empty() {
            out.push_str(&section(
                "Files in each import cycle",
                Some(cycles.len()),
                theme,
            ));
            let mut t = Table::new(&["#", "FILES", "SIZE"]).right(0).right(2);
            for (i, v) in cycles.iter().enumerate().take(ROW_CAP) {
                let files = v["files"]
                    .as_array()
                    .map(|f| {
                        f.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let size = v["cycle_size"].as_u64().unwrap_or(0);
                let more = if size as usize > v["files"].as_array().map_or(0, Vec::len) {
                    ", ..."
                } else {
                    ""
                };
                t.row([
                    (i + 1).to_string(),
                    format!("{files}{more}"),
                    size.to_string(),
                ]);
            }
            out.push_str(&t.render(theme, 2));
        }
    }
    let uncertain = data["uncertain"].as_array().cloned().unwrap_or_default();
    if !uncertain.is_empty() {
        out.push_str(&section("Uncertain edges", Some(uncertain.len()), theme));
        let mut t = Table::new(&["RULE", "RESOLUTION", "EVIDENCE"]);
        for u in uncertain.iter().take(ROW_CAP) {
            t.row([
                text(&u["rule_id"]).to_owned(),
                text(&u["resolution"]).to_owned(),
                text(&u["evidence"]).to_owned(),
            ]);
        }
        out.push_str(&capped(&t, uncertain.len(), theme));
    }
    out
}

fn repos_view(value: &Value, theme: &Theme) -> String {
    let items = value["data"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut out = format!(
        "\n  {}  {}\n",
        theme.bold("Kortex"),
        theme.cyan("repositories")
    );
    out.push_str(&section("Registered projects", Some(items.len()), theme));
    if items.is_empty() {
        out.push_str(&format!(
            "  {}\n",
            theme.dim("none yet: run `kortex index` in a project")
        ));
    } else {
        let mut t = Table::new(&["REPO", "PROJECT", "INDEX", "GENERATION"]).path(1);
        for r in &items {
            let state = match text(&r["index_status"]) {
                "fresh" => theme.green("fresh"),
                "stale" => theme.yellow("stale"),
                other => theme.dim(other),
            };
            t.row([
                short(text(&r["repo_id"])),
                text(&r["root"]).to_owned(),
                if theme.color {
                    state
                } else {
                    text(&r["index_status"]).to_owned()
                },
                short(text(&r["generation_id"])),
            ]);
        }
        out.push_str(&t.render(theme, 2));
    }
    if let Some(cursor) = value["page"]["next_cursor"].as_str() {
        out.push_str(&format!(
            "  {} {}\n",
            theme.dim("More: repeat with"),
            theme.bold(&format!("--cursor {cursor}"))
        ));
    }
    out
}

fn files_view(value: &Value, theme: &Theme) -> String {
    let items = value["data"]["items"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut out = header(value, "files", theme);
    out.push_str(&section("Indexed files", Some(items.len()), theme));
    let mut t = Table::new(&["PATH", "LANGUAGE", "SIZE"]).path(0).right(2);
    for f in &items {
        t.row([
            text(&f["path"]).to_owned(),
            text(&f["language"]).to_owned(),
            format!("{} B", num(&f["size_bytes"])),
        ]);
    }
    out.push_str(&t.render(theme, 2));
    out
}

/// An error for people: what happened, and what to try. (`--json` keeps the structured error.)
pub(crate) fn error_text(code: &str, message: &str) -> String {
    let color = std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    let paint = |c: &str, s: &str| {
        if color {
            format!("\x1b[{c}m{s}\x1b[0m")
        } else {
            s.to_owned()
        }
    };
    let hint = match code {
        "INDEX_NOT_FOUND" => Some("Build one with `kortex index .` in the project folder."),
        "REPO_NOT_FOUND" => Some("See `kortex repos list` for the registered projects."),
        "AMBIGUOUS_SYMBOL" => Some(
            "Be more specific: use path:name (for example src/auth.py:require_auth) or the symbol id.",
        ),
        "SYMBOL_NOT_FOUND" | "NOT_FOUND" => {
            Some("Search first: `kortex query <words>` lists matching symbols.")
        }
        "TIMEOUT" | "QUERY_TIMEOUT" => Some("Raise the limit with --timeout-ms (up to 600000)."),
        "STALE_INDEX" => Some("The files changed since indexing: run `kortex index`."),
        "RESPONSE_BUDGET" => Some("Ask for less with --limit, or raise --max-response-bytes."),
        "INVALID_CURSOR" => Some("Use the --cursor value printed by the same command and options."),
        "CONFIRMATION_REQUIRED" => Some("Add --yes to confirm."),
        "PATH_REFUSED" => Some(
            "Kortex keeps its index private: check the folder permissions (chmod -R go-rwx .kortex).",
        ),
        _ => None,
    };
    let mut out = format!(
        "{} {}  {}",
        paint("1;31", "error:"),
        paint("1", code),
        message
    );
    if let Some(hint) = hint {
        out.push_str(&format!("\n{} {hint}", paint("36", "hint: ")));
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Commands without an analysis envelope
// ---------------------------------------------------------------------------------------------

/// Human view for commands that do not return an analysis envelope. `None` falls back to JSON.
pub(crate) fn render_view(kind: &str, value: &Value, theme: &Theme) -> Option<String> {
    let title = |t: &str| format!("\n  {}  {}\n", theme.bold("Kortex"), theme.cyan(t));
    match kind {
        "version" => {
            let mut out = title(&format!("version {}", text(&value["version"])));
            out.push('\n');
            out.push_str(&facts(
                &[
                    ("Version", text(&value["version"]).to_owned()),
                    ("Index format", num(&value["index_format_version"])),
                    ("Release status", text(&value["release_status"]).to_owned()),
                    ("Embedded model", text(&value["embedded_model"]).to_owned()),
                ],
                theme,
            ));
            Some(out)
        }
        "removed" => {
            let mut out = title("repository removed");
            out.push('\n');
            out.push_str(&facts(
                &[
                    ("Repository", short(text(&value["removed"]))),
                    (
                        "Index files",
                        if value["index_deleted"] == true {
                            "deleted".into()
                        } else {
                            "kept on disk".into()
                        },
                    ),
                ],
                theme,
            ));
            Some(out)
        }
        "config_validate" => Some(format!(
            "{}\n  {} Configuration is valid.\n",
            title("config validate"),
            theme.green("✓")
        )),
        "config_path" => {
            let mut out = title("config paths");
            out.push('\n');
            let mut t = Table::new(&["SCOPE", "PATH", "EXISTS"]).path(1);
            for (scope, key) in [
                ("repository", "repository"),
                ("user", "user"),
                ("registry", "registry"),
            ] {
                let p = text(&value[key]);
                t.row([
                    scope.to_owned(),
                    p.to_owned(),
                    if std::path::Path::new(p).exists() {
                        "yes".into()
                    } else {
                        "no".into()
                    },
                ]);
            }
            out.push_str(&t.render(theme, 2));
            Some(out)
        }
        "config_show" => {
            let mut out = title("effective configuration");
            let mut t = Table::new(&["SECTION", "SETTING", "VALUE"]);
            if let Some(sections) = value.as_object() {
                for (section, body) in sections {
                    if let Some(obj) = body.as_object() {
                        for (k, v) in obj {
                            let shown = match v {
                                Value::String(s) => s.clone(),
                                Value::Array(a) if a.is_empty() => "[]".into(),
                                other => other.to_string(),
                            };
                            t.row([section.clone(), k.clone(), shown]);
                        }
                    } else if section != "origin" {
                        t.row([String::new(), section.clone(), body.to_string()]);
                    }
                }
            }
            out.push('\n');
            out.push_str(&t.render(theme, 2));
            Some(out)
        }
        "init" => {
            let mut out = title("initialised");
            out.push('\n');
            let index = &value["index"];
            out.push_str(&facts(
                &[
                    (
                        "Configuration",
                        format!(
                            "{}  {}",
                            text(&value["config_status"]),
                            theme.dim(text(&value["config_path"]))
                        ),
                    ),
                    (
                        "Agent instructions",
                        format!(
                            "{}  {}",
                            text(&value["agents_status"]),
                            theme.dim(text(&value["agents_path"]))
                        ),
                    ),
                    (
                        "Index",
                        format!(
                            "{}  ({} files, {} symbols)",
                            text(&index["status"]),
                            num(&index["files"]),
                            num(&index["symbols"])
                        ),
                    ),
                ],
                theme,
            ));
            out.push_str(&format!("\n  {}\n", theme.dim(text(&value["note"]))));
            Some(out)
        }
        "doctor" => {
            let status = &value["data"];
            let mut out = header(value, "doctor", theme);
            out.push('\n');
            let doctor = &value["doctor"];
            let mut t = Table::new(&["CHECK", "RESULT", "DETAIL"]);
            let integrity = text(&status["integrity"]);
            let ok = integrity == "ok";
            let mark = |good: bool| {
                if good {
                    theme.green("✓ ok")
                } else {
                    theme.yellow("! check")
                }
            };
            let plain = |good: bool| {
                if theme.color {
                    mark(good)
                } else if good {
                    "ok".to_owned()
                } else {
                    "check".to_owned()
                }
            };
            t.row([
                "Index integrity".to_owned(),
                plain(ok),
                integrity.to_owned(),
            ]);
            t.row([
                "Freshness".to_owned(),
                plain(value["index_status"] == "fresh"),
                text(&value["index_status"]).to_owned(),
            ]);
            t.row([
                "Index file".to_owned(),
                plain(true),
                format!(
                    "{} · {}",
                    human_bytes(doctor["size_bytes"].as_u64().unwrap_or(0)),
                    text(&doctor["path"])
                ),
            ]);
            let free = doctor["reclaimable_bytes"].as_u64().unwrap_or(0);
            t.row([
                "Free space inside".to_owned(),
                plain(free < 256 << 20),
                if free < 256 << 20 {
                    format!("{} (fine)", human_bytes(free))
                } else {
                    format!(
                        "{} reclaimable: run `kortex index --compact`",
                        human_bytes(free)
                    )
                },
            ]);
            t.row([
                "Search by meaning".to_owned(),
                plain(
                    doctor["meaning_missing"].as_u64().unwrap_or(0) == 0
                        && doctor["meaning_vectors"].as_u64().unwrap_or(0) > 0,
                ),
                format!(
                    "{} vectors for {} cards",
                    num(&doctor["meaning_vectors"]),
                    num(&doctor["meaning_cards"])
                ),
            ]);
            let skipped = status["skipped_files"].as_u64().unwrap_or(0);
            t.row([
                "Coverage".to_owned(),
                plain(skipped == 0),
                if skipped == 0 {
                    "every discovered file indexed".into()
                } else {
                    format!(
                        "{} files skipped by the resource budget",
                        group_digits(skipped)
                    )
                },
            ]);
            t.row([
                "Registry".to_owned(),
                plain(true),
                text(&doctor["registry"]).to_owned(),
            ]);
            out.push_str(&t.render(theme, 2));
            if value["repair"].is_object() {
                out.push_str(&format!(
                    "\n  {} {}\n",
                    theme.bold("Repair:"),
                    value["repair"]
                ));
            }
            out.push('\n');
            out.push_str(&status_facts(status, theme));
            Some(out)
        }
        _ => None,
    }
}
fn human_bytes(b: u64) -> String {
    let f = b as f64;
    if f >= 1073741824.0 {
        format!("{:.1} GB", f / 1073741824.0)
    } else if f >= 1048576.0 {
        format!("{:.0} MB", f / 1048576.0)
    } else {
        format!("{:.0} KB", f / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tables_align_columns_and_shorten_to_the_width() {
        let mut t = Table::new(&["NAME", "WHERE"]).path(1);
        t.row([
            "a",
            "src/very/long/directory/structure/that/keeps/going/file.rs:10",
        ]);
        t.row(["bb", "x.rs:1"]);
        let theme = Theme {
            color: false,
            width: 40,
        };
        let out = t.render(&theme, 2);
        for line in out.lines() {
            assert!(line.chars().count() <= 40, "{line:?}");
        }
        assert!(
            out.contains("…") && out.contains("file.rs:10"),
            "paths keep their tail: {out}"
        );
        assert!(out.lines().nth(1).unwrap().contains("──"));
    }

    #[test]
    fn right_aligned_numbers_line_up() {
        let mut t = Table::new(&["K", "N"]).right(1);
        t.row(["a", "5"]);
        t.row(["b", "12,000"]);
        let out = t.render(&Theme::plain(), 0);
        let ends: Vec<usize> = out.lines().map(|l| l.chars().count()).collect();
        assert!(
            ends.windows(2).all(|w| w[0] == w[1]) || ends[2] == ends[3],
            "{out}"
        );
    }

    fn envelope(data: Value) -> Value {
        json!({"repo_id":"abcdef0123456789","generation_id":"0123456789abcdef","index_status":"fresh","partial":true,"truncated":true,"page":{"next_cursor":"opaque"},"warnings":["stale"],"data":data})
    }

    #[test]
    fn human_query_keeps_evidence_and_truncation() {
        let v = envelope(
            json!({"operation":"query","items":[{"score":3.0,"symbol":{"kind":"function","qualified_name":"a::b","file_path":"a.rs","span":{"start_line":42}}}]}),
        );
        let s = summary(&v).unwrap();
        for expected in [
            "a::b",
            "a.rs:42",
            "KIND",
            "SYMBOL",
            "Truncated",
            "--cursor opaque",
            "Partial",
            "note: stale",
        ] {
            assert!(s.contains(expected), "missing {expected}: {s}");
        }
        assert!(!s.contains("\x1b["), "no colour when not a terminal");
    }

    #[test]
    fn drift_groups_repeated_findings() {
        let finding = json!({"severity":"warning","kind":"broken_link","message":"link target is not an indexed file","subject":{"path":"a.md","line":3}});
        let v = envelope(
            json!({"operation":"drift","summary":{"findings_total":3,"documents":1,"requirements":0,"public_symbols":0,"documented_by_documents":0,"with_doc_comment":0},"items":[finding,finding,finding]}),
        );
        let s = summary(&v).unwrap();
        assert_eq!(s.matches("broken_link").count(), 1, "{s}");
        assert!(s.contains("a.md:3") && s.contains(" 3"), "{s}");
    }

    #[test]
    fn context_shows_names_not_hashes() {
        let mut names = Names::default();
        names.0.insert(
            "c1".into(),
            Brief {
                name: "login".into(),
                kind: "function".into(),
                location: "src/app.py:12".into(),
            },
        );
        let v = envelope(
            json!({"operation":"context","symbol":{"kind":"function","qualified_name":"require_auth","file_path":"src/auth.py","span":{"start_line":3},"signature":"def require_auth(name):"},"owner":{"kind":"file"},
            "callers":[{"source_id":"c1","target_id":"t","kind":"CALLS","resolution":"exact","evidence":"src/app.py:13: require_auth"}],"callees":[],"references":[],"types":[],"tests":[],"documentation":[]}),
        );
        let s = render(&v, &names, &Theme::plain()).unwrap();
        for expected in [
            "Callers",
            "login",
            "src/app.py:12",
            "src/app.py:13",
            "exact",
            "CALLERS",
            "require_auth",
        ] {
            assert!(s.contains(expected), "missing {expected}: {s}");
        }
    }

    #[test]
    fn unknown_operations_fall_back_to_json() {
        assert!(summary(&json!({"data":{"operation":"mystery"}})).is_none());
    }
}
