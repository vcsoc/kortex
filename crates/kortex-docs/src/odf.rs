//! OpenDocument text / presentation / spreadsheet reader (content.xml).

use crate::limits::Limits;
use crate::text::{Flow, PKind};
use crate::xml::{Ev, Zip, attr, walk};
use kortex_core::Result;

const SKIP: &[&str] = &[
    "automatic-styles",
    "styles",
    "font-face-decls",
    "scripts",
    "master-styles",
    "annotation",
    "note",
    "tracked-changes",
    "forms",
    "binary-data",
    "notes",
];

pub(crate) fn odf(bytes: &[u8], limits: &Limits) -> Result<(String, bool)> {
    let mut zip = Zip::open(bytes, limits)?;
    let content = zip.require("content.xml")?;
    let mut flow = Flow::new(limits);
    let mut depth = 0usize;
    let mut skip: Option<usize> = None;
    let mut list_depth = 0usize;
    let mut table_depth = 0usize;
    let mut in_sheet_doc = false;
    let mut slide = 0usize;
    let mut title_frame = false;
    let mut repeats: Vec<usize> = Vec::new();
    walk(&content, |ev| {
        match ev {
            Ev::Start(name, a) => {
                depth += 1;
                if skip.is_some() {
                    return true;
                }
                if SKIP.contains(&name.as_str()) {
                    skip = Some(depth - 1);
                    return true;
                }
                match name.as_str() {
                    "spreadsheet" => in_sheet_doc = true,
                    "h" => {
                        let l = attr(&a, "text:outline-level")
                            .and_then(|v| v.parse::<u8>().ok())
                            .unwrap_or(1)
                            .clamp(1, 6);
                        flow.begin(PKind::Heading(l));
                    }
                    "p" => flow.begin(if title_frame {
                        PKind::Heading(3)
                    } else if list_depth > 0 {
                        PKind::Item
                    } else {
                        PKind::Plain
                    }),
                    "list-item" => list_depth += 1,
                    "a" => {
                        if let Some(h) = attr(&a, "xlink:href") {
                            flow.link_start(h);
                        }
                    }
                    "s" => {
                        let n = attr(&a, "text:c")
                            .and_then(|v| v.parse::<usize>().ok())
                            .unwrap_or(1);
                        flow.text(&" ".repeat(n.min(100)));
                    }
                    "tab" | "line-break" => flow.text(" "),
                    "page" => {
                        slide += 1;
                        flow.end_all();
                        flow.w.heading(2, &format!("Slide {slide}"));
                    }
                    "frame" => title_frame = attr(&a, "presentation:class") == Some("title"),
                    "table" => {
                        table_depth += 1;
                        if in_sheet_doc && table_depth == 1 {
                            flow.w.heading(
                                2,
                                &format!("Sheet {}", attr(&a, "table:name").unwrap_or("")),
                            );
                        }
                    }
                    "table-row" => flow.begin_row(),
                    "table-cell" | "covered-table-cell" => {
                        flow.begin_cell();
                        repeats.push(
                            attr(&a, "table:number-columns-repeated")
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(1),
                        );
                    }
                    _ => {}
                }
            }
            Ev::End(name) => {
                depth = depth.saturating_sub(1);
                if let Some(d) = skip {
                    if depth == d {
                        skip = None;
                    }
                    return true;
                }
                match name.as_str() {
                    "h" | "p" => flow.end(),
                    "list-item" => list_depth = list_depth.saturating_sub(1),
                    "a" => flow.link_end(),
                    "frame" => title_frame = false,
                    "table" => table_depth = table_depth.saturating_sub(1),
                    "table-row" => flow.end_row(),
                    "table-cell" | "covered-table-cell" => {
                        flow.end_cell(repeats.pop().unwrap_or(1))
                    }
                    _ => {}
                }
            }
            Ev::Text(t) => {
                if skip.is_none() {
                    flow.text(&t);
                }
            }
        }
        !flow.w.full()
    })?;
    Ok(flow.finish())
}
