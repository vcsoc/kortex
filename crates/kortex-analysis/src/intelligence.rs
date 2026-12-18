//! Conservative framework adapters. Syntax trees + verified indexed source, never names alone.
use crate::{Service, boolean, number};
use kortex_core::{Error, ParsedFile, RequestControl, Result, Symbol, hash, id};
use kortex_graph::{Direction, Limits};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use tree_sitter::{Node, ParseOptions, Parser};

fn text<'a>(node: Node<'_>, source: &'a str) -> &'a str {
    &source[node.byte_range()]
}
fn literal(node: Node<'_>, source: &str) -> Option<String> {
    if !matches!(node.kind(), "string" | "string_literal") {
        return None;
    }
    let s = text(node, source);
    let quote = s.as_bytes().first().copied()?;
    if !matches!(quote, b'\'' | b'"') || s.len() < 2 || s.as_bytes().last() != Some(&quote) {
        return None;
    }
    let inner = &s[1..s.len() - 1];
    if inner.contains(['\\', '\n', '\r', '\0'])
        || inner.contains("${")
        || inner.contains(quote as char)
    {
        return None;
    }
    Some(inner.into())
}
fn children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut c = node.walk();
    node.named_children(&mut c).collect()
}
/// Whether the index facts say a file could register or mount routes. Decided without reading the
/// file: Python needs a `fastapi`/`flask` import (or an `include_router`/`register_blueprint` call
/// that mounts a router defined elsewhere); JavaScript/TypeScript needs an `express` import, a
/// CommonJS `require`, or a `@nestjs/common` import.
fn is_candidate(file: &ParsedFile) -> bool {
    let imports_module = |roots: &[&str]| {
        file.imports.iter().any(|i| {
            roots.iter().any(|r| {
                i.module == *r || i.module.strip_prefix(r).is_some_and(|t| t.starts_with('.'))
            })
        })
    };
    match file.language.as_str() {
        "python" => {
            imports_module(&["fastapi", "flask"])
                || file
                    .references
                    .iter()
                    .any(|r| matches!(r.name.as_str(), "include_router" | "register_blueprint"))
        }
        "javascript" | "typescript" => {
            imports_module(&["express", "@nestjs/common"])
                || file.references.iter().any(|r| r.name == "require")
        }
        _ => false,
    }
}
fn nodes<'a>(root: Node<'a>, control: &RequestControl) -> Result<Vec<Node<'a>>> {
    let mut stack = vec![(root, 0)];
    let mut out = vec![];
    while let Some((n, depth)) = stack.pop() {
        control.check()?;
        if depth > 256 || out.len() >= 200_000 {
            return Err(Error::new("QUERY_LIMIT", "route AST bounds exceeded", 7));
        }
        out.push(n);
        stack.extend(children(n).into_iter().rev().map(|n| (n, depth + 1)));
    }
    Ok(out)
}
fn method(value: &str) -> Option<&'static str> {
    Some(match value {
        "get" => "GET",
        "post" => "POST",
        "put" => "PUT",
        "patch" => "PATCH",
        "delete" => "DELETE",
        "options" => "OPTIONS",
        "head" => "HEAD",
        _ => return None,
    })
}
struct Adapter<'a> {
    file: &'a ParsedFile,
    source: &'a str,
    control: &'a RequestControl,
    factories: BTreeMap<String, String>,
    factory_positions: BTreeMap<String, usize>,
    apps: BTreeMap<String, String>,
    app_positions: BTreeMap<String, usize>,
    bindings: BTreeMap<String, usize>,
    /// Bindings outside function and class bodies: what a module-level decorator can see.
    module_bindings: BTreeMap<String, usize>,
    /// Factory keys in `factories` that build a router/blueprint rather than an application.
    router_factories: BTreeSet<String>,
    /// Module-level routers/blueprints; the prefix is None when it is not a static string.
    routers: BTreeMap<String, Option<String>>,
    /// Module-level string constants, so `prefix=API_PREFIX` can be resolved.
    consts: BTreeMap<String, String>,
}
impl Adapter<'_> {
    fn factory(&mut self, key: String, framework: &str, router: bool, position: usize) {
        if router {
            self.router_factories.insert(key.clone());
        }
        self.factory_positions.insert(key.clone(), position);
        self.factories.insert(key, framework.into());
    }
    /// A keyword argument's static string value: `Some(Some(v))` literal or known constant,
    /// `Some(None)` present but dynamic, `None` absent.
    fn keyword_string(&self, call: Node<'_>, key: &str) -> Option<Option<String>> {
        let args = call.child_by_field_name("arguments").map(children)?;
        let kw = args.into_iter().find(|a| {
            a.kind() == "keyword_argument"
                && a.child_by_field_name("name")
                    .is_some_and(|n| text(n, self.source) == key)
        })?;
        let value = kw.child_by_field_name("value")?;
        Some(literal(value, self.source).or_else(|| {
            (value.kind() == "identifier")
                .then(|| self.consts.get(text(value, self.source)).cloned())
                .flatten()
        }))
    }
    fn bind(&mut self, name: &str) {
        self.bind_scoped(false, name);
    }
    fn bind_scoped(&mut self, function_local: bool, name: &str) {
        *self.bindings.entry(name.into()).or_default() += 1;
        if !function_local {
            *self.module_bindings.entry(name.into()).or_default() += 1;
        }
    }
    fn imports(&mut self, root: Node<'_>) -> Result<()> {
        for n in children(root) {
            self.control.check()?;
            if n.kind() == "import_from_statement" {
                let Some(module) = n.child_by_field_name("module_name") else {
                    continue;
                };
                let module = text(module, self.source);
                for item in children(n)
                    .into_iter()
                    .filter(|x| *x != n.child_by_field_name("module_name").unwrap())
                {
                    let original = item.child_by_field_name("name").unwrap_or(item);
                    let local = item.child_by_field_name("alias").unwrap_or(original);
                    let factory = match (module, text(original, self.source)) {
                        ("fastapi" | "fastapi.applications", "FastAPI") => Some(("fastapi", false)),
                        ("fastapi" | "fastapi.routing", "APIRouter") => Some(("fastapi", true)),
                        ("flask", "Flask") => Some(("flask", false)),
                        ("flask" | "flask.blueprints", "Blueprint") => Some(("flask", true)),
                        _ => None,
                    };
                    self.bind(text(local, self.source));
                    if let Some((f, router)) = factory {
                        self.factory(text(local, self.source).into(), f, router, n.start_byte());
                    }
                }
            } else if n.kind() == "import_statement" && self.file.language == "python" {
                for item in children(n) {
                    let original = item.child_by_field_name("name").unwrap_or(item);
                    let local = item.child_by_field_name("alias").unwrap_or(original);
                    let module = text(original, self.source);
                    let alias = text(local, self.source);
                    let constructors: &[(&str, bool)] = match module {
                        "fastapi" => &[("FastAPI", false), ("APIRouter", true)],
                        "flask" => &[("Flask", false), ("Blueprint", true)],
                        _ => &[],
                    };
                    self.bind(alias);
                    for (c, router) in constructors {
                        self.factory(format!("{alias}.{c}"), module, *router, n.start_byte());
                    }
                }
            } else if n.kind() == "import_statement" {
                let module = n
                    .child_by_field_name("source")
                    .and_then(|s| literal(s, self.source));
                if let Some(clause) = children(n)
                    .into_iter()
                    .find(|n| n.kind() == "import_clause")
                {
                    for part in children(clause) {
                        if part.kind() == "identifier" {
                            let name = text(part, self.source);
                            self.bind(name);
                            if module.as_deref() == Some("express") {
                                self.factory(name.into(), "express", false, 0);
                                self.factory(format!("{name}.Router"), "express", true, 0);
                            }
                        } else if part.kind() == "namespace_import" {
                            for name in children(part)
                                .into_iter()
                                .filter(|n| n.kind() == "identifier")
                            {
                                let name = text(name, self.source);
                                self.bind(name);
                                if module.as_deref() == Some("express") {
                                    self.factory(name.into(), "express", false, 0);
                                    self.factory(format!("{name}.Router"), "express", true, 0);
                                }
                            }
                        } else {
                            for named in children(part) {
                                let original = named.child_by_field_name("name").unwrap_or(named);
                                let name = named
                                    .child_by_field_name("alias")
                                    .or_else(|| named.child_by_field_name("name"))
                                    .unwrap_or(named);
                                if name.kind() == "identifier" {
                                    self.bind(text(name, self.source));
                                    if module.as_deref() == Some("express")
                                        && text(original, self.source) == "Router"
                                    {
                                        self.factory(
                                            text(name, self.source).into(),
                                            "express",
                                            true,
                                            0,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
    fn collect_bindings(&mut self, all: &[Node<'_>]) -> Result<()> {
        for n in all {
            self.control.check()?;
            // A binding made inside a function or class body cannot rebind a module-level name.
            let local = in_function_scope(
                if matches!(
                    n.kind(),
                    "function_definition"
                        | "function_declaration"
                        | "class_definition"
                        | "class_declaration"
                ) {
                    n.parent().unwrap_or(*n)
                } else {
                    *n
                },
            );
            if n.kind() == "delete_statement" {
                for name in children(*n)
                    .into_iter()
                    .filter(|n| n.kind() == "identifier")
                {
                    self.bind_scoped(local, text(name, self.source));
                }
            }
            if matches!(n.kind(), "import_statement" | "import_from_statement")
                && n.parent()
                    .is_some_and(|p| !matches!(p.kind(), "module" | "program"))
            {
                // Any nested import binding is conservatively treated as shadowing.
                for item in children(*n) {
                    let name = item
                        .child_by_field_name("alias")
                        .or_else(|| item.child_by_field_name("name"))
                        .unwrap_or(item);
                    if name.kind() == "identifier" {
                        self.bind_scoped(local, text(name, self.source));
                    }
                }
            }
            if matches!(
                n.kind(),
                "assignment"
                    | "augmented_assignment"
                    | "named_expression"
                    | "assignment_expression"
                    | "augmented_assignment_expression"
                    | "variable_declarator"
                    | "for_statement"
                    | "for_in_statement"
                    | "as_pattern"
            ) && let Some(left) = n
                .child_by_field_name("left")
                .or_else(|| n.child_by_field_name("name"))
                .or_else(|| n.child_by_field_name("alias"))
            {
                for part in std::iter::once(left).chain(children(left)) {
                    if part.kind() == "identifier" {
                        self.bind_scoped(local, text(part, self.source));
                    }
                }
            }
            if matches!(
                n.kind(),
                "parameters" | "formal_parameters" | "lambda_parameters"
            ) {
                for p in children(*n) {
                    let name = if p.kind() == "identifier" {
                        Some(p)
                    } else {
                        p.child_by_field_name("name")
                            .or_else(|| p.child_by_field_name("pattern"))
                    };
                    if let Some(name) = name {
                        self.bind_scoped(local, text(name, self.source));
                    } else {
                        for name in children(p).into_iter().filter(|n| n.kind() == "identifier") {
                            self.bind_scoped(local, text(name, self.source));
                        }
                    }
                }
            }
            if matches!(
                n.kind(),
                "function_definition"
                    | "function_declaration"
                    | "class_definition"
                    | "class_declaration"
            ) && let Some(name) = n.child_by_field_name("name")
            {
                self.bind_scoped(local, text(name, self.source));
            }
        }
        Ok(())
    }
    fn applications(&mut self, root: Node<'_>) -> Result<()> {
        // Only module-level assignments prove the receiver binding; nested construction is unsupported.
        let statements = children(root)
            .into_iter()
            .flat_map(|n| {
                if matches!(
                    n.kind(),
                    "expression_statement" | "lexical_declaration" | "variable_declaration"
                ) {
                    children(n)
                } else {
                    vec![n]
                }
            })
            .collect::<Vec<_>>();
        // Explicit CommonJS factory; require must itself be unshadowed.
        if self.bindings.get("require").copied().unwrap_or(0) == 0 {
            for n in &statements {
                self.control.check()?;
                if n.kind() != "variable_declarator" {
                    continue;
                }
                let Some(name) = n.child_by_field_name("name") else {
                    continue;
                };
                let Some(value) = n.child_by_field_name("value") else {
                    continue;
                };
                if value.kind() != "call_expression" {
                    continue;
                }
                if value
                    .child_by_field_name("function")
                    .is_none_or(|f| text(f, self.source) != "require")
                {
                    continue;
                }
                let args = value
                    .child_by_field_name("arguments")
                    .map(children)
                    .unwrap_or_default();
                if args.len() == 1
                    && literal(args[0], self.source).as_deref() == Some("express")
                    && self.module_bindings.get(text(name, self.source)) == Some(&1)
                {
                    let name = text(name, self.source).to_owned();
                    self.factory(format!("{name}.Router"), "express", true, n.start_byte());
                    self.factory(name, "express", false, n.start_byte());
                }
            }
        }
        // Module-level string constants (`PREFIX = "/api"`), used to resolve router prefixes.
        for n in &statements {
            if !matches!(n.kind(), "assignment" | "variable_declarator") {
                continue;
            }
            let (Some(name), Some(value)) = (
                n.child_by_field_name("left")
                    .or_else(|| n.child_by_field_name("name")),
                n.child_by_field_name("right")
                    .or_else(|| n.child_by_field_name("value")),
            ) else {
                continue;
            };
            if name.kind() == "identifier"
                && self.module_bindings.get(text(name, self.source)) == Some(&1)
                && let Some(v) = literal(value, self.source)
            {
                self.consts.insert(text(name, self.source).into(), v);
            }
        }
        for n in statements {
            self.control.check()?;
            if !matches!(n.kind(), "assignment" | "variable_declarator") {
                continue;
            }
            let Some(name) = n
                .child_by_field_name("left")
                .or_else(|| n.child_by_field_name("name"))
            else {
                continue;
            };
            if name.kind() != "identifier"
                || self.module_bindings.get(text(name, self.source)) != Some(&1)
            {
                continue;
            }
            let Some(value) = n
                .child_by_field_name("right")
                .or_else(|| n.child_by_field_name("value"))
            else {
                continue;
            };
            if !matches!(value.kind(), "call" | "call_expression") {
                continue;
            }
            let Some(function) = value.child_by_field_name("function") else {
                continue;
            };
            let full = text(function, self.source);
            let base = full.split('.').next().unwrap_or(full);
            if self.module_bindings.get(base) != Some(&1) {
                continue;
            }
            if let Some(framework) = self.factories.get(full)
                && self
                    .factory_positions
                    .get(full)
                    .is_some_and(|position| *position < n.start_byte())
            {
                let framework = framework.clone();
                if self.router_factories.contains(full) {
                    let prefix = match framework.as_str() {
                        "fastapi" => self.keyword_string(value, "prefix"),
                        "flask" => self.keyword_string(value, "url_prefix"),
                        _ => None,
                    };
                    self.routers.insert(
                        text(name, self.source).into(),
                        prefix.unwrap_or(Some(String::new())),
                    );
                }
                self.apps.insert(text(name, self.source).into(), framework);
                self.app_positions
                    .insert(text(name, self.source).into(), n.start_byte());
            }
        }
        Ok(())
    }
}
/// Where a registration sits in its file.
#[derive(Clone, Debug)]
struct Loc {
    line: usize,
    column: usize,
    start: usize,
    end: usize,
}
fn loc(node: Node<'_>) -> Loc {
    let p = node.start_position();
    Loc {
        line: p.row + 1,
        column: p.column + 1,
        start: node.start_byte(),
        end: node.end_byte(),
    }
}
fn location_json(path: &str, l: &Loc) -> Value {
    json!({"path":path,"line":l.line,"column":l.column,"start_byte":l.start,"end_byte":l.end})
}
fn location(file: &ParsedFile, node: Node<'_>) -> Value {
    location_json(&file.path, &loc(node))
}

/// One decorator/call registration found in a file, before router mounts are composed.
struct RouteRec {
    framework: String,
    http_method: String,
    /// The path as written (router-relative for routers and blueprints).
    path: String,
    loc: Loc,
    /// Index of the handler in `file.symbols`.
    handler: usize,
    /// The router/blueprint variable the route was registered on, when it is not an application.
    router: Option<String>,
    /// NestJS controller declared a version: the public URL may differ from the declared path.
    uncertain: Option<String>,
}
/// `parent.include_router(child, prefix=...)`, `register_blueprint`, or Express `use`.
struct MountRec {
    /// The receiver when it is a module-level application or router of this file.
    parent: Option<String>,
    child_head: String,
    child_attr: Option<String>,
    /// None when the prefix is not a static string.
    prefix: Option<String>,
}
#[derive(Default)]
struct FileScan {
    routes: Vec<RouteRec>,
    routers: BTreeMap<String, Option<String>>,
    apps: BTreeSet<String>,
    mounts: Vec<MountRec>,
    diagnostics: Vec<Value>,
}

/// A route ready to be rendered: the declared registration plus its composed public path.
#[derive(Clone)]
pub(crate) struct Planned {
    pub framework: String,
    pub http_method: String,
    pub path: String,
    pub route_id: String,
    pub file: usize,
    pub handler: usize,
    loc: Loc,
    resolution: &'static str,
    mounted: Option<bool>,
    notes: Vec<String>,
    basis: String,
}
/// Every route the index and the sources establish, without the per-route graph traversals.
pub(crate) struct Plan {
    pub routes: Vec<Planned>,
    pub diagnostics: Vec<Value>,
}

fn cat(a: &str, b: &str) -> String {
    if a.ends_with('/') && b.starts_with('/') {
        format!("{a}{}", &b[1..])
    } else {
        format!("{a}{b}")
    }
}
fn norm_prefix(prefix: &str) -> String {
    let p = prefix.trim_end_matches('/');
    if p.is_empty() {
        String::new()
    } else if p.starts_with('/') {
        p.to_owned()
    } else {
        format!("/{p}")
    }
}
fn nest_path(prefix: &str, path: &str) -> String {
    let parts: Vec<&str> = [prefix, path]
        .into_iter()
        .map(|p| p.trim_matches('/'))
        .filter(|p| !p.is_empty())
        .collect();
    format!("/{}", parts.join("/"))
}

/// Positional (non-keyword) arguments of a call.
fn positional<'a>(call: Node<'a>) -> Vec<Node<'a>> {
    call.child_by_field_name("arguments")
        .map(children)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| !matches!(a.kind(), "keyword_argument" | "comment"))
        .collect()
}
/// `name` or `object.attribute` as (head, attribute).
fn reference_parts(node: Node<'_>, source: &str) -> Option<(String, Option<String>)> {
    match node.kind() {
        "identifier" => Some((text(node, source).into(), None)),
        "attribute" | "member_expression" => {
            let object = node
                .child_by_field_name("object")
                .filter(|o| o.kind() == "identifier")?;
            let attribute = node
                .child_by_field_name("attribute")
                .or_else(|| node.child_by_field_name("property"))?;
            Some((
                text(object, source).into(),
                Some(text(attribute, source).into()),
            ))
        }
        _ => None,
    }
}

const NEST_VERBS: [(&str, &str); 7] = [
    ("Get", "GET"),
    ("Post", "POST"),
    ("Put", "PUT"),
    ("Patch", "PATCH"),
    ("Delete", "DELETE"),
    ("Options", "OPTIONS"),
    ("Head", "HEAD"),
];
/// A decorator's callee name and call arguments (`@Get('x')`); None for anything else.
fn decorator_call<'a>(d: Node<'a>, source: &str) -> Option<(String, Vec<Node<'a>>)> {
    let call = children(d)
        .into_iter()
        .find(|n| n.kind() == "call_expression")?;
    let function = call.child_by_field_name("function")?;
    if function.kind() != "identifier" {
        return None;
    }
    let args = call
        .child_by_field_name("arguments")
        .map(children)
        .unwrap_or_default();
    Some((text(function, source).into(), args))
}
/// NestJS `@Controller(prefix)` + `@Get(path)`/`@Post()`... on its methods. Names must be bound
/// by an import from `@nestjs/common`; the handler is the class method symbol.
fn scan_nest(
    file: &ParsedFile,
    source: &str,
    all: &[Node<'_>],
    out: &mut FileScan,
    control: &RequestControl,
) -> Result<()> {
    let names: BTreeMap<&str, &str> = file
        .imports
        .iter()
        .filter(|i| i.module == "@nestjs/common")
        .map(|i| (i.local.as_str(), i.imported.as_str()))
        .collect();
    if names.is_empty() {
        return Ok(());
    }
    let imported = |name: &str| names.get(name).copied();
    for class in all {
        control.check()?;
        if !matches!(
            class.kind(),
            "class_declaration" | "abstract_class_declaration"
        ) {
            continue;
        }
        let Some(class_name) = class
            .child_by_field_name("name")
            .map(|n| text(n, source).to_owned())
        else {
            continue;
        };
        let mut decorators: Vec<Node<'_>> = children(*class)
            .into_iter()
            .filter(|n| n.kind() == "decorator")
            .collect();
        if let Some(parent) = class.parent().filter(|p| p.kind() == "export_statement") {
            decorators.extend(
                children(parent)
                    .into_iter()
                    .filter(|n| n.kind() == "decorator"),
            );
        }
        let Some((_, args)) = decorators
            .iter()
            .filter_map(|d| decorator_call(*d, source))
            .find(|(name, _)| imported(name) == Some("Controller"))
        else {
            continue;
        };
        let mut uncertain = None;
        let prefix = match args.first() {
            None => String::new(),
            Some(a) if literal(*a, source).is_some() => literal(*a, source).unwrap_or_default(),
            Some(a) if a.kind() == "object" => {
                let mut prefix = Some(String::new());
                for pair in children(*a).into_iter().filter(|p| p.kind() == "pair") {
                    let key = pair
                        .child_by_field_name("key")
                        .map(|k| text(k, source).trim_matches(['\'', '"']).to_owned())
                        .unwrap_or_default();
                    let value = pair.child_by_field_name("value");
                    match (key.as_str(), value) {
                        ("path", Some(v)) => prefix = literal(v, source),
                        ("version", Some(v)) => {
                            uncertain = Some(format!(
                                "controller declares version {}; URI versioning and the global prefix may change the public URL",
                                text(v, source)
                            ))
                        }
                        _ => {}
                    }
                }
                match prefix {
                    Some(p) => p,
                    None => {
                        out.diagnostics.push(json!({"path":file.path,"message":"dynamic @Controller path; controller routes not inferred","location":location(file,*class)}));
                        continue;
                    }
                }
            }
            Some(_) => {
                out.diagnostics.push(json!({"path":file.path,"message":"dynamic @Controller path; controller routes not inferred","location":location(file,*class)}));
                continue;
            }
        };
        let Some(body) = class.child_by_field_name("body") else {
            continue;
        };
        let mut pending: Vec<Node<'_>> = vec![];
        for member in children(body) {
            if member.kind() == "decorator" {
                pending.push(member);
                continue;
            }
            if member.kind() != "method_definition" {
                pending.clear();
                continue;
            }
            let mut method_decorators = std::mem::take(&mut pending);
            method_decorators.extend(
                children(member)
                    .into_iter()
                    .filter(|n| n.kind() == "decorator"),
            );
            let Some(method_name) = member
                .child_by_field_name("name")
                .map(|n| text(n, source).to_owned())
            else {
                continue;
            };
            for d in method_decorators {
                let Some((callee, args)) = decorator_call(d, source) else {
                    continue;
                };
                let Some(http) = imported(&callee)
                    .and_then(|i| NEST_VERBS.iter().find(|(n, _)| *n == i))
                    .map(|(_, m)| *m)
                else {
                    continue;
                };
                let declared = match args.first() {
                    None => Some(String::new()),
                    Some(a) => literal(*a, source),
                };
                let Some(declared) = declared else {
                    out.diagnostics.push(json!({"path":file.path,"message":"dynamic or unsupported route decorator argument; no route inferred","location":location(file,d)}));
                    continue;
                };
                let candidates: Vec<usize> = file
                    .symbols
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| {
                        s.kind == "method"
                            && s.name == method_name
                            && s.span.start_byte >= class.start_byte()
                            && s.span.end_byte <= class.end_byte()
                    })
                    .map(|(i, _)| i)
                    .collect();
                let [handler] = candidates[..] else {
                    out.diagnostics.push(json!({"path":file.path,"message":format!("handler {class_name}.{method_name} is not a single indexed method; route refused"),"location":location(file,d)}));
                    continue;
                };
                out.routes.push(RouteRec {
                    framework: "nestjs".into(),
                    http_method: http.into(),
                    path: nest_path(&prefix, &declared),
                    loc: loc(d),
                    handler,
                    router: None,
                    uncertain: uncertain.clone(),
                });
            }
        }
    }
    Ok(())
}

/// Shared immutable inputs of the per-file scan.
struct ScanContext<'a> {
    root: &'a std::path::Path,
    max_file_size: u64,
    paths: BTreeSet<&'a str>,
}

fn scan_file(
    ctx: &ScanContext<'_>,
    file: &ParsedFile,
    control: &RequestControl,
) -> Result<FileScan> {
    let mut out = FileScan::default();
    let source = match kortex_repo::read_confined_with_control(
        ctx.root,
        &file.path,
        ctx.max_file_size,
        control,
    ) {
        Ok(s) if hash(&s) == file.content_hash => s,
        Err(error) if error.exit == 9 => return Err(error),
        _ => {
            out.diagnostics.push(json!({"path":file.path,"message":"indexed source unavailable or changed; route evidence refused"}));
            return Ok(out);
        }
    };
    control.check()?;
    if file.language != "python" && !source.contains("express") && !source.contains("@nestjs") {
        return Ok(out);
    }
    let grammar = match file.language.as_str() {
        "python" => tree_sitter_python::LANGUAGE.into(),
        "typescript" if file.path.ends_with(".tsx") => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        _ => tree_sitter_javascript::LANGUAGE.into(),
    };
    let mut parser = Parser::new();
    parser
        .set_language(&grammar)
        .map_err(|e| Error::new("GRAMMAR_ERROR", e.to_string(), 7))?;
    let bytes = source.as_bytes();
    let mut cancel = |_: &tree_sitter::ParseState| control.check().is_err();
    let tree = parser
        .parse_with_options(
            &mut |offset, _| &bytes[offset..],
            None,
            Some(ParseOptions::new().progress_callback(&mut cancel)),
        )
        .ok_or_else(|| {
            control
                .check()
                .err()
                .unwrap_or_else(|| Error::new("PARSE_FAILED", "route parser aborted", 7))
        })?;
    control.check()?;
    if tree.root_node().has_error() {
        out.diagnostics
            .push(json!({"path":file.path,"message":"syntax errors; framework facts refused"}));
        return Ok(out);
    }
    // One enormous or pathological file must not fail the whole listing: note it and move on.
    let all = match nodes(tree.root_node(), control) {
        Ok(all) => all,
        Err(error) if error.code == "QUERY_LIMIT" => {
            out.diagnostics.push(json!({"path":file.path,"message":"syntax tree too large to inspect for routes; skipped"}));
            return Ok(out);
        }
        Err(error) => return Err(error),
    };
    if file.language != "python" {
        scan_nest(file, &source, &all, &mut out, control)?;
    }
    let mut adapter = Adapter {
        file,
        source: &source,
        control,
        factories: BTreeMap::new(),
        factory_positions: BTreeMap::new(),
        apps: BTreeMap::new(),
        app_positions: BTreeMap::new(),
        bindings: BTreeMap::new(),
        module_bindings: BTreeMap::new(),
        router_factories: BTreeSet::new(),
        routers: BTreeMap::new(),
        consts: BTreeMap::new(),
    };
    adapter.imports(tree.root_node())?;
    adapter.factories.retain(|_, framework| {
        let directory = file
            .path
            .rsplit_once('/')
            .map(|p| format!("{}/", p.0))
            .unwrap_or_default();
        let local = [
            format!("{framework}.py"),
            format!("{framework}/__init__.py"),
            format!("{directory}{framework}.py"),
            format!("{directory}{framework}/__init__.py"),
        ];
        !local.iter().any(|p| ctx.paths.contains(p.as_str()))
    });
    adapter.collect_bindings(&all)?;
    adapter.applications(tree.root_node())?;
    out.routers = adapter.routers.clone();
    out.apps = adapter
        .apps
        .keys()
        .filter(|k| !adapter.routers.contains_key(*k))
        .cloned()
        .collect();
    let mut seen = BTreeSet::new();
    for n in &all {
        control.check()?;
        if !matches!(n.kind(), "call" | "call_expression") {
            continue;
        }
        let Some(function) = n.child_by_field_name("function") else {
            continue;
        };
        let Some((receiver, verb)) = text(function, &source).rsplit_once('.') else {
            continue;
        };
        let known_receiver = adapter
            .apps
            .contains_key(receiver)
            .then(|| receiver.to_owned());
        // Router mounting: the child is resolved across modules later, best effort.
        let mount_prefix_key = match (file.language.as_str(), verb) {
            ("python", "include_router") => Some("prefix"),
            ("python", "register_blueprint") => Some("url_prefix"),
            _ => None,
        };
        if let Some(key) = mount_prefix_key {
            let Some((head, attr)) = positional(*n)
                .first()
                .and_then(|a| reference_parts(*a, &source))
            else {
                continue;
            };
            out.mounts.push(MountRec {
                parent: known_receiver,
                child_head: head,
                child_attr: attr,
                prefix: adapter
                    .keyword_string(*n, key)
                    .unwrap_or(Some(String::new())),
            });
            continue;
        }
        if file.language != "python"
            && verb == "use"
            && adapter.apps.get(receiver).is_some_and(|f| f == "express")
        {
            let args = positional(*n);
            let (prefix, child) = match args.as_slice() {
                [c] => (Some(String::new()), Some(*c)),
                [p, c] => (literal(*p, &source), Some(*c)),
                _ => (None, None),
            };
            if let Some((head, attr)) = child.and_then(|c| reference_parts(c, &source)) {
                out.mounts.push(MountRec {
                    parent: known_receiver,
                    child_head: head,
                    child_attr: attr,
                    prefix: prefix.map(|p| norm_prefix(&p)),
                });
                continue;
            }
        }
        let Some(adapter_framework) = adapter.apps.get(receiver) else {
            continue;
        };
        if adapter
            .app_positions
            .get(receiver)
            .is_none_or(|position| *position >= n.start_byte())
        {
            if method(verb).is_some() || verb == "route" {
                out.diagnostics.push(json!({"path":file.path,"message":"registration precedes application binding; route refused","location":location(file,*n)}));
            }
            continue;
        }
        let is_methods_verb = (verb == "route" && adapter_framework == "flask")
            || (verb == "api_route" && adapter_framework == "fastapi");
        if matches!(verb, "api_route" | "mount" | "use") && !is_methods_verb {
            out.diagnostics.push(json!({"path":file.path,"message":"middleware and dynamic mounting adapters are unsupported; no expanded route inferred","location":location(file,*n)}));
            continue;
        }
        let module_registration = if adapter_framework == "express" {
            n.parent().is_some_and(|p| {
                p.kind() == "expression_statement"
                    && p.parent().is_some_and(|g| g.kind() == "program")
            })
        } else {
            n.parent()
                .filter(|p| p.kind() == "decorator")
                .and_then(|p| p.parent())
                .filter(|p| p.kind() == "decorated_definition")
                .and_then(|p| p.parent())
                .is_some_and(at_module_scope)
        };
        if !module_registration {
            if method(verb).is_some() || verb == "route" {
                out.diagnostics.push(json!({"path":file.path,"message":"nested framework registration is not statically established","location":location(file,*n)}));
            }
            continue;
        }
        let is_router = adapter.routers.contains_key(receiver);
        let args = n
            .child_by_field_name("arguments")
            .map(children)
            .unwrap_or_default();
        let diagnostic = || json!({"path":file.path,"message":"dynamic or unsupported framework registration; no route inferred","location":location(file,*n)});
        let Some(first) = args.first() else {
            continue;
        };
        let Some(path) = literal(*first, &source).filter(|s| {
            (s.starts_with('/') || (is_router && s.is_empty() && adapter_framework == "fastapi"))
                && s.len() <= 4096
        }) else {
            if method(verb).is_some() || verb == "route" {
                out.diagnostics.push(diagnostic());
            }
            continue;
        };
        let mut methods = vec![];
        if let Some(m) = method(verb) {
            methods.push(m.to_owned());
        } else if is_methods_verb {
            if let Some(kw) = args.iter().find(|a| {
                a.kind() == "keyword_argument"
                    && a.child_by_field_name("name")
                        .is_some_and(|name| text(name, &source) == "methods")
            }) {
                if let Some(value) = kw
                    .child_by_field_name("value")
                    .filter(|v| v.kind() == "list")
                {
                    let parsed: Option<Vec<_>> = children(value)
                        .into_iter()
                        .map(|val| {
                            literal(val, &source)
                                .filter(|s| method(&s.to_lowercase()).is_some())
                                .map(|s| s.to_uppercase())
                        })
                        .collect();
                    if let Some(parsed) = parsed {
                        methods = parsed;
                    } else {
                        out.diagnostics.push(diagnostic());
                        continue;
                    }
                }
                if methods.is_empty() {
                    out.diagnostics.push(diagnostic());
                    continue;
                }
            } else {
                methods.push("GET".into());
            }
        } else {
            if matches!(verb, "route" | "api_route" | "mount" | "use") {
                out.diagnostics.push(diagnostic());
            }
            continue;
        }
        let handler = if adapter_framework == "express" {
            let last = args.last().filter(|_| args.len() >= 2);
            let Some(last) = last.filter(|a| a.kind() == "identifier") else {
                out.diagnostics.push(diagnostic());
                continue;
            };
            let name = text(*last, &source);
            let matches = file
                .symbols
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    s.name == name
                        && matches!(s.kind.as_str(), "function" | "method" | "test")
                        && s.owner_id.as_deref().is_some_and(|id| {
                            file.symbols
                                .iter()
                                .any(|f| f.symbol_id == id && f.kind == "file")
                        })
                })
                .collect::<Vec<_>>();
            if matches.len() != 1 || adapter.module_bindings.get(name) != Some(&1) {
                out.diagnostics.push(diagnostic());
                continue;
            }
            let (index, symbol) = matches[0];
            if symbol.span.start_byte > n.start_byte()
                && all
                    .iter()
                    .find(|node| node.start_byte() == symbol.span.start_byte)
                    .is_none_or(|node| {
                        !matches!(
                            node.kind(),
                            "function_declaration" | "generator_function_declaration"
                        )
                    })
            {
                out.diagnostics.push(diagnostic());
                continue;
            }
            Some(index)
        } else {
            let decorated = n
                .parent()
                .filter(|n| n.kind() == "decorator")
                .and_then(|n| n.parent())
                .filter(|n| n.kind() == "decorated_definition");
            decorated
                .and_then(|d| {
                    children(d).into_iter().find(|n| {
                        matches!(
                            n.kind(),
                            "function_definition" | "async_function_definition"
                        )
                    })
                })
                .and_then(|definition| {
                    file.symbols.iter().position(|s| {
                        s.span.start_byte == definition.start_byte()
                            && matches!(s.kind.as_str(), "function" | "test")
                    })
                })
        };
        let Some(handler) = handler else {
            out.diagnostics.push(diagnostic());
            continue;
        };
        for m in methods {
            if seen.insert((n.start_byte(), m.clone())) {
                out.routes.push(RouteRec {
                    framework: adapter_framework.clone(),
                    http_method: m,
                    path: path.clone(),
                    loc: loc(*n),
                    handler,
                    router: is_router.then(|| receiver.to_owned()),
                    uncertain: None,
                });
            }
        }
    }
    Ok(out)
}

fn in_function_scope(mut node: Node<'_>) -> bool {
    loop {
        if matches!(
            node.kind(),
            "function_definition"
                | "lambda"
                | "class_definition"
                | "function_declaration"
                | "generator_function_declaration"
                | "function_expression"
                | "function"
                | "arrow_function"
                | "method_definition"
                | "class_declaration"
                | "class"
        ) {
            return true;
        }
        let Some(parent) = node.parent() else {
            return false;
        };
        node = parent;
    }
}
/// Whether a statement list is the module itself or a conditional/try/with block directly inside
/// it (`if TYPE_CHECKING:` / `try:` registrations); a function or class body is not.
fn at_module_scope(mut node: Node<'_>) -> bool {
    loop {
        match node.kind() {
            "module" => return true,
            "block" | "if_statement" | "elif_clause" | "else_clause" | "try_statement"
            | "except_clause" | "finally_clause" | "with_statement" => {}
            _ => return false,
        }
        let Some(parent) = node.parent() else {
            return false;
        };
        node = parent;
    }
}

/// Resolves module names in import facts to indexed files.
struct Modules<'a> {
    files: &'a [ParsedFile],
    by_path: BTreeMap<&'a str, usize>,
    python: BTreeMap<String, Vec<usize>>,
}
impl<'a> Modules<'a> {
    fn new(files: &'a [ParsedFile]) -> Self {
        let mut by_path = BTreeMap::new();
        let mut python: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, f) in files.iter().enumerate() {
            by_path.insert(f.path.as_str(), i);
            if f.language == "python" {
                let stem = f.path.strip_suffix(".py").unwrap_or(&f.path);
                let stem = stem.strip_suffix("/__init__").unwrap_or(stem);
                let parts: Vec<&str> = stem.split('/').collect();
                for k in 0..parts.len() {
                    python.entry(parts[k..].join(".")).or_default().push(i);
                }
            }
        }
        Self {
            files,
            by_path,
            python,
        }
    }
    fn python_module(&self, from: usize, module: &str) -> Option<usize> {
        let origin = &self.files[from].path;
        if module.starts_with('.') {
            let dots = module.chars().take_while(|c| *c == '.').count();
            let rest = &module[dots..];
            let mut dir: Vec<&str> = origin.split('/').collect();
            dir.pop();
            for _ in 1..dots {
                dir.pop()?;
            }
            let base = dir.join("/");
            let join = |tail: &str| {
                if base.is_empty() {
                    tail.to_owned()
                } else {
                    format!("{base}/{tail}")
                }
            };
            let tails = if rest.is_empty() {
                vec!["__init__.py".to_owned()]
            } else {
                let p = rest.replace('.', "/");
                vec![format!("{p}.py"), format!("{p}/__init__.py")]
            };
            return tails
                .iter()
                .find_map(|t| self.by_path.get(join(t).as_str()).copied());
        }
        let candidates = self.python.get(module)?;
        if let [only] = candidates[..] {
            return Some(only);
        }
        // Several files share the module tail: take the one closest to the importer, if unique.
        let common = |p: &str| {
            p.split('/')
                .zip(origin.split('/'))
                .take_while(|(a, b)| a == b)
                .count()
        };
        let best = candidates
            .iter()
            .map(|i| common(&self.files[*i].path))
            .max()?;
        let mut closest = candidates
            .iter()
            .filter(|i| common(&self.files[**i].path) == best);
        let first = closest.next()?;
        closest.next().is_none().then_some(*first)
    }
    fn script_module(&self, from: usize, spec: &str) -> Option<usize> {
        if !spec.starts_with('.') {
            return None;
        }
        let mut parts: Vec<&str> = self.files[from].path.split('/').collect();
        parts.pop();
        for seg in spec.split('/') {
            match seg {
                "." | "" => {}
                ".." => {
                    parts.pop()?;
                }
                s => parts.push(s),
            }
        }
        let base = parts.join("/");
        let stem = ["js", "mjs", "cjs", "jsx", "ts", "tsx"]
            .iter()
            .find_map(|e| base.strip_suffix(&format!(".{e}")))
            .unwrap_or(&base);
        ["ts", "tsx", "js", "jsx", "mjs", "cjs"]
            .iter()
            .flat_map(|e| {
                [
                    format!("{base}.{e}"),
                    format!("{stem}.{e}"),
                    format!("{base}/index.{e}"),
                ]
            })
            .find_map(|p| self.by_path.get(p.as_str()).copied())
    }
}

type RouterKey = (usize, String);
#[derive(Clone)]
enum Parent {
    App { same_file: bool },
    Unknown,
    Router(RouterKey),
}
struct Link {
    prefix: Option<String>,
    parent: Parent,
    same_file: bool,
}
#[derive(Clone, PartialEq)]
struct Chain {
    prefix: String,
    known: bool,
    mounted: bool,
    exact: bool,
}
struct Composer<'a> {
    scans: &'a [Option<FileScan>],
    links: BTreeMap<RouterKey, Vec<Link>>,
}
impl Composer<'_> {
    fn own_prefix(&self, key: &RouterKey) -> Option<String> {
        self.scans[key.0]
            .as_ref()
            .and_then(|s| s.routers.get(&key.1))
            .cloned()
            .flatten()
            .map(|p| norm_prefix(&p))
    }
    /// Every full prefix the router is reachable at (own prefix included), best effort.
    fn chains(&self, key: &RouterKey, depth: usize, stack: &mut Vec<RouterKey>) -> Vec<Chain> {
        let own = self.own_prefix(key);
        let own_known = own.is_some();
        let own = own.unwrap_or_default();
        let links = self
            .links
            .get(key)
            .filter(|_| depth < 8 && !stack.contains(key));
        let Some(links) = links else {
            return vec![Chain {
                prefix: own,
                known: own_known,
                mounted: false,
                exact: false,
            }];
        };
        stack.push(key.clone());
        let mut out: Vec<Chain> = vec![];
        for link in links {
            let mount_known = link.prefix.is_some();
            let mount = link.prefix.as_deref().map(norm_prefix).unwrap_or_default();
            let mut push = |chain: Chain| {
                if !out.contains(&chain) {
                    out.push(chain)
                }
            };
            match &link.parent {
                Parent::App { same_file } => push(Chain {
                    prefix: cat(&mount, &own),
                    known: mount_known && own_known,
                    mounted: true,
                    exact: *same_file && link.same_file,
                }),
                Parent::Unknown => push(Chain {
                    prefix: cat(&mount, &own),
                    known: mount_known && own_known,
                    mounted: true,
                    exact: false,
                }),
                Parent::Router(parent) => {
                    for c in self.chains(parent, depth + 1, stack) {
                        push(Chain {
                            prefix: cat(&cat(&c.prefix, &mount), &own),
                            known: c.known && mount_known && own_known,
                            mounted: c.mounted,
                            exact: c.exact && link.same_file,
                        })
                    }
                }
            }
        }
        stack.pop();
        out.truncate(8);
        out
    }
}

/// (path, mounted, resolution, notes, basis) of one route variant.
type Variant = (String, Option<bool>, &'static str, Vec<String>, String);

/// Resolve `include_router(child)` to a router defined in an indexed file.
fn resolve_child(
    from: usize,
    mount: &MountRec,
    scans: &[Option<FileScan>],
    modules: &Modules<'_>,
) -> Option<RouterKey> {
    let file = &modules.files[from];
    let python = file.language == "python";
    let has = |f: usize, name: &str| {
        scans[f]
            .as_ref()
            .is_some_and(|s| s.routers.contains_key(name))
    };
    let import = file
        .imports
        .iter()
        .find(|i| i.local == mount.child_head)
        .filter(|_| !(mount.child_attr.is_none() && has(from, &mount.child_head)));
    match (&mount.child_attr, import) {
        (None, None) => has(from, &mount.child_head).then(|| (from, mount.child_head.clone())),
        (None, Some(i)) => {
            let target = if python {
                modules.python_module(from, &i.module)?
            } else {
                modules.script_module(from, &i.module)?
            };
            if has(target, &i.imported) {
                return Some((target, i.imported.clone()));
            }
            // `import users from './users'`: the module's only router.
            let only: Vec<&String> = scans[target].as_ref()?.routers.keys().collect();
            (!python && matches!(i.imported.as_str(), "default" | "*") && only.len() == 1)
                .then(|| (target, only[0].clone()))
        }
        (Some(attr), Some(i)) => {
            let target = if python {
                let full = if i.imported == "*" {
                    i.module.clone()
                } else if i.module.ends_with('.') {
                    format!("{}{}", i.module, i.imported)
                } else {
                    format!("{}.{}", i.module, i.imported)
                };
                modules.python_module(from, &full)?
            } else {
                modules.script_module(from, &i.module)?
            };
            has(target, attr).then(|| (target, attr.clone()))
        }
        (Some(_), None) => None,
    }
}

fn compose(
    service: &Service,
    scans: &[Option<FileScan>],
    framework_filter: Option<&str>,
) -> Vec<Planned> {
    let files = &service.snapshot.files;
    let modules = Modules::new(files);
    let mut composer = Composer {
        scans,
        links: BTreeMap::new(),
    };
    for (f, scan) in scans.iter().enumerate() {
        let Some(scan) = scan else { continue };
        for m in &scan.mounts {
            let Some(child) = resolve_child(f, m, scans, &modules) else {
                continue;
            };
            let parent = match &m.parent {
                Some(p) if scan.routers.contains_key(p) => Parent::Router((f, p.clone())),
                Some(_) => Parent::App { same_file: true },
                None => Parent::Unknown,
            };
            if matches!(&parent, Parent::Router(k) if *k == child) {
                continue;
            }
            let same_file = child.0 == f;
            composer.links.entry(child).or_default().push(Link {
                prefix: m.prefix.clone(),
                parent,
                same_file,
            });
        }
    }
    let mut planned = vec![];
    let mut seen = BTreeSet::new();
    for (f, scan) in scans.iter().enumerate() {
        let Some(scan) = scan else { continue };
        let file = &files[f];
        for rec in &scan.routes {
            if framework_filter.is_some_and(|fw| fw != rec.framework) {
                continue;
            }
            let mut variants: Vec<Variant> = vec![];
            match &rec.router {
                None if rec.framework == "nestjs" => {
                    let note: Vec<String> = rec.uncertain.iter().cloned().collect();
                    variants.push((
                        rec.path.clone(),
                        None,
                        if rec.uncertain.is_some() { "inferred" } else { "exact" },
                        note,
                        "NestJS @Controller prefix + method decorator path (names bound to @nestjs/common imports); global prefix, versioning and RouterModule are not applied".into(),
                    ));
                }
                None => variants.push((
                    rec.path.clone(),
                    Some(true),
                    "exact",
                    vec![],
                    "verified framework import + constructor binding + literal registration + indexed declaration".into(),
                )),
                Some(router) => {
                    let key = (f, router.clone());
                    let chains = composer.chains(&key, 0, &mut vec![]);
                    let single = chains.len() == 1;
                    for c in chains {
                        let mounted = c.mounted && c.known;
                        let path = {
                            let p = cat(&c.prefix, &rec.path);
                            if p.is_empty() { "/".into() } else if p.starts_with('/') { p } else { format!("/{p}") }
                        };
                        let mut notes = vec![];
                        if !c.mounted {
                            notes.push(format!("router `{router}` is not mounted by any include_router/register_blueprint/use call found in the index; the path is router-relative"));
                        }
                        if !c.known {
                            notes.push("a router or mount prefix is not a static string; the path is partial".into());
                        }
                        if c.mounted && !c.exact {
                            notes.push("mounted through an application or import that was resolved by name only".into());
                        }
                        if !single {
                            notes.push("the router is mounted in several places; one route is reported per mount path".into());
                        }
                        let resolution = if mounted && c.exact && single { "exact" } else { "inferred" };
                        variants.push((
                            path,
                            Some(mounted),
                            resolution,
                            notes,
                            format!("literal registration on router `{router}` composed with {} mount prefix chain; mounting is best-effort static resolution", if mounted { "the resolved" } else { "no resolved" }),
                        ));
                    }
                }
            }
            for (path, mounted, resolution, notes, basis) in variants {
                if !seen.insert((f, rec.loc.start, rec.http_method.clone(), path.clone())) {
                    continue;
                }
                let route_id = id(&[
                    &service.snapshot.repo_id,
                    &file.path,
                    &rec.loc.start.to_string(),
                    &rec.http_method,
                    &path,
                ]);
                planned.push(Planned {
                    framework: rec.framework.clone(),
                    http_method: rec.http_method.clone(),
                    path,
                    route_id,
                    file: f,
                    handler: rec.handler,
                    loc: rec.loc.clone(),
                    resolution,
                    mounted,
                    notes,
                    basis,
                });
            }
        }
    }
    planned
}

/// Scan the candidate files (chosen from index facts, read in parallel) and compose routers.
fn build_plan(service: &Service, control: &RequestControl) -> Result<Plan> {
    let t = std::time::Instant::now();
    let files = &service.snapshot.files;
    let candidates: Vec<usize> = files
        .iter()
        .enumerate()
        .filter(|(_, f)| is_candidate(f))
        .map(|(i, _)| i)
        .collect();
    kortex_core::trace("routes: candidate files", t);
    let ctx = ScanContext {
        root: &service.root,
        max_file_size: service.config.repository.max_file_size_bytes,
        paths: files.iter().map(|f| f.path.as_str()).collect(),
    };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: std::sync::Mutex<Vec<(usize, Result<FileScan>)>> = Default::default();
    let workers = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 8)
        .min(candidates.len().max(1));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(16 << 20)
                .spawn_scoped(scope, || {
                    loop {
                        let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(&index) = candidates.get(at) else {
                            break;
                        };
                        let result = scan_file(&ctx, &files[index], control);
                        let failed = result.is_err();
                        results
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .push((index, result));
                        if failed {
                            break;
                        }
                    }
                })
                .expect("route scan worker");
        }
    });
    let mut results = results.into_inner().unwrap_or_else(|p| p.into_inner());
    results.sort_by_key(|(i, _)| *i);
    let mut scans: Vec<Option<FileScan>> = (0..files.len()).map(|_| None).collect();
    let mut diagnostics = vec![];
    for (index, result) in results {
        let mut scan = result?;
        diagnostics.append(&mut scan.diagnostics);
        scans[index] = Some(scan);
    }
    control.check()?;
    kortex_core::trace("routes: parse candidates", t);
    let mut routes = compose(service, &scans, None);
    kortex_search::sort_with_control(
        &mut routes,
        |a, b| {
            a.path
                .cmp(&b.path)
                .then(a.http_method.cmp(&b.http_method))
                .then(a.route_id.cmp(&b.route_id))
        },
        control,
    )?;
    kortex_core::trace("routes: compose", t);
    Ok(Plan {
        routes,
        diagnostics,
    })
}
/// The route plan for this snapshot, built once and shared (routes, flows).
pub(crate) fn plan(service: &Service, control: &RequestControl) -> Result<std::sync::Arc<Plan>> {
    let key = format!(
        "routes-plan:{}:{}",
        service.snapshot.generation_id,
        service.snapshot.files.len()
    );
    service
        .snapshot
        .memo
        .try_cached(&key, || build_plan(service, control))
}

struct Rendered<'a> {
    service: &'a Service,
    planned: &'a Planned,
    processes: bool,
    limits: &'a Limits,
}
fn route(r: Rendered<'_>, control: &RequestControl) -> Result<Value> {
    let Rendered {
        service,
        planned,
        processes,
        limits,
    } = r;
    let file = &service.snapshot.files[planned.file];
    let handler: &Symbol = &file.symbols[planned.handler];
    let route_id = planned.route_id.clone();
    let t_route = std::time::Instant::now();
    let consumers=service.matching_edges_at(control, &handler.symbol_id, true, |e| e.kind=="CALLS" && matches!(e.resolution.as_str(),"exact"|"inferred"))?.into_iter().map(|e|json!({"symbol_id":e.source_id,"edge_id":e.id,"kind":"direct_handler_call","resolution":e.resolution,"confidence":e.confidence,"evidence":e.evidence,"source_span":e.source_span})).collect::<Vec<_>>();
    let upstream = kortex_graph::traverse_kinds_with_control(
        &service.snapshot,
        &handler.symbol_id,
        Direction::Upstream,
        limits,
        &["CALLS", "TESTS"],
        control,
    )?;
    kortex_core::trace("  route: consumers+upstream", t_route);
    let t_tests = std::time::Instant::now();
    // Test identities require explicit framework AST or persisted TESTS evidence.
    let tests = crate::test_map::associations(service, &upstream.items, control)?;
    kortex_core::trace("  route: test associations", t_tests);
    let provenance = json!({"adapter_version":"framework-ast-2","source_hash":file.content_hash,"generation_id":service.snapshot.generation_id,"location":location_json(&file.path,&planned.loc),"basis":planned.basis});
    let mut bounded = upstream.truncated || consumers.len() > 500;
    let mut partial = upstream.ambiguous_relationships > 0 || upstream.unresolved_relationships > 0;
    let process = if processes {
        let downstream = kortex_graph::traverse_kinds_with_control(
            &service.snapshot,
            &handler.symbol_id,
            Direction::Downstream,
            limits,
            &["CALLS"],
            control,
        )?;
        bounded |= downstream.truncated;
        partial |=
            downstream.ambiguous_relationships > 0 || downstream.unresolved_relationships > 0;
        json!({"process_id":id(&[&route_id,"bounded-call-v1"]),"algorithm":"bounded-call-v1","heuristic":true,"entry_id":handler.symbol_id,"items":downstream.items,"edges":downstream.edges,"ambiguous_relationships":downstream.ambiguous_relationships,"unresolved_relationships":downstream.unresolved_relationships,"partial":partial,"truncated":downstream.truncated,"provenance":provenance})
    } else {
        Value::Null
    };
    let mut out = json!({"route_id":route_id,"framework":planned.framework,"http_method":planned.http_method,"path":planned.path,"handler_id":handler.symbol_id,"location":location_json(&file.path,&planned.loc),"resolution":planned.resolution,"confidence":if planned.resolution=="exact"{1.0}else if planned.mounted==Some(true){0.85}else{0.6},"provenance":provenance,"consumers":consumers.into_iter().take(500).collect::<Vec<_>>(),"tests":tests,"process":process,"partial":partial,"truncated":bounded});
    if let Some(mounted) = planned.mounted {
        out["mounted"] = json!(mounted);
    }
    if !planned.notes.is_empty() {
        out["notes"] = json!(planned.notes);
    }
    Ok(out)
}

/// One page of routes: the full plan is cheap, the per-route graph traversals run only for the
/// requested page. Returns the data and the next cursor.
pub fn discover_page(
    service: &Service,
    args: &Value,
    control: &RequestControl,
) -> Result<(Value, Option<String>)> {
    let processes = boolean(args, "include_processes", true)?;
    let limits = service.limits(args)?;
    let limit = number(args, "limit", 20)?;
    if !(1..=2000).contains(&limit) {
        return Err(Error::new("QUERY_LIMIT", "limit must be 1..2000", 2));
    }
    let framework = args
        .get("framework")
        .filter(|v| !v.is_null())
        .map(|v| {
            v.as_str()
                .ok_or_else(|| Error::new("INVALID_INPUT", "framework must be a string", 2))
        })
        .transpose()?;
    if framework.is_some_and(|s| !matches!(s, "fastapi" | "flask" | "express" | "nestjs")) {
        return Err(Error::new("INVALID_INPUT", "unsupported framework", 2));
    }
    let prefix = args
        .get("path_prefix")
        .and_then(Value::as_str)
        .unwrap_or("");
    let offset = crate::contracts::cursor_offset(service, "routes", args)?;
    let plan = plan(service, control)?;
    let selected: Vec<&Planned> = plan
        .routes
        .iter()
        .filter(|r| framework.is_none_or(|f| f == r.framework) && r.path.starts_with(prefix))
        .collect();
    let more = selected.len() > offset.saturating_add(limit);
    let discovery = std::time::Instant::now();
    let mut items = vec![];
    for planned in selected.iter().skip(offset).take(limit) {
        control.check()?;
        items.push(route(
            Rendered {
                service,
                planned,
                processes,
                limits: &limits,
            },
            control,
        )?);
    }
    kortex_core::trace("routes: build page", discovery);
    let truncated = items.iter().any(|v| v["truncated"] == true);
    let diagnostics = &plan.diagnostics;
    let data = json!({"schema_version":"1.0","operation":"routes","items":items,"partial":!diagnostics.is_empty() || items.iter().any(|v|v["partial"]==true),"diagnostics":diagnostics,"truncated":truncated,"total":selected.len()});
    let cursor = more.then(|| crate::contracts::cursor(service, "routes", args, offset + limit));
    Ok((data, cursor))
}
