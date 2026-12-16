//! Lenient bounded HTML/XHTML to pseudo-Markdown converter.

use crate::text::{Flow, PKind, unescape};

const BLOCK: &[&str] = &[
    "p",
    "div",
    "section",
    "article",
    "aside",
    "header",
    "footer",
    "nav",
    "main",
    "blockquote",
    "figure",
    "figcaption",
    "address",
    "details",
    "summary",
    "dl",
    "dt",
    "dd",
    "ul",
    "ol",
    "li",
    "table",
    "thead",
    "tbody",
    "tfoot",
    "caption",
    "form",
    "fieldset",
    "hr",
    "body",
    "html",
    "center",
    "tr",
    "td",
    "th",
    "pre",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
];
const RAW_SKIP: &[&str] = &["script", "style", "title", "svg", "template", "noscript"];

struct State {
    lists: Vec<bool>,
    in_pre: bool,
    pre: String,
    row_open: bool,
    cell_open: bool,
}

type Attrs = Vec<(String, String)>;

fn heading_of(name: &str) -> Option<u8> {
    let b = name.as_bytes();
    (b.len() == 2 && b[0] == b'h' && (b'1'..=b'6').contains(&b[1])).then(|| b[1] - b'0')
}

fn parse_tag(s: &str, mut i: usize) -> (Attrs, usize) {
    // `i` points just after the tag name.
    let b = s.as_bytes();
    let mut attrs = Vec::new();
    while i < b.len() {
        match b[i] {
            b'>' => return (attrs, i + 1),
            c if c.is_ascii_whitespace() || c == b'/' => i += 1,
            _ => {
                let ks = i;
                while i < b.len()
                    && !b[i].is_ascii_whitespace()
                    && !matches!(b[i], b'=' | b'>' | b'/')
                {
                    i += 1;
                }
                let key = s[ks..i].to_ascii_lowercase();
                while i < b.len() && b[i].is_ascii_whitespace() {
                    i += 1;
                }
                let mut val = String::new();
                if i < b.len() && b[i] == b'=' {
                    i += 1;
                    while i < b.len() && b[i].is_ascii_whitespace() {
                        i += 1;
                    }
                    if i < b.len() && (b[i] == b'"' || b[i] == b'\'') {
                        let q = b[i];
                        let vs = i + 1;
                        i = vs;
                        while i < b.len() && b[i] != q {
                            i += 1;
                        }
                        val = unescape(&s[vs..i]);
                        i = (i + 1).min(b.len());
                    } else {
                        let vs = i;
                        while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                            i += 1;
                        }
                        val = unescape(&s[vs..i]);
                    }
                }
                if attrs.len() < 64 {
                    attrs.push((key, val));
                }
            }
        }
    }
    (attrs, b.len())
}

fn tag(flow: &mut Flow, st: &mut State, name: &str, closing: bool, attrs: &Attrs) {
    if st.in_pre {
        if closing && name == "pre" {
            st.in_pre = false;
            let body = std::mem::take(&mut st.pre);
            flow.code_block(&body);
            flow.begin(PKind::Plain);
        } else if name == "br" {
            st.pre.push('\n');
        }
        return;
    }
    match name {
        "a" => {
            if closing {
                flow.link_end();
            } else if let Some((_, h)) = attrs.iter().find(|(k, _)| k == "href")
                && !h
                    .trim_start()
                    .to_ascii_lowercase()
                    .starts_with("javascript:")
            {
                flow.link_start(h);
            }
            return;
        }
        "code" => {
            flow.text("`");
            return;
        }
        "br" => {
            flow.text(" ");
            return;
        }
        _ => {}
    }
    if !BLOCK.contains(&name) {
        return;
    }
    flow.end_all();
    match name {
        "ul" | "ol" => {
            if closing {
                st.lists.pop();
            } else if st.lists.len() < 256 {
                st.lists.push(false);
            }
        }
        "li" => {
            if let Some(l) = st.lists.last_mut() {
                *l = !closing;
            }
        }
        "table" => {
            if st.cell_open {
                flow.end_cell(1);
                st.cell_open = false;
            }
            if st.row_open {
                flow.end_row();
                st.row_open = false;
            }
        }
        "tr" => {
            if st.cell_open {
                flow.end_cell(1);
                st.cell_open = false;
            }
            if st.row_open {
                flow.end_row();
                st.row_open = false;
            }
            if !closing {
                flow.begin_row();
                st.row_open = true;
            }
        }
        "td" | "th" => {
            if st.cell_open {
                flow.end_cell(1);
                st.cell_open = false;
            }
            if !closing {
                if !st.row_open {
                    flow.begin_row();
                    st.row_open = true;
                }
                flow.begin_cell();
                st.cell_open = true;
            }
        }
        "pre" if !closing => {
            st.in_pre = true;
            st.pre.clear();
            return;
        }
        _ => {}
    }
    let kind = if closing {
        if st.lists.iter().any(|b| *b) {
            PKind::Item
        } else {
            PKind::Plain
        }
    } else if let Some(l) = heading_of(name) {
        PKind::Heading(l)
    } else if name == "li" || st.lists.iter().any(|b| *b) {
        PKind::Item
    } else {
        PKind::Plain
    };
    flow.begin(kind);
}

pub(crate) fn convert(bytes: &[u8], flow: &mut Flow) {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let src = String::from_utf8_lossy(bytes);
    let s: &str = &src;
    let lower = s.to_ascii_lowercase();
    let b = s.as_bytes();
    let mut st = State {
        lists: Vec::new(),
        in_pre: false,
        pre: String::new(),
        row_open: false,
        cell_open: false,
    };
    flow.begin(PKind::Plain);
    let mut i = 0usize;
    let cap = 1usize << 26;
    while i < b.len() && !flow.w.full() {
        if b[i] != b'<' {
            let end = s[i..].find('<').map_or(b.len(), |p| i + p);
            let t = unescape(&s[i..end]);
            if st.in_pre {
                if st.pre.len() < cap {
                    st.pre.push_str(&t);
                }
            } else {
                flow.text(&t);
            }
            i = end;
            continue;
        }
        let rest = &s[i..];
        if rest.starts_with("<!--") {
            i = s[i + 4..].find("-->").map_or(b.len(), |p| i + 4 + p + 3);
            continue;
        }
        if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let n = r.find("]]>").unwrap_or(r.len());
            flow.text(&r[..n]);
            i += 9 + n + 3;
            i = i.min(b.len());
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            i = s[i..].find('>').map_or(b.len(), |p| i + p + 1);
            continue;
        }
        let closing = rest.starts_with("</");
        let ns = i + if closing { 2 } else { 1 };
        let mut ne = ns;
        while ne < b.len() && (b[ne].is_ascii_alphanumeric() || matches!(b[ne], b'-' | b':' | b'_'))
        {
            ne += 1;
        }
        if ne == ns {
            flow.text("<");
            i += 1;
            continue;
        }
        let full_name = lower[ns..ne].to_string();
        let name = full_name.rsplit(':').next().unwrap_or("").to_string();
        let (attrs, next) = parse_tag(s, ne);
        i = next;
        if !closing && RAW_SKIP.contains(&name.as_str()) {
            let close = format!("</{name}");
            i = lower[i..].find(&close).map_or(b.len(), |p| i + p);
            i = lower[i..].find('>').map_or(b.len(), |p| i + p + 1);
            continue;
        }
        if !closing
            && name == "head"
            && let Some(p) = lower[i..].find("</head")
        {
            i = lower[i + p..].find('>').map_or(b.len(), |q| i + p + q + 1);
            continue;
        }
        tag(flow, &mut st, &name, closing, &attrs);
    }
    if st.in_pre {
        let body = std::mem::take(&mut st.pre);
        flow.code_block(&body);
    }
    if st.cell_open {
        flow.end_all();
        flow.end_cell(1);
    }
    if st.row_open {
        flow.end_row();
    }
    flow.end_all();
}
