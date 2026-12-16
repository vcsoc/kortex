use tree_sitter::{Language, Node, Parser};
fn lang(n: &str) -> Language {
    match n {
        "kt" => tree_sitter_kotlin_ng::LANGUAGE.into(),
        "swift" => tree_sitter_swift::LANGUAGE.into(),
        "scala" => tree_sitter_scala::LANGUAGE.into(),
        "lua" => tree_sitter_lua::LANGUAGE.into(),
        "sh" => tree_sitter_bash::LANGUAGE.into(),
        "dart" => tree_sitter_dart::LANGUAGE.into(),
        "zig" => tree_sitter_zig::LANGUAGE.into(),
        "sql" => tree_sitter_sequel::LANGUAGE.into(),
        "json" => tree_sitter_json::LANGUAGE.into(),
        "yaml" => tree_sitter_yaml::LANGUAGE.into(),
        "toml" => tree_sitter_toml_ng::LANGUAGE.into(),
        _ => panic!(),
    }
}
fn dump(n: Node, s: &str, d: usize, f: Option<&str>) {
    if !n.is_named() {
        return;
    }
    let t = if n.child_count() == 0 || n.byte_range().len() < 24 {
        format!(" {:?}", &s[n.byte_range()])
    } else {
        String::new()
    };
    println!(
        "{}{}{}{}",
        "  ".repeat(d),
        f.map(|f| format!("{f}: ")).unwrap_or_default(),
        n.kind(),
        t
    );
    let mut c = n.walk();
    for (i, ch) in n.children(&mut c).enumerate() {
        dump(ch, s, d + 1, n.field_name_for_child(i as u32));
    }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let s = std::fs::read_to_string(&a[1]).unwrap();
    let ext = a[1].rsplit('.').next().unwrap();
    let mut p = Parser::new();
    p.set_language(&lang(ext)).unwrap();
    let t = p.parse(&s, None).unwrap();
    dump(t.root_node(), &s, 0, None);
}
