//! Deterministic, bounded conversion of documentation files (PDF, Office,
//! OpenDocument, EPUB, RTF, HTML) to normalised pseudo-Markdown text.
//!
//! Nothing here touches the filesystem, spawns processes or uses the network.

mod doc;
mod html;
mod limits;
mod odf;
mod ooxml;
mod pdf;
mod rtf;
mod text;
mod xml;

pub use limits::Limits;

use kortex_core::{Error, Result};
use std::panic::{AssertUnwindSafe, catch_unwind};

const EXTRACTABLE: &[&str] = &[
    "pdf", "docx", "docm", "dotx", "odt", "ott", "odp", "ods", "pptx", "xlsx", "doc", "rtf",
    "epub", "html", "htm", "xhtml",
];
const BINARY: &[&str] = &[
    "pdf", "docx", "docm", "dotx", "odt", "ott", "odp", "ods", "pptx", "xlsx", "doc", "epub",
];

fn extension(path: &str) -> Option<String> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let (_, ext) = name.rsplit_once('.')?;
    Some(ext.to_ascii_lowercase())
}

/// Whether `extract` handles this path's extension (case-insensitive).
pub fn is_extractable(path: &str) -> bool {
    extension(path).is_some_and(|e| EXTRACTABLE.contains(&e.as_str()))
}

/// Whether the format is binary/zip (cannot be read as UTF-8 text).
pub fn is_binary_format(path: &str) -> bool {
    extension(path).is_some_and(|e| BINARY.contains(&e.as_str()))
}

fn dispatch(ext: &str, bytes: &[u8], limits: &Limits) -> Result<(String, bool)> {
    match ext {
        "pdf" => pdf::pdf(bytes, limits),
        "docx" | "docm" | "dotx" => ooxml::docx(bytes, limits),
        "pptx" => ooxml::pptx(bytes, limits),
        "xlsx" => ooxml::xlsx(bytes, limits),
        "odt" | "ott" | "odp" | "ods" => odf::odf(bytes, limits),
        "epub" => ooxml::epub(bytes, limits),
        "doc" => doc::doc(bytes, limits),
        "rtf" => rtf::rtf(bytes, limits),
        "html" | "htm" | "xhtml" => {
            let mut flow = text::Flow::new(limits);
            html::convert(bytes, &mut flow);
            Ok(flow.finish())
        }
        other => Err(Error::new(
            "DOCUMENT_FORMAT",
            format!("unsupported document extension: {other}"),
            7,
        )),
    }
}

/// Convert a document to normalised text. See the crate docs for the format.
pub fn extract(path: &str, bytes: &[u8], limits: &Limits) -> Result<String> {
    if bytes.len() as u64 > limits.max_input_bytes {
        return Err(Error::new(
            "RESOURCE_LIMIT",
            format!("document larger than {} bytes", limits.max_input_bytes),
            9,
        ));
    }
    let ext = extension(path)
        .ok_or_else(|| Error::new("DOCUMENT_FORMAT", "path has no file extension", 7))?;
    // Third-party parsers must never take the indexer down on hostile input.
    let result = catch_unwind(AssertUnwindSafe(|| dispatch(&ext, bytes, limits)));
    match result {
        Ok(Ok((raw, truncated))) => Ok(text::finalize(&raw, truncated, limits)),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(Error::new(
            "DOCUMENT_FORMAT",
            "document parser failed on malformed input",
            7,
        )),
    }
}

#[cfg(test)]
mod tests;
