//! PDF text extraction via lopdf (no decryption attempted).

use crate::limits::Limits;
use crate::text::{push_capped, writer_cap};
use crate::xml::format_err;
use kortex_core::{Error, Result};
use lopdf::Document;

fn encrypted() -> Error {
    Error::new(
        "ENCRYPTED_DOCUMENT",
        "PDF is encrypted; decryption is not attempted",
        7,
    )
}

pub(crate) fn pdf(bytes: &[u8], limits: &Limits) -> Result<(String, bool)> {
    if !bytes.starts_with(b"%PDF") && !bytes.windows(5).take(1024).any(|w| w == b"%PDF-") {
        return Err(format_err("not a PDF document"));
    }
    let doc = match Document::load_mem(bytes) {
        Ok(d) => d,
        Err(e) => {
            if bytes.windows(8).any(|w| w == b"/Encrypt") {
                return Err(encrypted());
            }
            return Err(format_err(format!("unreadable PDF: {e}")));
        }
    };
    if doc.is_encrypted() || doc.was_encrypted() {
        return Err(encrypted());
    }
    let cap = writer_cap(limits);
    let mut out = String::new();
    let mut truncated = false;
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    if pages.len() > limits.max_pages {
        truncated = true;
    }
    let count = pages.len().min(limits.max_pages);
    for (idx, page) in pages.iter().take(count).enumerate() {
        let text = doc
            .extract_text_with_limit(&[*page], 8 * 1024 * 1024)
            .unwrap_or_default();
        if idx > 0 && !push_capped(&mut out, "\n\u{c}\n", cap, &mut truncated) {
            break;
        }
        if !push_capped(&mut out, text.trim(), cap, &mut truncated) {
            break;
        }
    }
    Ok((out, truncated))
}
