//! Print where the TypeScript/TSX grammar first reports a syntax error in each given file.
use tree_sitter::{Node, Parser};

fn walk(node: Node<'_>, source: &str, out: &mut Vec<String>) {
    if out.len() >= 3 {
        return;
    }
    if node.is_error() || node.is_missing() {
        let line = node.start_position().row;
        let text: String = source
            .lines()
            .nth(line)
            .unwrap_or("")
            .trim()
            .chars()
            .take(110)
            .collect();
        let bad: String = source[node.start_byte()..node.end_byte().min(node.start_byte() + 40)]
            .escape_debug()
            .to_string();
        out.push(format!(
            "  line {}: {} [{}] | {}",
            line + 1,
            if node.is_missing() {
                "MISSING "
            } else {
                "ERROR"
            }
            .to_owned()
                + node.kind(),
            bad,
            text
        ));
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.has_error() {
            walk(child, source, out);
        }
    }
}

fn main() {
    for path in std::env::args().skip(1) {
        let source = std::fs::read_to_string(&path).unwrap();
        let mut parser = Parser::new();
        let language = if path.ends_with(".tsx") {
            tree_sitter_typescript::LANGUAGE_TSX.into()
        } else {
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()
        };
        parser.set_language(&language).unwrap();
        let tree = parser.parse(&source, None).unwrap();
        let mut out = vec![];
        walk(tree.root_node(), &source, &mut out);
        println!("{path}");
        for line in out {
            println!("{line}");
        }
    }
}
