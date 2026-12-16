//! The browser explorer (`kortex view --browser`) against a real index and real sockets.
mod support;
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Child, Command, Stdio},
};

struct Server {
    child: Child,
    port: u16,
    token: String,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn kortex(root: &std::path::Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_kortex"));
    c.current_dir(root)
        .env("KORTEX_REGISTRY", root.join("registry.db"))
        // A native viewer must never be launched by tests, even if one is installed.
        .env("PATH", "")
        // Never launch a real desktop window from tests, even if one is built next to the binary.
        .env("KORTEX_VIEWER", root.join("no-such-viewer"));
    c
}
fn start(root: &std::path::Path) -> Server {
    let mut child = kortex(root)
        .args(["view", "--browser", "--no-open", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let v: Value = serde_json::from_str(&line).expect(&line);
    assert_eq!(v["mode"], "browser");
    let url = v["url"].as_str().unwrap();
    let rest = url.strip_prefix("http://127.0.0.1:").unwrap();
    let (port, token) = rest.split_once("/?k=").unwrap();
    Server {
        child,
        port: port.parse().unwrap(),
        token: token.to_owned(),
    }
}
fn http(
    port: u16,
    method: &str,
    target: &str,
    host: &str,
    extra: &str,
    body: &str,
) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        s,
        "{method} {target} HTTP/1.1\r\nHost: {host}\r\n{extra}Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let status = out.split(' ').nth(1).unwrap().parse().unwrap();
    (
        status,
        out.split_once("\r\n\r\n")
            .map_or(String::new(), |p| p.1.to_owned()),
    )
}
fn get(srv: &Server, path: &str, query: &str) -> Value {
    let (status, body) = http(
        srv.port,
        "GET",
        &format!("{path}?{query}&k={}", srv.token),
        &format!("127.0.0.1:{}", srv.port),
        "",
        "",
    );
    assert_eq!(status, 200, "{path}: {body}");
    serde_json::from_str(&body).unwrap()
}

#[test]
fn browser_explorer_loads_lazily_and_refuses_untrusted_requests() {
    let d = support::tempdir().unwrap();
    let root = d.path();
    fs::create_dir_all(root.join("pkg/core")).unwrap();
    fs::create_dir_all(root.join("pkg/app")).unwrap();
    fs::write(
        root.join("pkg/core/store.py"),
        "def open_store():\n    return 1\n\ndef unused():\n    pass\n",
    )
    .unwrap();
    fs::write(
        root.join("pkg/app/main.py"),
        "from pkg.core.store import open_store\n\ndef run():\n    return open_store()\n",
    )
    .unwrap();
    fs::write(
        root.join("README.md"),
        "# Project\n\nUses `open_store` from pkg/core/store.py.\n",
    )
    .unwrap();
    let out = kortex(root)
        .args(["index", ".", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    let srv = start(root);
    let host = format!("127.0.0.1:{}", srv.port);

    // Untrusted callers: no token, wrong token, foreign Host (DNS rebinding), foreign Origin.
    assert_eq!(http(srv.port, "GET", "/api/meta", &host, "", "").0, 401);
    assert_eq!(
        http(srv.port, "GET", "/api/meta?k=wrong", &host, "", "").0,
        401
    );
    let t = format!("/api/meta?k={}", srv.token);
    assert_eq!(http(srv.port, "GET", &t, "evil.example", "", "").0, 403);
    assert_eq!(
        http(
            srv.port,
            "GET",
            &t,
            &host,
            "Origin: http://evil.example\r\n",
            ""
        )
        .0,
        403
    );
    assert_eq!(http(srv.port, "GET", &t, &host, "", "").0, 200);

    // The page is served with a restrictive CSP and never cached.
    let mut raw = TcpStream::connect(("127.0.0.1", srv.port)).unwrap();
    write!(
        raw,
        "GET /?k={} HTTP/1.1\r\nHost: {host}\r\n\r\n",
        srv.token
    )
    .unwrap();
    let mut page = String::new();
    raw.read_to_string(&mut page).unwrap();
    assert!(page.contains("Content-Security-Policy: default-src 'none'"));
    assert!(
        page.contains("script-src 'self'"),
        "no inline script is ever allowed"
    );
    assert!(page.contains("Cache-Control: no-store"));
    assert!(page.contains("Kortex graph explorer"));

    // Lazy loading: the start view is the module tree, children come on demand.
    let meta = get(&srv, "/api/meta", "");
    assert!(meta["files"].as_u64().unwrap() >= 3);
    let start = get(&srv, "/api/start", "");
    let ids: Vec<_> = start["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        ids.contains(&"f:README.md".to_owned()),
        "top-level files stay visible: {ids:?}"
    );
    assert!(
        ids.iter().all(|i| !i.starts_with("s:")),
        "symbols must not be in the starter view"
    );
    let kids = get(&srv, "/api/children", "id=d%3Apkg%2Fcore");
    assert_eq!(kids["nodes"][0]["id"], "f:pkg/core/store.py");
    let syms = get(&srv, "/api/children", "id=f%3Apkg%2Fcore%2Fstore.py");
    let names: Vec<_> = syms["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["open_store", "unused"]);

    // Search reaches any node; locate gives the chain to open; detail carries a hash-checked preview.
    let found = get(&srv, "/api/search", "q=open_store");
    let target = found["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["t"] == "s")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let enc = target.replace(':', "%3A");
    let located = get(&srv, "/api/locate", &format!("id={enc}"));
    assert_eq!(
        located["open"].as_array().unwrap().last().unwrap(),
        "f:pkg/core/store.py"
    );
    let detail = get(&srv, "/api/node", &format!("id={enc}&source=1"));
    assert_eq!(detail["source"]["lines"][0], "def open_store():");
    assert!(
        detail["incoming"]
            .as_object()
            .unwrap()
            .values()
            .any(|n| n.as_u64().unwrap() >= 1),
        "{detail}"
    );
    let neighbours = get(&srv, "/api/neighbors", &format!("id={enc}"));
    assert!(
        neighbours["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["name"] == "run")
    );
    // Documentation relationships are visible from the code symbol.
    assert!(
        detail["documented_by"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["path"] == "README.md"),
        "{detail}"
    );

    // Links between visible nodes aggregate onto each endpoint's visible representative.
    let (status, links) = http(
        srv.port,
        "POST",
        &format!("/api/links?k={}", srv.token),
        &host,
        "",
        r#"{"ids":["d:pkg/core","f:pkg/app/main.py","f:README.md"]}"#,
    );
    assert_eq!(status, 200);
    let links: Value = serde_json::from_str(&links).unwrap();
    let edges = links["edges"].as_array().unwrap();
    assert!(
        edges
            .iter()
            .any(|e| e["a"] == "f:pkg/app/main.py" && e["b"] == "d:pkg/core"),
        "{links}"
    );
    assert!(
        edges
            .iter()
            .any(|e| e["a"] == "f:README.md" && e["b"] == "d:pkg/core"),
        "{links}"
    );
    // Unknown nodes and malformed bodies are clean errors, not panics.
    assert_eq!(
        http(
            srv.port,
            "GET",
            &format!("/api/children?id=d%3Anope&k={}", srv.token),
            &host,
            "",
            ""
        )
        .0,
        404
    );
    assert_eq!(
        http(
            srv.port,
            "POST",
            &format!("/api/links?k={}", srv.token),
            &host,
            "",
            "not json"
        )
        .0,
        400
    );
}

#[test]
fn view_falls_back_to_the_browser_when_the_desktop_app_is_unavailable() {
    let d = support::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("a.py"), "def f():\n    pass\n").unwrap();
    assert!(
        kortex(root)
            .args(["index", ".", "--json"])
            .output()
            .unwrap()
            .status
            .success()
    );
    // Default mode wants the desktop app; with PATH empty and none beside the test binary it
    // must say so and still open the graph in the browser explorer.
    let mut child = kortex(root)
        .args(["view", "--no-open"])
        .args(["--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // --no-open never tries the desktop app; run once more without it to see the fallback notice.
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(
        serde_json::from_str::<Value>(&line).expect(&line)["mode"],
        "browser"
    );
    let mut child = kortex(root)
        .args(["view", "--json"])
        .env("BROWSER", "true")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let _ = child.kill();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let _ = child.wait();
    assert_eq!(
        serde_json::from_str::<Value>(&line).expect(&line)["mode"],
        "browser"
    );
    assert!(
        err.contains("kortex-viewer) is not installed; opening the browser explorer instead"),
        "{err}"
    );
}

#[test]
fn an_index_from_before_the_overview_is_upgraded_once_and_then_opens_from_it() {
    let d = support::tempdir().unwrap();
    let root = d.path();
    fs::write(root.join("a.py"), "def f():\n    pass\n").unwrap();
    assert!(
        kortex(root)
            .args(["index", ".", "--json"])
            .output()
            .unwrap()
            .status
            .success()
    );
    // Simulate an older index by dropping the projection tables.
    let db = fs::read_dir(root.join(".kortex")).unwrap().count();
    assert!(db > 0);
    let conn = rusqlite::Connection::open(root.join(".kortex/index.db")).unwrap();
    conn.execute_batch(
        "DROP TABLE graph_file_edge; DROP TABLE graph_file; DROP TABLE graph_overview_meta;",
    )
    .unwrap();
    drop(conn);
    let mut child = kortex(root)
        .args(["view", "--browser", "--no-open", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let _ = child.kill();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let _ = child.wait();
    assert_eq!(
        serde_json::from_str::<Value>(&line).expect(&line)["mode"],
        "browser"
    );
    assert!(
        err.contains("Added the graph overview to this index"),
        "{err}"
    );
    // Second open needs no upgrade.
    let mut child = kortex(root)
        .args(["view", "--browser", "--no-open", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let _ = child.kill();
    let mut err = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err)
        .unwrap();
    let _ = child.wait();
    assert!(!err.contains("Added the graph overview"), "{err}");
}
