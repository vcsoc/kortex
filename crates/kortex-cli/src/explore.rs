//! Browser fallback for `kortex view` when the desktop app is unavailable: a loopback-only,
//! dependency-free local server over the same lazy `GraphView` the desktop app uses.
//!
//! Works wherever a browser does (Windows, macOS, Linux, over SSH with port forwarding) and needs
//! no native toolkit. Security model: binds 127.0.0.1 only; every request needs a per-session random
//! token; the Host header must name the loopback address and port (DNS-rebinding defence); a present
//! Origin must be this server; responses are never cached or framed; the server only reads the index.
use kortex_core::{Error, Result};
use kortex_storage::graphview::{GraphView, route as graph_route};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    hash::{BuildHasher, Hasher},
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_HEADER: usize = 16 * 1024;
const MAX_BODY: usize = 512 * 1024;
/// With the page open, the tab pings every 15 s; this long without one means it was closed.
const TAB_GONE: Duration = Duration::from_secs(120);
const NEVER_OPENED: Duration = Duration::from_secs(15 * 60);

/// 256 bits from the OS-seeded hasher keys, mixed with process-local entropy and hashed.
fn token() -> String {
    let mut seed = Vec::with_capacity(64);
    for _ in 0..4 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        h.write_u32(std::process::id());
        seed.extend_from_slice(&h.finish().to_le_bytes());
    }
    let hex: String = seed.iter().map(|b| format!("{b:02x}")).collect();
    kortex_core::hash(&hex)
}
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hex = std::str::from_utf8(&b[i + 1..i + 3])
                    .ok()
                    .and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(v) => {
                        out.push(v);
                        i += 3;
                    }
                    None => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}
fn read_request(stream: &mut TcpStream) -> std::io::Result<Option<Request>> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
        if buf.len() > MAX_HEADER {
            return Ok(None);
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (
        first.next().unwrap_or("").to_owned(),
        first.next().unwrap_or("").to_owned(),
    );
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_owned()))
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if length > MAX_BODY {
        return Ok(None);
    }
    let mut body = buf[end + 4..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(None);
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(length);
    let (path, q) = target.split_once('?').unwrap_or((&target, ""));
    let query = q
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decode(k), decode(v))
        })
        .collect();
    Ok(Some(Request {
        method,
        path: decode(path),
        query,
        headers,
        body,
    }))
}
fn respond(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8], csp: bool) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nCross-Origin-Resource-Policy: same-origin\r\nConnection: close\r\n",
        body.len()
    );
    if csp {
        head.push_str("Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; img-src data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n");
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}
fn error(stream: &mut TcpStream, status: &str, code: &str, message: &str) {
    let body = json!({"error":{"code":code,"message":message}}).to_string();
    respond(
        stream,
        status,
        "application/json; charset=utf-8",
        body.as_bytes(),
        false,
    );
}

const INDEX: &str = include_str!("../../kortex-viewer/ui/index.html");
const APP_JS: &str = include_str!("../../kortex-viewer/ui/app.js");
const STYLE: &str = include_str!("../../kortex-viewer/ui/style.css");
const TOUR_JS: &str = include_str!("../../kortex-viewer/ui/tour.js");

fn handle(stream: &mut TcpStream, view: &Mutex<GraphView>, token: &str, port: u16, seen: &Seen) {
    let Ok(Some(req)) = read_request(stream) else {
        return error(
            stream,
            "400 Bad Request",
            "BAD_REQUEST",
            "malformed or oversized request",
        );
    };
    let allowed = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !req.headers.get("host").is_some_and(|h| allowed.contains(h)) {
        return error(
            stream,
            "403 Forbidden",
            "HOST_REFUSED",
            "unexpected Host header",
        );
    }
    if let Some(origin) = req.headers.get("origin")
        && !allowed.iter().any(|a| *origin == format!("http://{a}"))
    {
        return error(
            stream,
            "403 Forbidden",
            "ORIGIN_REFUSED",
            "cross-origin request refused",
        );
    }
    if req.path == "/favicon.ico" {
        return respond(stream, "204 No Content", "image/x-icon", b"", false);
    }
    if !req.query.get("k").is_some_and(|k| same(k, token)) {
        return error(
            stream,
            "401 Unauthorized",
            "TOKEN_REQUIRED",
            "open the exact URL printed by kortex view",
        );
    }
    seen.touch(req.path == "/api/ping" || req.path.starts_with("/api/"));
    if req.method == "GET" {
        match req.path.as_str() {
            "/" => {
                let page = INDEX
                    .replace("__KEY__", token)
                    .replace("__VERSION__", env!("CARGO_PKG_VERSION"));
                return respond(
                    stream,
                    "200 OK",
                    "text/html; charset=utf-8",
                    page.as_bytes(),
                    true,
                );
            }
            "/app.js" => {
                return respond(
                    stream,
                    "200 OK",
                    "text/javascript; charset=utf-8",
                    APP_JS.as_bytes(),
                    false,
                );
            }
            "/tour.js" => {
                return respond(
                    stream,
                    "200 OK",
                    "text/javascript; charset=utf-8",
                    TOUR_JS.as_bytes(),
                    false,
                );
            }
            "/style.css" => {
                return respond(
                    stream,
                    "200 OK",
                    "text/css; charset=utf-8",
                    STYLE.as_bytes(),
                    false,
                );
            }
            _ => {}
        }
    }
    let Ok(view) = view.lock() else {
        return error(
            stream,
            "500 Internal Server Error",
            "INTERNAL_STATE",
            "view lock poisoned",
        );
    };
    match graph_route(&view, &req.method, &req.path, &req.query, &req.body) {
        Ok(v) => respond(
            stream,
            "200 OK",
            "application/json; charset=utf-8",
            v.to_string().as_bytes(),
            false,
        ),
        Err(e) => {
            let status = match e.code {
                "NOT_FOUND" => "404 Not Found",
                "INVALID_INPUT" => "400 Bad Request",
                _ => "500 Internal Server Error",
            };
            error(stream, status, e.code, &e.message)
        }
    }
}

struct Seen {
    last: Mutex<Instant>,
    page_opened: AtomicBool,
}
impl Seen {
    fn touch(&self, api: bool) {
        if let Ok(mut t) = self.last.lock() {
            *t = Instant::now();
        }
        if api {
            self.page_opened.store(true, Ordering::Relaxed);
        }
    }
}

/// OS default browser, std only. Returns false when no opener could be started.
pub(crate) fn open_browser(url: &str) -> bool {
    use std::process::{Command, Stdio};
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else if cfg!(windows) {
        // rundll32 avoids cmd.exe quoting of '&' in URLs.
        let mut c = Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn().is_ok()
}

pub(crate) fn run(view: GraphView, port: u16, open: bool, json_output: bool) -> Result<()> {
    let listener =
        TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port))).map_err(|e| {
            Error::new(
                "EXPLORER_BIND",
                format!("cannot listen on 127.0.0.1:{port}: {e}"),
                1,
            )
        })?;
    let port = listener.local_addr()?.port();
    let token = token();
    let meta: Value = view.meta();
    let url = format!("http://127.0.0.1:{port}/?k={token}");
    if json_output {
        println!(
            "{}",
            json!({"mode":"browser","url":url,"repo":meta["name"],"files":meta["files"],"symbols":meta["symbols"]})
        );
    } else {
        println!("Kortex graph explorer: {url}");
        println!(
            "Loopback only; the link contains a private session token. It stops when the tab is closed or on Ctrl-C."
        );
    }
    let view = Mutex::new(view);
    let opened = open && open_browser(&url);
    if open && !opened {
        eprintln!("No default browser could be launched; open the URL above manually.");
    }
    let seen = Seen {
        last: Mutex::new(Instant::now()),
        page_opened: AtomicBool::new(false),
    };
    let stop = AtomicBool::new(false);
    listener.set_nonblocking(false)?;
    let wake = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    std::thread::scope(|scope| {
        // Watchdog: the accept loop blocks (no polling latency); this wakes it to exit when idle.
        scope.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(500));
                let idle = seen.last.lock().map(|t| t.elapsed()).unwrap_or_default();
                let limit = if seen.page_opened.load(Ordering::Relaxed) {
                    TAB_GONE
                } else {
                    NEVER_OPENED
                };
                if idle > limit {
                    stop.store(true, Ordering::Relaxed);
                    let _ = TcpStream::connect_timeout(&wake, Duration::from_secs(1));
                }
            }
        });
        while !stop.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let (view, token, seen) = (&view, token.as_str(), &seen);
                    scope.spawn(move || {
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
                        handle(&mut stream, view, token, port, seen);
                    });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    });
    Ok(())
}
