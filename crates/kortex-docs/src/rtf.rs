//! Bounded hand-written RTF tokenizer.

use crate::limits::Limits;
use crate::text::{push_capped, writer_cap};
use crate::xml::{format_err, limit_err};
use kortex_core::Result;

const MAX_GROUP_DEPTH: usize = 256;

const SKIP_DESTINATIONS: &[&str] = &[
    "fonttbl",
    "colortbl",
    "stylesheet",
    "info",
    "pict",
    "header",
    "headerl",
    "headerr",
    "headerf",
    "footer",
    "footerl",
    "footerr",
    "footerf",
    "footnote",
    "object",
    "themedata",
    "colorschememapping",
    "datastore",
    "latentstyles",
    "listtable",
    "listoverridetable",
    "rsidtbl",
    "generator",
    "fldinst",
    "xmlnstbl",
    "pntext",
    "pntxta",
    "pntxtb",
    "bkmkstart",
    "bkmkend",
    "shpinst",
    "private",
    "wgrffmtfilter",
    "fchars",
    "lchars",
    "revtbl",
    "mmathPr",
    "template",
];

#[derive(Clone, Copy)]
struct Group {
    skip: bool,
    uc: usize,
}

pub(crate) fn cp1252(b: u8) -> char {
    const HI: [char; 32] = [
        '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}',
        '\u{8f}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}',
        '\u{2014}', '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}', '\u{17e}',
        '\u{178}',
    ];
    if (0x80..0xa0).contains(&b) {
        HI[usize::from(b - 0x80)]
    } else {
        char::from(b)
    }
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

pub(crate) fn rtf(bytes: &[u8], limits: &Limits) -> Result<(String, bool)> {
    let head = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    if !bytes[head..].starts_with(b"{\\rtf") {
        return Err(format_err("not an RTF document"));
    }
    let cap = writer_cap(limits);
    let mut out = String::new();
    let mut truncated = false;
    let mut stack: Vec<Group> = Vec::new();
    let mut cur = Group { skip: false, uc: 1 };
    let mut skip_chars = 0usize;
    let mut high_surrogate: Option<u16> = None;
    let mut i = 0usize;
    macro_rules! emit {
        ($s:expr) => {
            if !cur.skip && !push_capped(&mut out, $s, cap, &mut truncated) {
                break;
            }
        };
    }
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        match c {
            b'{' => {
                if stack.len() >= MAX_GROUP_DEPTH {
                    return Err(limit_err("RTF group nesting too deep"));
                }
                stack.push(cur);
            }
            b'}' => {
                if let Some(g) = stack.pop() {
                    cur = g;
                }
            }
            b'\r' | b'\n' => {}
            b'\\' => {
                let Some(&n) = bytes.get(i) else { break };
                i += 1;
                match n {
                    b'\\' | b'{' | b'}' => {
                        if skip_chars > 0 {
                            skip_chars -= 1;
                        } else {
                            emit!(&char::from(n).to_string());
                        }
                    }
                    b'\'' => {
                        let v = bytes
                            .get(i)
                            .copied()
                            .and_then(hex)
                            .zip(bytes.get(i + 1).copied().and_then(hex));
                        if let Some((h, l)) = v {
                            i += 2;
                            if skip_chars > 0 {
                                skip_chars -= 1;
                            } else {
                                emit!(&cp1252(h * 16 + l).to_string());
                            }
                        }
                    }
                    b'*' => cur.skip = true,
                    b'~' => emit!(" "),
                    b'-' | b'_' => {}
                    b'\n' | b'\r' => emit!("\n\n"),
                    c if c.is_ascii_alphabetic() => {
                        let ws = i - 1;
                        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                            i += 1;
                        }
                        let word = std::str::from_utf8(&bytes[ws..i]).unwrap_or("");
                        let mut neg = false;
                        if bytes.get(i) == Some(&b'-') {
                            neg = true;
                            i += 1;
                        }
                        let mut param: Option<i64> = None;
                        let mut digits = 0;
                        while i < bytes.len() && bytes[i].is_ascii_digit() && digits < 10 {
                            param = Some(param.unwrap_or(0) * 10 + i64::from(bytes[i] - b'0'));
                            i += 1;
                            digits += 1;
                        }
                        if neg {
                            param = param.map(|p| -p);
                        }
                        if bytes.get(i) == Some(&b' ') {
                            i += 1;
                        }
                        if SKIP_DESTINATIONS.contains(&word) {
                            cur.skip = true;
                            continue;
                        }
                        match word {
                            "par" | "sect" | "page" => emit!("\n\n"),
                            "line" => emit!("\n"),
                            "tab" => emit!("\t"),
                            "cell" => emit!(" | "),
                            "row" => emit!("\n"),
                            "bullet" => emit!("\u{2022}"),
                            "endash" => emit!("\u{2013}"),
                            "emdash" => emit!("\u{2014}"),
                            "lquote" => emit!("\u{2018}"),
                            "rquote" => emit!("\u{2019}"),
                            "ldblquote" => emit!("\u{201c}"),
                            "rdblquote" => emit!("\u{201d}"),
                            "emspace" | "enspace" | "qmspace" => emit!(" "),
                            "uc" => cur.uc = param.unwrap_or(1).clamp(0, 8) as usize,
                            "u" => {
                                let mut v = param.unwrap_or(0);
                                if v < 0 {
                                    v += 65536;
                                }
                                let unit = (v & 0xffff) as u16;
                                skip_chars = cur.uc;
                                if (0xd800..0xdc00).contains(&unit) {
                                    high_surrogate = Some(unit);
                                } else {
                                    let ch = match high_surrogate.take() {
                                        Some(h) if (0xdc00..0xe000).contains(&unit) => {
                                            char::decode_utf16([h, unit])
                                                .next()
                                                .and_then(std::result::Result::ok)
                                        }
                                        _ => char::from_u32(u32::from(unit)),
                                    };
                                    emit!(&ch.unwrap_or('\u{fffd}').to_string());
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            c => {
                if skip_chars > 0 {
                    skip_chars -= 1;
                } else {
                    emit!(&cp1252(c).to_string());
                }
            }
        }
    }
    Ok((out, truncated))
}
