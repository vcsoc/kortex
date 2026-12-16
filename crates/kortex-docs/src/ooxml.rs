//! DOCX / PPTX / XLSX readers.

use crate::limits::Limits;
use crate::text::{Flow, Kind, PKind, clean_inline};
use crate::xml::{Ev, Zip, attr, dir_of, resolve, walk};
use kortex_core::Result;
use std::collections::BTreeMap;

fn heading_level(style: &str) -> Option<u8> {
    let s: String = style
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if s == "title" {
        return Some(1);
    }
    let n: u32 = s.strip_prefix("heading")?.parse().ok()?;
    (1..=9).contains(&n).then(|| n.min(6) as u8)
}

fn hyperlink_rels(zip: &mut Zip<'_>, name: &str) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    if let Some(bytes) = zip.read(name)? {
        walk(&bytes, |ev| {
            if let Ev::Start(n, a) = ev
                && n == "Relationship"
                && attr(&a, "Type").is_some_and(|t| t.ends_with("/hyperlink"))
                && let (Some(id), Some(target)) = (attr(&a, "Id"), attr(&a, "Target"))
            {
                map.insert(id.to_string(), target.to_string());
            }
            true
        })?;
    }
    Ok(map)
}

pub(crate) fn docx(bytes: &[u8], limits: &Limits) -> Result<(String, bool)> {
    let mut zip = Zip::open(bytes, limits)?;
    let doc = zip.require("word/document.xml")?;
    let rels = hyperlink_rels(&mut zip, "word/_rels/document.xml.rels")?;
    let mut flow = Flow::new(limits);
    let mut in_t = false;
    let mut in_numpr = false;
    walk(&doc, |ev| {
        match ev {
            Ev::Start(name, a) => match name.as_str() {
                "p" => flow.begin(PKind::Plain),
                "pStyle" => {
                    if let Some(l) = attr(&a, "w:val").and_then(heading_level) {
                        flow.set_kind(PKind::Heading(l));
                    }
                }
                "numPr" => in_numpr = true,
                "numId" => {
                    if in_numpr
                        && attr(&a, "w:val") != Some("0")
                        && flow.kind() == Some(PKind::Plain)
                    {
                        flow.set_kind(PKind::Item);
                    }
                }
                "t" => in_t = true,
                "tab" | "br" | "cr" => flow.text(" "),
                "noBreakHyphen" => flow.text("-"),
                "tbl" => {}
                "tr" => flow.begin_row(),
                "tc" => flow.begin_cell(),
                "hyperlink" => {
                    let href = attr(&a, "r:id")
                        .and_then(|id| rels.get(id).cloned())
                        .or_else(|| attr(&a, "w:anchor").map(|x| format!("#{x}")));
                    if let Some(h) = href {
                        flow.link_start(&h);
                    }
                }
                _ => {}
            },
            Ev::End(name) => match name.as_str() {
                "p" => flow.end(),
                "t" => in_t = false,
                "numPr" => in_numpr = false,
                "tr" => flow.end_row(),
                "tc" => flow.end_cell(1),
                "hyperlink" => flow.link_end(),
                _ => {}
            },
            Ev::Text(t) => {
                if in_t {
                    flow.text(&t);
                }
            }
        }
        !flow.w.full()
    })?;
    Ok(flow.finish())
}

fn trailing_number(name: &str) -> u64 {
    let stem = name.strip_suffix(".xml").unwrap_or(name);
    let digits: String = stem
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect();
    digits
        .chars()
        .rev()
        .collect::<String>()
        .parse()
        .unwrap_or(0)
}

pub(crate) fn pptx(bytes: &[u8], limits: &Limits) -> Result<(String, bool)> {
    let mut zip = Zip::open(bytes, limits)?;
    let mut slides: Vec<String> = zip
        .names()
        .into_iter()
        .filter(|n| {
            n.starts_with("ppt/slides/slide") && n.ends_with(".xml") && !n[16..].contains('/')
        })
        .collect();
    if slides.is_empty() {
        return Err(crate::xml::format_err("no slides found in presentation"));
    }
    slides.sort_by(|a, b| {
        trailing_number(a)
            .cmp(&trailing_number(b))
            .then_with(|| a.cmp(b))
    });
    let mut flow = Flow::new(limits);
    for (idx, name) in slides.iter().enumerate() {
        if flow.w.full() {
            break;
        }
        let data = zip.require(name)?;
        flow.w.heading(2, &format!("Slide {}", idx + 1));
        let mut title = false;
        let mut in_t = false;
        walk(&data, |ev| {
            match ev {
                Ev::Start(n, a) => match n.as_str() {
                    "sp" => title = false,
                    "ph" => {
                        if matches!(attr(&a, "type"), Some("title" | "ctrTitle")) {
                            title = true;
                        }
                    }
                    "p" => flow.begin(if title {
                        PKind::Heading(3)
                    } else {
                        PKind::Plain
                    }),
                    "t" => in_t = true,
                    "br" => flow.text(" "),
                    "tr" => flow.begin_row(),
                    "tc" => flow.begin_cell(),
                    _ => {}
                },
                Ev::End(n) => match n.as_str() {
                    "p" => flow.end(),
                    "t" => in_t = false,
                    "sp" => title = false,
                    "tr" => flow.end_row(),
                    "tc" => flow.end_cell(1),
                    _ => {}
                },
                Ev::Text(t) => {
                    if in_t {
                        flow.text(&t);
                    }
                }
            }
            !flow.w.full()
        })?;
        flow.end_all();
    }
    Ok(flow.finish())
}

const MAX_SHEET_ROWS: usize = 10_000;
const MAX_SHEET_COLS: usize = 256;

fn shared_strings(zip: &mut Zip<'_>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let Some(data) = zip.read("xl/sharedStrings.xml")? else {
        return Ok(out);
    };
    let mut cur = String::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut phonetic = 0usize;
    walk(&data, |ev| {
        match ev {
            Ev::Start(n, _) => match n.as_str() {
                "si" => {
                    in_si = true;
                    cur.clear();
                }
                "rPh" => phonetic += 1,
                "t" => in_t = true,
                _ => {}
            },
            Ev::End(n) => match n.as_str() {
                "si" => {
                    in_si = false;
                    out.push(clean_inline(&cur));
                }
                "rPh" => phonetic = phonetic.saturating_sub(1),
                "t" => in_t = false,
                _ => {}
            },
            Ev::Text(t) => {
                if in_si && in_t && phonetic == 0 {
                    cur.push_str(&t);
                }
            }
        }
        out.len() < 1_000_000
    })?;
    Ok(out)
}

fn col_index(cell_ref: &str) -> Option<usize> {
    let mut n = 0usize;
    let mut seen = false;
    for c in cell_ref.chars().take_while(char::is_ascii_alphabetic) {
        seen = true;
        n = n
            .saturating_mul(26)
            .saturating_add((c.to_ascii_uppercase() as u8 - b'A') as usize + 1);
        if n > 100_000 {
            return None;
        }
    }
    seen.then(|| n - 1)
}

pub(crate) fn xlsx(bytes: &[u8], limits: &Limits) -> Result<(String, bool)> {
    let mut zip = Zip::open(bytes, limits)?;
    // (display name, part path)
    let mut sheets: Vec<(String, String)> = Vec::new();
    if let Some(wb) = zip.read("xl/workbook.xml")? {
        let mut rels: BTreeMap<String, String> = BTreeMap::new();
        if let Some(r) = zip.read("xl/_rels/workbook.xml.rels")? {
            walk(&r, |ev| {
                if let Ev::Start(n, a) = ev
                    && n == "Relationship"
                    && let (Some(id), Some(t)) = (attr(&a, "Id"), attr(&a, "Target"))
                {
                    rels.insert(id.to_string(), resolve("xl", t));
                }
                true
            })?;
        }
        walk(&wb, |ev| {
            if let Ev::Start(n, a) = ev
                && n == "sheet"
                && let Some(target) = attr(&a, "r:id").and_then(|id| rels.get(id))
            {
                sheets.push((attr(&a, "name").unwrap_or("").to_string(), target.clone()));
            }
            sheets.len() < 1024
        })?;
    }
    if sheets.is_empty() {
        let mut names: Vec<String> = zip
            .names()
            .into_iter()
            .filter(|n| n.starts_with("xl/worksheets/sheet") && n.ends_with(".xml"))
            .collect();
        names.sort_by(|a, b| {
            trailing_number(a)
                .cmp(&trailing_number(b))
                .then_with(|| a.cmp(b))
        });
        for n in names {
            let label = format!("{}", trailing_number(&n));
            sheets.push((label, n));
        }
    }
    if sheets.is_empty() {
        return Err(crate::xml::format_err("no worksheets found"));
    }
    let shared = shared_strings(&mut zip)?;
    let mut flow = Flow::new(limits);
    for (name, part) in &sheets {
        if flow.w.full() {
            break;
        }
        let Some(data) = zip.read(part)? else {
            continue;
        };
        flow.w.heading(2, &format!("Sheet {name}"));
        let mut cells: Vec<String> = Vec::new();
        let mut rows = 0usize;
        let (mut in_c, mut in_v, mut in_is, mut in_t) = (false, false, false, false);
        let mut col = 0usize;
        let mut kind = String::new();
        let mut val = String::new();
        walk(&data, |ev| {
            match ev {
                Ev::Start(n, a) => match n.as_str() {
                    "row" => {
                        cells.clear();
                        rows += 1;
                    }
                    "c" => {
                        in_c = true;
                        val.clear();
                        kind = attr(&a, "t").unwrap_or("n").to_string();
                        col = attr(&a, "r").and_then(col_index).unwrap_or(cells.len());
                    }
                    "v" => in_v = true,
                    "is" => in_is = true,
                    "t" => in_t = true,
                    _ => {}
                },
                Ev::End(n) => match n.as_str() {
                    "v" => in_v = false,
                    "is" => in_is = false,
                    "t" => in_t = false,
                    "c" => {
                        in_c = false;
                        let text = match kind.as_str() {
                            "s" => val
                                .trim()
                                .parse::<usize>()
                                .ok()
                                .and_then(|i| shared.get(i).cloned())
                                .unwrap_or_default(),
                            "b" => match val.trim() {
                                "1" => "TRUE".to_string(),
                                "0" => "FALSE".to_string(),
                                _ => String::new(),
                            },
                            _ => clean_inline(&val),
                        };
                        if col < MAX_SHEET_COLS {
                            if cells.len() <= col {
                                cells.resize(col + 1, String::new());
                            }
                            cells[col] = text;
                        }
                    }
                    "row" => {
                        while cells.last().is_some_and(String::is_empty) {
                            cells.pop();
                        }
                        if !cells.is_empty() {
                            let line = cells.join(" | ");
                            flow.w.push(Kind::Row, &line);
                        }
                    }
                    _ => {}
                },
                Ev::Text(t) => {
                    if in_c && (in_v || (in_is && in_t)) {
                        val.push_str(&t);
                    }
                }
            }
            rows <= MAX_SHEET_ROWS && !flow.w.full()
        })?;
    }
    Ok(flow.finish())
}

pub(crate) fn epub(bytes: &[u8], limits: &Limits) -> Result<(String, bool)> {
    let mut zip = Zip::open(bytes, limits)?;
    let mut opf_path = None;
    if let Some(c) = zip.read("META-INF/container.xml")? {
        walk(&c, |ev| {
            if let Ev::Start(n, a) = ev
                && n == "rootfile"
                && let Some(p) = attr(&a, "full-path")
            {
                opf_path = Some(resolve("", p));
                return false;
            }
            true
        })?;
    }
    let mut docs: Vec<String> = Vec::new();
    if let Some(opf) = opf_path
        && let Some(data) = zip.read(&opf)?
    {
        let base = dir_of(&opf).to_string();
        let mut manifest: BTreeMap<String, (String, String)> = BTreeMap::new();
        let mut spine: Vec<String> = Vec::new();
        walk(&data, |ev| {
            if let Ev::Start(n, a) = ev {
                match n.as_str() {
                    "item" => {
                        if let (Some(id), Some(href)) = (attr(&a, "id"), attr(&a, "href")) {
                            manifest.insert(
                                id.to_string(),
                                (
                                    resolve(&base, href),
                                    attr(&a, "media-type").unwrap_or("").to_string(),
                                ),
                            );
                        }
                    }
                    "itemref" => {
                        if let Some(id) = attr(&a, "idref") {
                            spine.push(id.to_string());
                        }
                    }
                    _ => {}
                }
            }
            spine.len() < 100_000
        })?;
        for id in spine {
            if let Some((path, mt)) = manifest.get(&id)
                && (mt.contains("html") || mt.is_empty())
                && !docs.contains(path)
            {
                docs.push(path.clone());
            }
        }
    }
    if docs.is_empty() {
        docs = zip
            .names()
            .into_iter()
            .filter(|n| {
                let l = n.to_ascii_lowercase();
                !l.starts_with("meta-inf/")
                    && (l.ends_with(".xhtml") || l.ends_with(".html") || l.ends_with(".htm"))
            })
            .collect();
    }
    if docs.is_empty() {
        return Err(crate::xml::format_err("no content documents found in EPUB"));
    }
    let mut flow = Flow::new(limits);
    for d in docs {
        if flow.w.full() {
            break;
        }
        if let Some(data) = zip.read(&d)? {
            crate::html::convert(&data, &mut flow);
        }
    }
    Ok(flow.finish())
}
