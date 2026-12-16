//! Legacy Word 97-2003 (.doc) best-effort text extraction.

use crate::limits::Limits;
use crate::rtf::cp1252;
use crate::text::{push_capped, writer_cap};
use crate::xml::format_err;
use kortex_core::{Error, Result};
use std::io::{Cursor, Read};

pub(crate) const MARKER: &str =
    "<!-- kortex: legacy .doc best-effort extraction; structure not preserved -->";

fn u16_at(b: &[u8], off: usize) -> Option<u16> {
    let s = b.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_stream(cf: &mut cfb::CompoundFile<Cursor<&[u8]>>, name: &str, max: u64) -> Option<Vec<u8>> {
    let s = cf.open_stream(name).ok()?;
    let mut v = Vec::new();
    s.take(max).read_to_end(&mut v).ok()?;
    Some(v)
}

/// Clean Word text: fields keep only their displayed result; control marks map to breaks.
fn clean_word_text(chars: impl Iterator<Item = char>, cap: usize, truncated: &mut bool) -> String {
    let mut out = String::new();
    // Per nesting level: true while inside the field code (before separator 0x14).
    let mut fields: Vec<bool> = Vec::new();
    for c in chars {
        if out.len() >= cap {
            *truncated = true;
            break;
        }
        match c {
            '\u{13}' => {
                if fields.len() < 64 {
                    fields.push(true);
                }
            }
            '\u{14}' => {
                if let Some(f) = fields.last_mut() {
                    *f = false;
                }
            }
            '\u{15}' => {
                fields.pop();
            }
            _ if fields.iter().any(|in_code| *in_code) => {}
            '\r' => out.push_str("\n\n"),
            '\u{7}' => out.push_str(" | "),
            '\u{b}' | '\u{c}' => out.push('\n'),
            '\t' | '\n' => out.push(c),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

struct Parsed {
    chars: Vec<char>,
}

fn parse_fib(
    word: &[u8],
    cf: &mut cfb::CompoundFile<Cursor<&[u8]>>,
    max: u64,
) -> Result<Option<Parsed>> {
    if u16_at(word, 0) != Some(0xA5EC) {
        return Ok(None);
    }
    let flags = u16_at(word, 0x0A).unwrap_or(0);
    if flags & 0x0100 != 0 {
        return Err(Error::new(
            "ENCRYPTED_DOCUMENT",
            "legacy .doc is encrypted",
            7,
        ));
    }
    let table_name = if flags & 0x0200 != 0 {
        "/1Table"
    } else {
        "/0Table"
    };
    let Some(table) = read_stream(cf, table_name, max) else {
        return Ok(None);
    };
    let csw = usize::from(u16_at(word, 32).unwrap_or(0));
    let Some(lw_cnt_off) = 34usize.checked_add(csw * 2) else {
        return Ok(None);
    };
    let cslw = usize::from(u16_at(word, lw_cnt_off).unwrap_or(0));
    let lw = lw_cnt_off + 2;
    let Some(ccp_text) = u32_at(word, lw + 12) else {
        return Ok(None);
    };
    if cslw < 4 {
        return Ok(None);
    }
    let fc_cnt_off = lw + cslw * 4;
    let cb = usize::from(u16_at(word, fc_cnt_off).unwrap_or(0));
    if cb < 34 {
        return Ok(None);
    }
    let pair = fc_cnt_off + 2 + 33 * 8;
    let (Some(fc_clx), Some(lcb_clx)) = (u32_at(word, pair), u32_at(word, pair + 4)) else {
        return Ok(None);
    };
    let (fc_clx, lcb_clx) = (fc_clx as usize, lcb_clx as usize);
    let Some(clx) = table.get(fc_clx..fc_clx.saturating_add(lcb_clx)) else {
        return Ok(None);
    };
    // Skip Prc entries, find Pcdt.
    let mut p = 0usize;
    loop {
        match clx.get(p) {
            Some(1) => {
                let Some(n) = u16_at(clx, p + 1) else {
                    return Ok(None);
                };
                p = p + 3 + usize::from(n);
            }
            Some(2) => break,
            _ => return Ok(None),
        }
    }
    let Some(lcb) = u32_at(clx, p + 1) else {
        return Ok(None);
    };
    let lcb = lcb as usize;
    let Some(plc) = clx.get(p + 5..(p + 5).saturating_add(lcb)) else {
        return Ok(None);
    };
    if lcb < 4 {
        return Ok(None);
    }
    let n = (lcb - 4) / 12;
    let total = ccp_text as usize;
    let mut chars: Vec<char> = Vec::new();
    for i in 0..n {
        let (Some(cp0), Some(cp1)) = (u32_at(plc, i * 4), u32_at(plc, (i + 1) * 4)) else {
            return Ok(None);
        };
        let (cp0, cp1) = (cp0 as usize, cp1 as usize);
        if cp1 < cp0 {
            return Ok(None);
        }
        if cp0 >= total {
            break;
        }
        let end = cp1.min(total);
        let count = end - cp0;
        let Some(fc) = u32_at(plc, (n + 1) * 4 + i * 8 + 2) else {
            return Ok(None);
        };
        if fc & 0x4000_0000 != 0 {
            let off = ((fc & 0x3fff_ffff) / 2) as usize;
            let Some(data) = word.get(off..off.saturating_add(count)) else {
                return Ok(None);
            };
            chars.extend(data.iter().map(|b| cp1252(*b)));
        } else {
            let off = fc as usize;
            let Some(data) = word.get(off..off.saturating_add(count.saturating_mul(2))) else {
                return Ok(None);
            };
            let units = data
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c));
            chars.extend(char::decode_utf16(units).map(|r| r.unwrap_or('\u{fffd}')));
        }
    }
    Ok(Some(Parsed { chars }))
}

fn scan_fallback(word: &[u8]) -> String {
    const MIN: usize = 8;
    let ok16 = |u: u16| matches!(u, 0x20..=0x7e | 0xa0..=0x24f | 0x370..=0x52f | 0x0d | 0x09);
    let ok8 = |b: u8| matches!(b, 0x20..=0x7e | 0xa0..=0xff | 0x0d | 0x09);
    let mut wide: Vec<String> = Vec::new();
    for start in 0..2usize {
        let mut run = String::new();
        let mut i = start;
        while i + 1 < word.len() {
            let u = u16::from_le_bytes([word[i], word[i + 1]]);
            if ok16(u) {
                run.push(char::from_u32(u32::from(u)).unwrap_or(' '));
            } else {
                if run.chars().count() >= MIN {
                    wide.push(std::mem::take(&mut run));
                }
                run.clear();
            }
            i += 2;
        }
        if run.chars().count() >= MIN {
            wide.push(run);
        }
        if !wide.is_empty() {
            break;
        }
    }
    let mut narrow: Vec<String> = Vec::new();
    let mut run = String::new();
    for &b in word {
        if ok8(b) {
            run.push(cp1252(b));
        } else {
            if run.chars().count() >= MIN {
                narrow.push(std::mem::take(&mut run));
            }
            run.clear();
        }
    }
    if run.chars().count() >= MIN {
        narrow.push(run);
    }
    let size = |v: &Vec<String>| v.iter().map(|s| s.chars().count()).sum::<usize>();
    let best = if size(&wide) >= size(&narrow) {
        wide
    } else {
        narrow
    };
    best.join("\n\n").replace('\r', "\n\n")
}

pub(crate) fn doc(bytes: &[u8], limits: &Limits) -> Result<(String, bool)> {
    let mut cf = cfb::CompoundFile::open(Cursor::new(bytes))
        .map_err(|e| format_err(format!("not a valid OLE2 compound file: {e}")))?;
    let max = limits.max_input_bytes;
    let word = read_stream(&mut cf, "/WordDocument", max)
        .ok_or_else(|| format_err("missing WordDocument stream"))?;
    let cap = writer_cap(limits);
    let mut truncated = false;
    let body = match parse_fib(&word, &mut cf, max)? {
        Some(p) => clean_word_text(p.chars.into_iter(), cap, &mut truncated),
        None => scan_fallback(&word),
    };
    let mut out = String::from(MARKER);
    out.push_str("\n\n");
    push_capped(&mut out, &body, cap, &mut truncated);
    Ok((out, truncated))
}
