//! Print the references and diagnostics the parser extracts from one TypeScript file.
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let source = std::fs::read_to_string(&path).unwrap();
    let file = kortex_parse::parse("r", &path, "typescript", &source).unwrap();
    for r in &file.references {
        println!(
            "{:?} {} {:?} line {}",
            r.kind, r.name, r.qualifier, r.span.start_line
        );
    }
    println!("diagnostics: {:?}", file.diagnostics);
}
