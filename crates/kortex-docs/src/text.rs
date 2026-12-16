//! Shared text assembly: bounded writer, paragraph flow, normalisation, entities.

use crate::limits::Limits;

pub(crate) const TRUNCATION_MARKER: &str = "<!-- kortex: output truncated at limit -->";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Block,
    Item,
    Row,
}

/// Output accumulator with a hard cap. Once full, further input is dropped and
/// `truncated` is set.
pub(crate) struct Writer {
    buf: String,
    last: Option<Kind>,
    cap: usize,
    pub truncated: bool,
}

pub(crate) fn writer_cap(limits: &Limits) -> usize {
    limits
        .max_output_bytes
        .saturating_mul(2)
        .saturating_add(4096)
}

impl Writer {
    pub fn new(cap: usize) -> Self {
        Self {
            buf: String::new(),
            last: None,
            cap,
            truncated: false,
        }
    }

    pub fn full(&self) -> bool {
        self.buf.len() >= self.cap
    }

    pub fn push(&mut self, kind: Kind, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.full() {
            self.truncated = true;
            return;
        }
        if !self.buf.is_empty() {
            if self.last == Some(kind) && kind != Kind::Block {
                self.buf.push('\n');
            } else {
                self.buf.push_str("\n\n");
            }
        }
        self.buf.push_str(text);
        self.last = Some(kind);
    }

    pub fn heading(&mut self, level: u8, text: &str) {
        let text = clean_inline(text);
        if text.is_empty() {
            return;
        }
        let line = format!("{} {}", "#".repeat(usize::from(level.clamp(1, 6))), text);
        self.push(Kind::Block, &line);
    }

    pub fn into_parts(self) -> (String, bool) {
        (self.buf, self.truncated)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PKind {
    Plain,
    Heading(u8),
    Item,
}

struct ParaBuf {
    text: String,
    kind: PKind,
    link: Option<(usize, String)>,
}

/// Paragraph/table assembler shared by the XML and HTML converters.
pub(crate) struct Flow {
    pub w: Writer,
    stack: Vec<ParaBuf>,
    cells: Vec<String>,
    rows: Vec<Vec<String>>,
}

const MAX_CELLS_PER_ROW: usize = 256;

impl Flow {
    pub fn new(limits: &Limits) -> Self {
        Self {
            w: Writer::new(writer_cap(limits)),
            stack: Vec::new(),
            cells: Vec::new(),
            rows: Vec::new(),
        }
    }

    pub fn begin(&mut self, kind: PKind) {
        if self.stack.len() < 64 {
            self.stack.push(ParaBuf {
                text: String::new(),
                kind,
                link: None,
            });
        }
    }

    pub fn set_kind(&mut self, kind: PKind) {
        if let Some(p) = self.stack.last_mut() {
            p.kind = kind;
        }
    }

    pub fn kind(&self) -> Option<PKind> {
        self.stack.last().map(|p| p.kind)
    }

    pub fn text(&mut self, s: &str) {
        if self.w.full() {
            self.w.truncated = true;
            return;
        }
        if let Some(p) = self.stack.last_mut() {
            p.text.push_str(s);
        }
    }

    pub fn end(&mut self) {
        let Some(p) = self.stack.pop() else { return };
        let t = clean_inline(&p.text);
        if t.is_empty() {
            return;
        }
        if let Some(cell) = self.cells.last_mut() {
            if !cell.is_empty() {
                cell.push(' ');
            }
            cell.push_str(&t);
            return;
        }
        match p.kind {
            PKind::Plain => self.w.push(Kind::Block, &t),
            PKind::Heading(l) => self.w.heading(l, &t),
            PKind::Item => self.w.push(Kind::Item, &format!("- {t}")),
        }
    }

    pub fn end_all(&mut self) {
        while !self.stack.is_empty() {
            self.end();
        }
    }

    pub fn link_start(&mut self, href: &str) {
        if let Some(p) = self.stack.last_mut() {
            p.link = Some((p.text.len(), sanitize_href(href)));
        }
    }

    pub fn link_end(&mut self) {
        let Some(p) = self.stack.last_mut() else {
            return;
        };
        let Some((start, href)) = p.link.take() else {
            return;
        };
        if href.is_empty() || start > p.text.len() {
            return;
        }
        let seg = p.text.split_off(start);
        let core = clean_inline(&seg);
        if core.is_empty() {
            p.text.push_str(&seg);
            return;
        }
        if seg.starts_with(char::is_whitespace) {
            p.text.push(' ');
        }
        p.text.push_str(&format!("[{core}]({href})"));
        if seg.ends_with(char::is_whitespace) {
            p.text.push(' ');
        }
    }

    pub fn begin_row(&mut self) {
        if self.rows.len() < 64 {
            self.rows.push(Vec::new());
        }
    }

    pub fn begin_cell(&mut self) {
        if self.cells.len() < 64 {
            self.cells.push(String::new());
        }
    }

    /// Close a cell. `repeat` is the spreadsheet repeat count; empty cells are
    /// repeated (bounded), non-empty cells are emitted once.
    pub fn end_cell(&mut self, repeat: usize) {
        self.end_all_above_cell();
        let Some(s) = self.cells.pop() else { return };
        if let Some(row) = self.rows.last_mut() {
            if s.is_empty() {
                let room = MAX_CELLS_PER_ROW.saturating_sub(row.len());
                row.extend(std::iter::repeat_n(
                    String::new(),
                    repeat.clamp(1, 256).min(room),
                ));
            } else if row.len() < MAX_CELLS_PER_ROW {
                row.push(s);
            }
        } else if !s.is_empty() {
            self.w.push(Kind::Block, &s);
        }
    }

    fn end_all_above_cell(&mut self) {
        // Paragraphs still open inside the cell belong to it.
        while !self.stack.is_empty() && !self.cells.is_empty() {
            self.end();
        }
    }

    pub fn end_row(&mut self) {
        let Some(mut cells) = self.rows.pop() else {
            return;
        };
        while cells.last().is_some_and(|c| c.is_empty()) {
            cells.pop();
        }
        if cells.is_empty() {
            return;
        }
        let line = cells.join(" | ");
        if let Some(parent) = self.cells.last_mut() {
            if !parent.is_empty() {
                parent.push(' ');
            }
            parent.push_str(&line);
        } else {
            self.w.push(Kind::Row, &line);
        }
    }

    pub fn code_block(&mut self, text: &str) {
        let body = text.trim_start_matches('\n').trim_end();
        if body.trim().is_empty() {
            return;
        }
        if let Some(cell) = self.cells.last_mut() {
            if !cell.is_empty() {
                cell.push(' ');
            }
            cell.push_str(&clean_inline(body));
            return;
        }
        self.w.push(Kind::Block, &format!("```\n{body}\n```"));
    }

    pub fn finish(mut self) -> (String, bool) {
        self.end_all();
        self.w.into_parts()
    }
}

pub(crate) fn clean_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

pub(crate) fn sanitize_href(h: &str) -> String {
    let h = h.trim();
    let mut out = String::with_capacity(h.len());
    for c in h.chars() {
        match c {
            ' ' => out.push_str("%20"),
            ')' => out.push_str("%29"),
            '(' => out.push_str("%28"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Normalise to the output contract and apply the output limit.
pub(crate) fn finalize(raw: &str, source_truncated: bool, limits: &Limits) -> String {
    let mut cleaned = String::with_capacity(
        raw.len()
            .min(limits.max_output_bytes.saturating_mul(2) + 4096),
    );
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                cleaned.push('\n');
            }
            '\n' | '\t' | '\u{c}' => cleaned.push(c),
            c if c.is_control() => {}
            '\u{feff}' | '\u{fffe}' | '\u{ffff}' => {}
            c => cleaned.push(c),
        }
    }
    let mut out = String::with_capacity(cleaned.len());
    let mut blank_run = 0usize;
    for line in cleaned.split('\n') {
        let line = line.trim_end_matches([' ', '\t']);
        if line.is_empty() {
            blank_run += 1;
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
            for _ in 0..blank_run.min(2) {
                out.push('\n');
            }
        }
        blank_run = 0;
        out.push_str(line);
    }
    let truncated = source_truncated || out.len() > limits.max_output_bytes;
    if truncated {
        let reserve = TRUNCATION_MARKER.len() + 2;
        let mut cut = limits
            .max_output_bytes
            .saturating_sub(reserve)
            .min(out.len());
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
        let kept = out.trim_end().len();
        out.truncate(kept);
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(TRUNCATION_MARKER);
    }
    out.push('\n');
    out
}

/// Append to a raw buffer with a cap; returns false once the cap is hit.
pub(crate) fn push_capped(buf: &mut String, s: &str, cap: usize, truncated: &mut bool) -> bool {
    if buf.len() >= cap {
        *truncated = true;
        return false;
    }
    buf.push_str(s);
    true
}

fn named_entity(name: &str) -> Option<&'static str> {
    Some(match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => " ",
        "copy" => "\u{a9}",
        "reg" => "\u{ae}",
        "trade" => "\u{2122}",
        "hellip" => "\u{2026}",
        "mdash" => "\u{2014}",
        "ndash" => "\u{2013}",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201c}",
        "rdquo" => "\u{201d}",
        "bull" => "\u{2022}",
        "middot" => "\u{b7}",
        "laquo" => "\u{ab}",
        "raquo" => "\u{bb}",
        "euro" => "\u{20ac}",
        "pound" => "\u{a3}",
        "yen" => "\u{a5}",
        "cent" => "\u{a2}",
        "sect" => "\u{a7}",
        "deg" => "\u{b0}",
        "plusmn" => "\u{b1}",
        "times" => "\u{d7}",
        "divide" => "\u{f7}",
        "para" => "\u{b6}",
        "larr" => "\u{2190}",
        "rarr" => "\u{2192}",
        "shy" => "",
        "zwnj" | "zwj" => "",
        _ => return None,
    })
}

/// Decode predefined, common HTML and numeric character entities. Unknown
/// entities are left verbatim; DTD-defined entities are never expanded.
pub(crate) fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        let end = after
            .char_indices()
            .take(34)
            .find(|(_, c)| *c == ';')
            .map(|(i, _)| i);
        let Some(end) = end else {
            out.push('&');
            rest = after;
            continue;
        };
        let name = &after[..end];
        let decoded = if let Some(num) = name.strip_prefix('#') {
            let code = match num.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok(),
                None => num.parse::<u32>().ok(),
            };
            code.map(|c| char::from_u32(c).unwrap_or('\u{fffd}').to_string())
        } else {
            named_entity(name).map(str::to_string)
        };
        match decoded {
            Some(d) => {
                out.push_str(&d);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}
