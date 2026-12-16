//! Bounded, DTD-ignoring XML walker and ZIP reader.

use crate::limits::Limits;
use crate::text::unescape;
use kortex_core::{Error, Result};
use quick_xml::{Reader, events::Event};
use std::io::{Cursor, Read};
use zip::ZipArchive;
use zip::result::ZipError;

pub(crate) fn limit_err(msg: impl Into<String>) -> Error {
    Error::new("RESOURCE_LIMIT", msg, 9)
}

pub(crate) fn format_err(msg: impl Into<String>) -> Error {
    Error::new("DOCUMENT_FORMAT", msg, 7)
}

pub(crate) const MAX_XML_DEPTH: usize = 256;

pub(crate) enum Ev {
    /// Local element name and attributes keyed by their qualified names.
    Start(String, Vec<(String, String)>),
    End(String),
    Text(String),
}

pub(crate) fn attr<'a>(attrs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn start_ev(e: &quick_xml::events::BytesStart<'_>) -> Ev {
    let name = e.local_name().as_ref().to_string();
    let attrs = e
        .attributes()
        .filter_map(std::result::Result::ok)
        .map(|a| (a.key.as_ref().to_string(), unescape(&a.value)))
        .collect();
    Ev::Start(name, attrs)
}

/// Walk an XML document. DOCTYPE, comments and PIs are ignored; entities other
/// than the predefined/numeric ones are never expanded. The callback returns
/// `false` to stop early.
pub(crate) fn walk(bytes: &[u8], mut f: impl FnMut(Ev) -> bool) -> Result<()> {
    let mut reader = Reader::from_reader(bytes);
    let mut buf = Vec::new();
    let mut depth = 0usize;
    loop {
        buf.clear();
        let ev = reader
            .read_event_into(&mut buf)
            .map_err(|e| format_err(format!("invalid XML: {e}")))?;
        let keep_going = match ev {
            Event::Start(e) => {
                depth += 1;
                if depth > MAX_XML_DEPTH {
                    return Err(limit_err("XML nesting too deep"));
                }
                f(start_ev(&e))
            }
            Event::Empty(e) => {
                let name = e.local_name().as_ref().to_string();
                f(start_ev(&e)) && f(Ev::End(name))
            }
            Event::End(e) => {
                depth = depth.saturating_sub(1);
                f(Ev::End(e.local_name().as_ref().to_string()))
            }
            Event::Text(t) => f(Ev::Text((*t).to_string())),
            Event::CData(t) => f(Ev::Text((*t).to_string())),
            Event::GeneralRef(r) => {
                let name = (*r).to_string();
                f(Ev::Text(unescape(&format!("&{name};"))))
            }
            Event::Eof => return Ok(()),
            _ => true,
        };
        if !keep_going {
            return Ok(());
        }
    }
}

/// ZIP container with a shared running decompression budget.
pub(crate) struct Zip<'a> {
    ar: ZipArchive<Cursor<&'a [u8]>>,
    budget: u64,
}

impl<'a> Zip<'a> {
    pub fn open(bytes: &'a [u8], limits: &Limits) -> Result<Self> {
        let ar = ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| format_err(format!("invalid ZIP container: {e}")))?;
        if ar.len() > limits.max_entries {
            return Err(limit_err(format!(
                "ZIP has more than {} entries",
                limits.max_entries
            )));
        }
        Ok(Self {
            ar,
            budget: limits.max_uncompressed_bytes,
        })
    }

    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .ar
            .file_names()
            .filter_map(|n| n.ok().map(|n| n.into_owned()))
            .collect();
        v.sort();
        v
    }

    /// Read an entry, never trusting declared sizes. `Ok(None)` if absent.
    pub fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        let file = match self.ar.by_name(name) {
            Ok(f) => f,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(e) => return Err(format_err(format!("unreadable ZIP entry {name}: {e}"))),
        };
        let mut out = Vec::new();
        let mut limited = file.take(self.budget.saturating_add(1));
        limited
            .read_to_end(&mut out)
            .map_err(|e| format_err(format!("corrupt ZIP entry {name}: {e}")))?;
        let n = out.len() as u64;
        if n > self.budget {
            return Err(limit_err("decompressed ZIP content exceeds limit"));
        }
        self.budget -= n;
        Ok(Some(out))
    }

    pub fn require(&mut self, name: &str) -> Result<Vec<u8>> {
        self.read(name)?
            .ok_or_else(|| format_err(format!("missing required part {name}")))
    }
}

/// Resolve a relative package target against a base directory.
pub(crate) fn resolve(base_dir: &str, target: &str) -> String {
    let target = target.split(['#', '?']).next().unwrap_or("");
    let joined = if let Some(abs) = target.strip_prefix('/') {
        abs.to_string()
    } else if base_dir.is_empty() {
        target.to_string()
    } else {
        format!("{base_dir}/{target}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in joined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    percent_decode(&parts.join("/"))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && let Some(h) = b.get(i + 1..i + 3)
            && let Ok(h) = std::str::from_utf8(h)
            && let Ok(v) = u8::from_str_radix(h, 16)
        {
            out.push(v);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn dir_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}
