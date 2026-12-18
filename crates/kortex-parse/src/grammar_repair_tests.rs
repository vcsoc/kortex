//! Spellings the TypeScript grammar misreads are still parsed completely, and the facts keep the real names.
use super::*;

fn has_syntax_error(path: &str, source: &str) -> bool {
    parse("repo", path, "typescript", source)
        .unwrap()
        .diagnostics
        .iter()
        .any(|d| d.contains("syntax errors"))
}

#[test]
fn import_types_in_type_arguments_parse_without_syntax_errors() {
    let source = "vi.mock('./api', async (original) => {\n  const actual = await original<typeof import('./api')>();\n  return { ...actual };\n});\nconst x = foo<import(\"./m\").A.B, number>();\n";
    assert!(!has_syntax_error("a.test.ts", source));
    let file = parse("repo", "a.test.ts", "typescript", source).unwrap();
    // Names come from the real text, not the repaired copy.
    assert!(file.references.iter().any(|r| r.name == "original"));
    assert!(file.references.iter().any(|r| r.name == "foo"));
}

#[test]
fn a_variable_named_unique_is_an_identifier_but_unique_symbol_stays_a_type() {
    let source = "const unique = [...new Set(ids)];\nfor (let i = 0; i < unique.length; i++) out.push(unique[i]);\ndeclare const key: unique symbol;\n";
    assert!(!has_syntax_error("b.ts", source));
    let file = parse("repo", "b.ts", "typescript", source).unwrap();
    assert!(
        file.references.iter().any(|r| r.name == "unique"),
        "{:?}",
        file.references
    );
}

#[test]
fn jsx_text_with_a_bare_ampersand_parses_but_a_bitwise_and_is_untouched() {
    let jsx = "export const A = () => <h3>Linked resources & people</h3>;\n";
    assert!(!has_syntax_error("c.tsx", jsx));
    let bitwise = "const flags = mask & other;\n";
    assert!(!has_syntax_error("d.ts", bitwise));
    let file = parse("repo", "d.ts", "typescript", bitwise).unwrap();
    assert!(file.references.iter().any(|r| r.name == "mask"));
}

#[test]
fn genuinely_broken_source_is_still_reported() {
    assert!(has_syntax_error("e.ts", "const = = ;\nfunction (\n"));
}

#[test]
fn repair_keeps_every_byte_position() {
    let source = "const a = original<typeof import('./api')>(); const unique = 1; unique + 1;";
    let repaired = repair_for_grammar(source, false).unwrap();
    assert_eq!(repaired.len(), source.len());
    assert!(repaired.contains("uniquf"));
    assert!(!repaired.contains("import("));
}
