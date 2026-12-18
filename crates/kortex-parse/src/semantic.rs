//! AST-only value/type facts. Receiver types are deliberately not inferred.
use super::Sink;
use super::{join, span, split_name, text};
use kortex_core::{ParsedFile, Reference, Result, Symbol, hash, id};
use serde_json::json;
use tree_sitter::Node;

pub(super) fn visibility(n: Node<'_>, source: &str, language: &str, name: &str) -> &'static str {
    let mut c = n.walk();
    for child in n.named_children(&mut c) {
        if matches!(
            child.kind(),
            "accessibility_modifier" | "visibility_modifier"
        ) {
            return match text(child, source) {
                "public" | "pub" => "public",
                "private" => "private",
                "protected" => "protected",
                _ => "restricted",
            };
        }
    }
    if language == "go" {
        return if name.chars().next().is_some_and(char::is_uppercase) {
            "public"
        } else {
            "private"
        };
    }
    if name.starts_with('#') {
        return "private";
    }
    "unknown"
}
pub(super) fn declaration_scope<'a>(n: Node<'a>, language: &str) -> Node<'a> {
    enclosing_scope(n, language, false)
}
fn enclosing_scope<'a>(n: Node<'a>, language: &str, parameter: bool) -> Node<'a> {
    let mut p = n;
    let mut function_scoped = parameter;
    let mut ancestor = Some(n);
    while let Some(a) = ancestor {
        if language != "python" && a.kind() == "variable_declaration" {
            function_scoped = true;
            break;
        }
        if matches!(a.kind(), "block" | "statement_block") {
            break;
        }
        ancestor = a.parent();
    }
    while let Some(parent) = p.parent() {
        p = parent;
        if matches!(
            p.kind(),
            "function_item"
                | "function_definition"
                | "function_declaration"
                | "method_definition"
                | "method_declaration"
                | "arrow_function"
                | "function_expression"
                | "closure_expression"
                | "lambda"
        ) || (!function_scoped
            && language != "python"
            && matches!(
                p.kind(),
                "block"
                    | "statement_block"
                    | "for_statement"
                    | "for_expression"
                    | "for_in_statement"
                    | "catch_clause"
            ))
            || p.parent().is_none()
        {
            break;
        }
    }
    p
}

fn parameter(n: Node<'_>) -> bool {
    let mut p = Some(n);
    while let Some(a) = p {
        if a.kind().contains("parameter") {
            return true;
        }
        if matches!(
            a.kind(),
            "block" | "statement_block" | "assignment" | "let_declaration" | "variable_declarator"
        ) {
            break;
        }
        p = a.parent();
    }
    false
}

fn add_symbol(
    n: Node<'_>,
    source: &str,
    file: &mut Sink,
    owner: &str,
    kind: &str,
    binding: bool,
) -> Result<()> {
    let name = text(n, source);
    let Some(parent) = file.symbols.iter().find(|s| s.symbol_id == owner) else {
        return Ok(());
    };
    let prefix = if parent.kind == "file" {
        ""
    } else {
        &parent.qualified_name
    };
    let qualified = join(prefix, name);
    let repo = parent.repo_id.clone();
    let is_parameter = parameter(n);
    let scope = enclosing_scope(n, &file.language, is_parameter);
    // Python assignment rebinds a function/module name rather than introducing a new lexical name.
    if file.language == "python"
        && file.symbols.iter().any(|s| {
            s.name == name
                && s.owner_id.as_deref() == Some(owner)
                && s.attributes["binding"] == true
                && s.attributes["scope_start"].as_u64() == Some(scope.start_byte() as u64)
                && s.attributes["scope_end"].as_u64() == Some(scope.end_byte() as u64)
        })
    {
        return Ok(());
    }
    if file.symbols.iter().any(|s| {
        s.attributes["name_start"].as_u64() == Some(n.start_byte() as u64)
            && s.attributes["name_end"].as_u64() == Some(n.end_byte() as u64)
    }) {
        return Ok(());
    }
    let ordinal = file
        .symbols
        .iter()
        .filter(|s| s.qualified_name == qualified && s.kind == kind)
        .count()
        .to_string();
    let symbol_id = kortex_core::short_id(&[
        &repo,
        &file.language,
        &file.path,
        kind,
        &qualified,
        &ordinal,
    ]);
    let mut declaration = n;
    if let Some(p) = n.parent() {
        declaration = p;
    }
    let exported = super::exported(declaration, source).0;
    let visibility = visibility(declaration, source, &file.language, name);
    file.symbol(Symbol {
        symbol_revision_id: id(&[&symbol_id, &hash(text(declaration, source))]),
        symbol_id, repo_id: repo, kind: kind.into(), language: file.language.clone(), name: name.into(),
        qualified_name: qualified, file_path: file.path.clone(), span: span(n),
        signature: text(declaration, source).chars().take(2048).collect(),
        visibility: visibility.into(),
        attributes: json!({"name_start": n.start_byte(), "name_end": n.end_byte(),
            "binding": binding, "parameter": is_parameter, "scope_start": scope.start_byte(),
            "scope_end": scope.end_byte(), "exported": exported,
            "syntax_error": declaration.has_error(), "source_snippet": text(declaration, source).chars().take(512).collect::<String>()}),
        content_hash: hash(text(declaration, source)), doc_comment: None, owner_id: Some(owner.into()),
    })?;
    Ok(())
}

pub(super) fn binding(n: Node<'_>, source: &str, file: &mut Sink, owner: &str) -> Result<()> {
    let mut stack = vec![n];
    let mut visited = 0;
    while let Some(n) = stack.pop() {
        file.checkpoint()?;
        visited += 1;
        if visited > 4096 {
            file.extraction_limit("binding expansion limit reached")?;
            break;
        }
        if matches!(
            n.kind(),
            "identifier"
                | "pattern_identifier"
                | "shorthand_field_identifier"
                | "shorthand_property_identifier_pattern"
        ) {
            let kind = if file.language == "python"
                && file
                    .symbols
                    .iter()
                    .any(|s| s.symbol_id == owner && s.kind == "class")
            {
                "property"
            } else {
                "variable"
            };
            add_symbol(n, source, file, owner, kind, true)?;
        } else if n.kind().contains("pattern")
            || matches!(n.kind(), "expression_list" | "tuple" | "list")
        {
            let mut c = n.walk();
            for child in n.named_children(&mut c) {
                // Object-pattern keys are not bindings; the value/alias is.
                if (n.kind() == "pair_pattern" && n.child_by_field_name("key") == Some(child))
                    || (matches!(n.kind(), "assignment_pattern" | "object_assignment_pattern")
                        && n.child_by_field_name("left") != Some(child))
                {
                    continue;
                }
                file.pending_expansion(
                    visited,
                    stack.len().saturating_add(1),
                    4096,
                    "binding expansion limit reached",
                )?;
                stack.push(child);
            }
        }
    }
    Ok(())
}

pub(super) fn members(n: Node<'_>, source: &str, file: &mut Sink, owner: &str) -> Result<()> {
    if matches!(n.kind(), "global_statement" | "nonlocal_statement") {
        if let Some(i) = file.symbols.iter().position(|s| s.symbol_id == owner) {
            if !file.symbols[i].attributes["unsupported_bindings"].is_array() {
                file.attribute(i, "unsupported_bindings", json!([]))?;
            }
            let mut c = n.walk();
            for name in n
                .named_children(&mut c)
                .filter(|child| child.kind() == "identifier")
            {
                file.append_attribute(i, "unsupported_bindings", json!(text(name, source)))?;
            }
        }
        return Ok(());
    }
    if matches!(
        n.kind(),
        "type_parameter"
            | "type_parameter_declaration"
            | "constrained_type_parameter"
            | "optional_type_parameter"
    ) {
        if let Some(i) = file.symbols.iter().position(|s| s.symbol_id == owner) {
            if !file.symbols[i].attributes["type_bindings"].is_array() {
                file.attribute(i, "type_bindings", json!([]))?;
            }
            let mut c = n.walk();
            for name in n
                .named_children(&mut c)
                .filter(|child| n.child_by_field_name("name") == Some(*child))
            {
                file.append_attribute(i, "type_bindings", json!(text(name, source)))?;
            }
        }
        return Ok(());
    }
    let kind = match n.kind() {
        "field_declaration" => "field",
        "public_field_definition" | "field_definition" | "property_signature" => "property",
        "const_spec" => "constant",
        _ => return Ok(()),
    };
    let mut c = n.walk();
    for child in n.named_children(&mut c) {
        if (n.child_by_field_name("name") == Some(child)
            || (n.kind() == "field_definition" && n.child_by_field_name("property") == Some(child))
            || (file.language == "go" && matches!(child.kind(), "identifier" | "field_identifier")))
            && matches!(
                child.kind(),
                "identifier"
                    | "field_identifier"
                    | "property_identifier"
                    | "private_property_identifier"
            )
        {
            add_symbol(child, source, file, owner, kind, kind == "constant")?;
        }
    }
    Ok(())
}

fn import_or_metadata(n: Node<'_>) -> bool {
    matches!(
        n.kind(),
        "use_declaration"
            | "import_statement"
            | "import_from_statement"
            | "import_declaration"
            | "import_spec"
            | "package_clause"
            | "attribute_item"
            | "inner_attribute_item"
            | "macro_invocation"
            | "global_statement"
            | "nonlocal_statement"
    )
}
fn aggregate(n: Node<'_>) -> bool {
    matches!(
        n.kind(),
        "scoped_identifier"
            | "scoped_type_identifier"
            | "member_expression"
            | "attribute"
            | "selector_expression"
            | "field_expression"
            | "qualified_type"
            | "nested_type_identifier"
    )
}
fn type_context(n: Node<'_>) -> bool {
    if matches!(
        n.kind(),
        "type_identifier" | "scoped_type_identifier" | "qualified_type" | "nested_type_identifier"
    ) {
        return true;
    }
    let mut child = n;
    while let Some(parent) = child.parent() {
        if parent.kind() == "type_query" {
            return false;
        }
        if matches!(
            parent.kind(),
            "type_annotation"
                | "type_arguments"
                | "type"
                | "generic_type"
                | "trait_bounds"
                | "type_bound"
        ) || parent.child_by_field_name("type") == Some(child)
            || parent.child_by_field_name("return_type") == Some(child)
        {
            return true;
        }
        if matches!(
            parent.kind(),
            "block"
                | "statement_block"
                | "call"
                | "call_expression"
                | "assignment"
                | "expression_statement"
        ) {
            break;
        }
        child = parent;
    }
    false
}
fn ignored_name(n: Node<'_>, file: &ParsedFile) -> bool {
    if file.symbols.iter().any(|s| {
        s.attributes["name_start"].as_u64() == Some(n.start_byte() as u64)
            && s.attributes["name_end"].as_u64() == Some(n.end_byte() as u64)
    }) {
        return true;
    }
    let Some(p) = n.parent() else {
        return true;
    };
    if matches!(
        p.kind(),
        "type_parameter"
            | "type_parameter_declaration"
            | "constrained_type_parameter"
            | "optional_type_parameter"
    ) && p.child_by_field_name("name") == Some(n)
    {
        return true;
    }
    if matches!(
        p.kind(),
        "lifetime_parameter" | "label" | "break_statement" | "continue_statement"
    ) {
        return true;
    }
    if matches!(p.kind(), "pair" | "pair_pattern") && p.child_by_field_name("key") == Some(n) {
        return true;
    }
    // Reassignments in Python/JS are writes, not new read references on their LHS.
    if matches!(p.kind(), "assignment" | "assignment_expression")
        && p.child_by_field_name("left") == Some(n)
    {
        return true;
    }
    false
}

pub(super) fn mutation(n: Node<'_>, source: &str, file: &mut Sink, owner: &str) -> Result<()> {
    if let Some(left) = n.child_by_field_name("left")
        && left.kind() == "identifier"
    {
        let scope = declaration_scope(n, &file.language);
        if let Some(i) = file.symbols.iter().position(|s| s.symbol_id == owner) {
            file.append_attribute(i, "mutated_bindings", json!({"name": text(left, source), "start": n.start_byte(), "end": scope.end_byte()}))?;
        }
    }
    Ok(())
}
pub(super) fn unknown_receiver(file: &mut Sink, owner: &str, start_byte: usize) -> Result<()> {
    if let Some(i) = file.symbols.iter().position(|s| s.symbol_id == owner) {
        file.append_attribute(i, "runtime_receiver_sites", json!(start_byte))?;
    }
    Ok(())
}
pub(super) fn reference(n: Node<'_>, source: &str, file: &mut Sink, owner: &str) -> Result<()> {
    if !aggregate(n)
        && !matches!(
            n.kind(),
            "identifier"
                | "type_identifier"
                | "field_identifier"
                | "property_identifier"
                | "shorthand_property_identifier"
                | "shorthand_field_identifier"
        )
    {
        return Ok(());
    }
    if ignored_name(n, file) {
        return Ok(());
    }
    let is_type = type_context(n);
    let mut child = n;
    let mut callee_part = true;
    // Only a node that IS the callee of a call is skipped (the call itself is recorded as CALLS).
    // Identifiers anywhere deeper, such as the arguments of `a(b).c()`, are ordinary references.
    let mut first = true;
    let mut crossed = false;
    while let Some(p) = child.parent() {
        if matches!(
            p.kind(),
            "lambda" | "closure_expression" | "arrow_function" | "function_expression"
        ) {
            callee_part = false;
        }
        if import_or_metadata(p) {
            return Ok(());
        }
        // Crossing an argument list, a function body, a literal or an index means the identifier is a
        // value in its own right, not a segment of the dotted name above it.
        if matches!(
            p.kind(),
            "arguments"
                | "argument_list"
                | "call_expression"
                | "call"
                | "arrow_function"
                | "function_expression"
                | "function"
                | "statement_block"
                | "block"
                | "object"
                | "array"
                | "parenthesized_expression"
                | "subscript_expression"
                | "index_expression"
                | "template_substitution"
                | "jsx_expression"
        ) {
            crossed = true;
        }
        if aggregate(p) && !crossed {
            return Ok(());
        } // the complete qualified name is emitted once
        if !is_type
            && callee_part
            && first
            && matches!(p.kind(), "call" | "call_expression")
            && p.child_by_field_name("function") == Some(child)
        {
            return Ok(());
        }
        first = false;
        if p.kind() == "lifetime" {
            return Ok(());
        }
        child = p;
    }
    // JSX intrinsic elements (`<div>`) and attribute names (`style=`, `onClick=`) name no declaration.
    if matches!(file.language.as_str(), "typescript" | "javascript")
        && let Some(p) = n.parent()
    {
        if p.kind() == "jsx_attribute" && p.named_child(0) == Some(n) {
            return Ok(());
        }
        if matches!(
            p.kind(),
            "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element"
        ) && p.child_by_field_name("name") == Some(n)
            && text(n, source)
                .chars()
                .next()
                .is_some_and(char::is_lowercase)
        {
            return Ok(());
        }
    }
    let full = text(n, source);
    if full.contains(['(', ')', '[', ']', ' ', '\n', '?']) {
        return Ok(());
    }
    let (qualifier, name) = split_name(full);
    if name.is_empty() {
        return Ok(());
    }
    if file.language == "rust" && n.kind() == "field_expression" {
        unknown_receiver(file, owner, n.start_byte())?;
    }
    file.reference(Reference {
        source_id: owner.into(),
        name: name.into(),
        qualifier: qualifier.map(str::to_owned),
        span: span(n),
        kind: if is_type { "USES_TYPE" } else { "REFERENCES" }.into(),
    })?;
    Ok(())
}
