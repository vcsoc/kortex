//! Real-grammar fixtures for Kotlin, Swift, Scala, Lua, Bash, Dart, Zig, SQL and config formats.
//! Sources are parsed and resolved only; nothing is executed.
use kortex_core::Snapshot;
use kortex_parse::parse;

fn resolve(files: &[(&str, &str, &str)]) -> Snapshot {
    let mut s = Snapshot {
        repo_id: "fixture".into(),
        files: files
            .iter()
            .map(|(path, lang, source)| parse("fixture", path, lang, source).unwrap())
            .collect(),
        ..Default::default()
    };
    s.edges = kortex_languages::resolve(&s, None);
    s
}
/// Resolution (`exact`/`unresolved`/...) of edges of `kind` between qualified names.
fn link(s: &Snapshot, kind: &str, from: &str, to: &str) -> Option<String> {
    let name = |id: &str| {
        s.files
            .iter()
            .flat_map(|f| &f.symbols)
            .find(|x| x.symbol_id == id)
            .map(|x| x.qualified_name.clone())
    };
    s.edges
        .iter()
        .find(|e| {
            e.kind == kind
                && name(&e.source_id).as_deref() == Some(from)
                && e.target_id.as_deref().and_then(name).as_deref() == Some(to)
        })
        .map(|e| e.resolution.clone())
}
fn symbols(s: &Snapshot, kind: &str) -> Vec<String> {
    s.files
        .iter()
        .flat_map(|f| &f.symbols)
        .filter(|x| x.kind == kind)
        .map(|x| x.qualified_name.clone())
        .collect()
}

#[test]
fn kotlin_packages_imports_objects_and_inheritance() {
    let s = resolve(&[
        (
            "util/Helper.kt",
            "kotlin",
            "package com.example.util\nobject Helper { fun run(): Int = 1 }\nfun top(): Int = 2\n",
        ),
        (
            "App.kt",
            "kotlin",
            "package com.example.app\nimport com.example.util.Helper\nimport com.example.util.top\nopen class Base\nclass Circle : Base() {\n fun area(): Int { return Helper.run() + top() }\n}\n",
        ),
    ]);
    let area = "com::example::app::Circle::area";
    assert_eq!(
        link(&s, "CALLS", area, "com::example::util::Helper::run").as_deref(),
        Some("exact")
    );
    assert_eq!(
        link(&s, "CALLS", area, "com::example::util::top").as_deref(),
        Some("exact")
    );
    assert_eq!(
        link(
            &s,
            "INHERITS",
            "com::example::app::Circle",
            "com::example::app::Base"
        )
        .as_deref(),
        Some("exact")
    );
}
#[test]
fn swift_protocol_conformance_and_global_functions() {
    let s = resolve(&[(
        "Shape.swift",
        "swift",
        "protocol Shape { func area() -> Double }\nclass Circle: Shape { func area() -> Double { return helper(1) } }\nfunc helper(_ x: Double) -> Double { return x }\n",
    )]);
    assert_eq!(
        link(&s, "CALLS", "Circle::area", "helper").as_deref(),
        Some("exact")
    );
    assert_eq!(
        link(&s, "IMPLEMENTS", "Circle", "Shape").as_deref(),
        Some("exact")
    );
    // Language primitives are not repository symbols and produce no USES_TYPE noise.
    assert!(s.files[0].references.iter().all(|r| r.name != "Double"));
}
#[test]
fn scala_traits_and_same_class_calls() {
    let s = resolve(&[(
        "Thing.scala",
        "scala",
        "package com.example\ntrait Shape { def area(): Double }\nclass Circle extends Shape { def area(): Double = helper(); def helper(): Double = 1.0 }\n",
    )]);
    assert_eq!(
        link(
            &s,
            "CALLS",
            "com::example::Circle::area",
            "com::example::Circle::helper"
        )
        .as_deref(),
        Some("exact")
    );
    assert_eq!(
        link(
            &s,
            "IMPLEMENTS",
            "com::example::Circle",
            "com::example::Shape"
        )
        .as_deref(),
        Some("exact")
    );
}
#[test]
fn path_imports_lua_bash_dart_zig() {
    let s = resolve(&[
        ("lib.sh", "bash", "build() { echo hi; }\n"),
        ("run.sh", "bash", "source ./lib.sh\ndeploy() { build; }\n"),
        ("util.zig", "zig", "pub fn run() void {}\n"),
        (
            "main.zig",
            "zig",
            "const util = @import(\"util.zig\");\npub fn main() void { util.run(); }\n",
        ),
        ("util.dart", "dart", "class B {}\nvoid helper() {}\n"),
        (
            "main.dart",
            "dart",
            "import 'util.dart';\nclass A extends B { void go() { helper(); } }\n",
        ),
        (
            "lib/util.lua",
            "lua",
            "local M = {}\nfunction M.run(x) return x end\nreturn M\n",
        ),
        (
            "main.lua",
            "lua",
            "local util = require(\"lib.util\")\nlocal function helper(a) return a end\nfunction top() helper(1) end\n",
        ),
    ]);
    assert_eq!(
        link(&s, "CALLS", "deploy", "build").as_deref(),
        Some("exact")
    );
    assert_eq!(link(&s, "CALLS", "main", "run").as_deref(), Some("exact"));
    assert_eq!(
        link(&s, "CALLS", "A::go", "helper").as_deref(),
        Some("exact")
    );
    assert_eq!(link(&s, "INHERITS", "A", "B").as_deref(), Some("exact"));
    assert_eq!(link(&s, "CALLS", "top", "helper").as_deref(), Some("exact"));
    // Every file-level import resolved to a real indexed file.
    for (from, to) in [
        ("run.sh", "lib.sh"),
        ("main.zig", "util.zig"),
        ("main.dart", "util.dart"),
        ("main.lua", "lib/util.lua"),
    ] {
        assert_eq!(
            link(&s, "IMPORTS", from, to).as_deref(),
            Some("exact"),
            "{from}"
        );
    }
}
#[test]
fn sql_tables_views_foreign_keys_and_writes() {
    let s = resolve(&[(
        "schema.sql",
        "sql",
        "CREATE TABLE users (id INT PRIMARY KEY);\nCREATE TABLE orders (id INT, user_id INT REFERENCES users(id));\nCREATE VIEW v AS SELECT 1 FROM users JOIN orders ON 1=1;\nINSERT INTO users VALUES (1);\n",
    )]);
    assert_eq!(symbols(&s, "table"), ["users", "orders"]);
    assert_eq!(link(&s, "READS", "v", "users").as_deref(), Some("exact"));
    assert_eq!(link(&s, "READS", "v", "orders").as_deref(), Some("exact"));
    assert_eq!(
        link(&s, "REFERENCES", "orders::user_id", "users").as_deref(),
        Some("exact")
    );
    assert!(
        s.files[0]
            .symbols
            .iter()
            .any(|x| x.kind == "column" && x.qualified_name == "orders::user_id")
    );
}
#[test]
fn config_formats_keep_structure_but_never_values() {
    let json = parse(
        "fixture",
        "package.json",
        "json",
        r#"{"name":"x","main":"src/index.js","token":"s3cr3t-value","scripts":{"run":"./run.sh"}}"#,
    )
    .unwrap();
    let yaml = parse(
        "fixture",
        "ci.yml",
        "yaml",
        "steps:\n  - run: ./scripts/build.sh\n",
    )
    .unwrap();
    let toml = parse(
        "fixture",
        "Cargo.toml",
        "toml",
        "[package]\nname = \"x\"\n[[bin]]\npath = \"src/main.rs\"\n",
    )
    .unwrap();
    for f in [&json, &yaml, &toml] {
        assert!(f.symbols.iter().any(|s| s.kind == "config_key"));
        let dump = serde_json::to_string(f).unwrap();
        assert!(!dump.contains("s3cr3t-value"), "secret leaked into facts");
    }
    assert!(
        json.symbols
            .iter()
            .any(|s| s.qualified_name == "scripts::run")
    );
    assert!(toml.symbols.iter().any(|s| s.qualified_name == "bin::path"));
    let configures = |f: &kortex_core::ParsedFile| -> Vec<String> {
        f.references
            .iter()
            .filter(|r| r.kind == "CONFIGURES")
            .map(|r| r.name.clone())
            .collect()
    };
    assert_eq!(configures(&json), ["src/index.js", "./run.sh"]);
    assert_eq!(configures(&yaml), ["./scripts/build.sh"]);
    assert_eq!(configures(&toml), ["src/main.rs"]);
}
