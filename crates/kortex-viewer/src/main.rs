#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Desktop graph explorer. The webview never receives the project: it asks a long-lived,
//! pinned read-only `GraphView` for small lazy slices (overview, folder contents, neighbours,
//! search hits), so memory stays flat and each request is milliseconds on very large graphs.
use kortex_core::{Error, Result};
use kortex_storage::{
    graphview::{GraphView, route},
    registry::Registry,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Default)]
struct Views(Mutex<HashMap<String, GraphView>>);

/// Opt-in diagnostics (`KORTEX_VIEWER_TIMING=1`): the page reports its own timings and errors.
#[tauri::command]
fn timing(label: String, ms: f64) {
    if std::env::var_os("KORTEX_VIEWER_TIMING").is_some() {
        eprintln!("kortex-viewer: {label}: {ms:.1} ms");
    }
}

/// The window is created hidden so WebKit's one-time canvas start-up happens off-screen; the page
/// asks for it once the first frame is drawn.
/// Whole-application zoom (Ctrl/Cmd + and −). WebKit has no built-in shortcut for it.
#[tauri::command]
fn set_zoom(window: tauri::WebviewWindow, factor: f64) {
    let _ = window.set_zoom(factor.clamp(0.5, 3.0));
}

/// Decode standard base64 (no external crate needed for one screenshot).
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Save a file the user asked for into their Downloads folder and return the path. The name must
/// be a plain `kortex-....<ext>` file name; an existing file is never overwritten.
fn save_download(name: &str, ext: &str, bytes: &[u8]) -> std::result::Result<String, String> {
    let suffix = format!(".{ext}");
    let valid = name.len() <= 200
        && name.starts_with("kortex-")
        && name.ends_with(&suffix)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && !name.contains("..");
    if !valid {
        return Err(format!("invalid {ext} file name"));
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)
        .ok_or_else(|| String::from("cannot find the home folder"))?;
    let downloads = home.join("Downloads");
    let dir = if downloads.is_dir() { downloads } else { home };
    let stem = name.trim_end_matches(suffix.as_str()).to_owned();
    for n in 0..1000 {
        let file = if n == 0 {
            format!("{stem}{suffix}")
        } else {
            format!("{stem}-{n}{suffix}")
        };
        let path = dir.join(&file);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                use std::io::Write;
                f.write_all(bytes).map_err(|e| e.to_string())?;
                return Ok(path.display().to_string());
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Err(format!(
        "too many files with this name in {}",
        dir.display()
    ))
}

/// Save a PNG screenshot of the graph into the user's Downloads folder and return the path.
#[tauri::command]
fn save_png(name: String, data: String) -> std::result::Result<String, String> {
    if !name.starts_with("kortex-") {
        return Err("invalid screenshot file name".into());
    }
    let bytes = decode_base64(&data).ok_or_else(|| String::from("invalid image data"))?;
    if bytes.len() < 8 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" || bytes.len() > 64 * 1024 * 1024 {
        return Err("not a PNG image".into());
    }
    save_download(&name, "png", &bytes)
}

/// Save a PDF export of the current view into Downloads and return the path.
#[tauri::command]
fn save_pdf(name: String, data: String) -> std::result::Result<String, String> {
    let bytes = decode_base64(&data).ok_or_else(|| String::from("invalid PDF data"))?;
    if !bytes.starts_with(b"%PDF-") || bytes.len() > 128 * 1024 * 1024 {
        return Err("not a PDF document".into());
    }
    save_download(&name, "pdf", &bytes)
}

/// Save the Markdown project report into Downloads and return the path.
#[tauri::command]
fn save_report(name: String, data: String) -> std::result::Result<String, String> {
    let bytes = decode_base64(&data).ok_or_else(|| String::from("invalid report data"))?;
    if !bytes.starts_with(b"# ")
        || bytes.len() > 64 * 1024 * 1024
        || std::str::from_utf8(&bytes).is_err()
    {
        return Err("not a Markdown report".into());
    }
    save_download(&name, "md", &bytes)
}

/// The page owns the project name; it shows up in the native title bar.
#[tauri::command]
fn set_title(window: tauri::WebviewWindow, title: String) {
    let _ = window.set_title(&title);
}

#[tauri::command]
fn show_window(window: tauri::WebviewWindow) {
    let _ = window.show();
}

#[tauri::command]
fn projects() -> std::result::Result<Value, String> {
    let rows = Registry::open()
        .and_then(|r| r.list())
        .map_err(|e| e.to_string())?;
    Ok(json!({"rows":rows,"initial":std::env::args().nth(1)}))
}

// Only registry IDs cross the webview boundary. Never accept a source path from JS.
fn open(repo: &str) -> Result<GraphView> {
    let (_, root, _) = Registry::open()?
        .list()?
        .into_iter()
        .find(|r| r.0 == repo)
        .ok_or_else(|| Error::new("REPO_NOT_FOUND", "Select an indexed project", 3))?;
    let root = Path::new(&root);
    match kortex_analysis::open_graph_view(repo, root, None) {
        // An index from before the overview projection gets it added once (derived data only).
        Err(e) if e.code == "OVERVIEW_MISSING" => {
            kortex_analysis::ensure_graph_overview(repo, root, None)?;
            kortex_analysis::open_graph_view(repo, root, None)
        }
        other => other,
    }
}

fn handle(
    views: &Views,
    repo: &str,
    method: &str,
    path: &str,
    query: &HashMap<String, String>,
    body: &str,
) -> Result<Value> {
    let mut views = views
        .0
        .lock()
        .map_err(|_| Error::new("INTERNAL_STATE", "viewer state poisoned", 1))?;
    // The page asks for /api/meta when it (re)loads a project: re-pin to the newest generation.
    let started = std::time::Instant::now();
    let mut opened = None;
    if path == "/api/meta" || path == "/api/open" || !views.contains_key(repo) {
        let view = open(repo)?;
        views.insert(repo.to_owned(), view);
        opened = Some(started.elapsed());
    }
    let view = views
        .get(repo)
        .ok_or_else(|| Error::new("INTERNAL_STATE", "view missing", 1))?;
    let result = route(view, method, path, query, body.as_bytes());
    if std::env::var_os("KORTEX_VIEWER_TIMING").is_some() {
        eprintln!(
            "kortex-viewer: {method} {path} total {:.1} ms{}",
            started.elapsed().as_secs_f64() * 1000.0,
            opened.map_or(String::new(), |o| format!(
                " (open view {:.1} ms)",
                o.as_secs_f64() * 1000.0
            ))
        );
    }
    result
}

#[tauri::command]
async fn api(
    state: tauri::State<'_, Arc<Views>>,
    repo: String,
    method: String,
    path: String,
    query: HashMap<String, String>,
    body: String,
) -> std::result::Result<Value, String> {
    // The work itself is blocking SQLite on a worker thread, off the UI thread.
    let views = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || {
        handle(&views, &repo, &method, &path, &query, &body).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn main() {
    tauri::Builder::default()
        .manage(Arc::new(Views::default()))
        .setup(|app| {
            use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
            // The project to open is known at launch. Compute the first screen here, while the
            // webview is still being created, and hand it to the page before its script runs:
            // the first view then needs no IPC round trip at all.
            let initial = std::env::args().nth(1);
            let views = Arc::clone(app.state::<Arc<Views>>().inner());
            let first = initial.as_deref().and_then(|repo| {
                handle(&views, repo, "GET", "/api/open", &HashMap::new(), "").ok()
            });
            let script = format!(
                "window.__KORTEX_INITIAL__ = {}; window.__KORTEX_OPEN__ = {}; window.__KORTEX_TIMING__ = {}; window.__KORTEX_VERSION__ = \"{}\";",
                serde_json::to_string(&initial).unwrap_or_else(|_| "null".into()),
                first.map_or_else(|| "null".into(), |v| v.to_string().replace('<', "\\u003c")),
                std::env::var_os("KORTEX_VIEWER_TIMING").is_some(),
                env!("CARGO_PKG_VERSION")
            );
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Kortex / Graph explorer")
                .inner_size(1340.0, 860.0)
                .min_inner_size(760.0, 520.0)
                .initialization_script(script)
                .visible(false)
                .build()?;
            // Never leave the user without a window if the page cannot report in.
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(3));
                if let Some(w) = handle.get_webview_window("main") {
                    let _ = w.show();
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![projects, api, timing, show_window, set_title, set_zoom, save_png, save_pdf, save_report])
        .run(tauri::generate_context!())
        .expect("Kortex desktop startup failed");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base64_round_trips_and_rejects_garbage() {
        assert_eq!(decode_base64("SGVsbG8=").unwrap(), b"Hello");
        assert_eq!(decode_base64("iVBORw0KGgo=").unwrap(), b"\x89PNG\r\n\x1a\n");
        assert!(decode_base64("a$b").is_none());
    }
    #[test]
    fn screenshot_names_must_be_plain() {
        for bad in ["../x.png", "a/b.png", ".hidden.png", "x.txt", "a b.png"] {
            assert!(
                save_png(bad.into(), "iVBORw0KGgo=".into()).is_err(),
                "{bad}"
            );
        }
        assert!(
            save_png("kortex-x.png".into(), "SGVsbG8=".into()).is_err(),
            "not a PNG"
        );
    }
    #[test]
    fn pdf_and_report_saves_validate_name_and_content() {
        // "JVBERi0=" is "%PDF-" in base64; "IyA=" is "# ".
        assert!(save_pdf("../kortex-x.pdf".into(), "JVBERi0=".into()).is_err());
        assert!(save_pdf("x.pdf".into(), "JVBERi0=".into()).is_err());
        assert!(save_pdf("kortex-x.pdf".into(), "SGVsbG8=".into()).is_err());
        assert!(save_report("kortex-x.md".into(), "SGVsbG8=".into()).is_err());
        assert!(save_report("kortex-x.txt".into(), "IyA=".into()).is_err());
    }
}
