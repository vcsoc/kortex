//! Calls and references whose target is provably outside the repository.
//!
//! "Unresolved" means Kortex could not decide; that is different from "the callee is `useState`
//! imported from `react`". External outcomes carry their basis in the edge evidence, are never
//! drawn as repository dependencies, and do not make results partial.
use super::Lookup;
use kortex_core::{Import, ParsedFile, Reference};

const JS_GLOBALS: &[&str] = &[
    "console",
    "Math",
    "JSON",
    "Object",
    "Array",
    "Date",
    "Number",
    "String",
    "Boolean",
    "Symbol",
    "BigInt",
    "Promise",
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "RegExp",
    "Error",
    "TypeError",
    "RangeError",
    "SyntaxError",
    "Buffer",
    "process",
    "global",
    "globalThis",
    "window",
    "document",
    "navigator",
    "localStorage",
    "sessionStorage",
    "fetch",
    "setTimeout",
    "setInterval",
    "clearTimeout",
    "clearInterval",
    "setImmediate",
    "queueMicrotask",
    "structuredClone",
    "require",
    "module",
    "exports",
    "URL",
    "URLSearchParams",
    "FormData",
    "Headers",
    "Request",
    "Response",
    "AbortController",
    "Intl",
    "Reflect",
    "Proxy",
    "parseInt",
    "parseFloat",
    "isNaN",
    "isFinite",
    "encodeURIComponent",
    "decodeURIComponent",
    "encodeURI",
    "decodeURI",
    "atob",
    "btoa",
    "alert",
    "confirm",
    "prompt",
    "performance",
    "crypto",
    "TextEncoder",
    "TextDecoder",
    "Uint8Array",
    "Float64Array",
    "Int32Array",
    "ArrayBuffer",
    "DataView",
    "Blob",
    "File",
    "FileReader",
    "Event",
    "CustomEvent",
    "MutationObserver",
    "IntersectionObserver",
    "ResizeObserver",
    "WebSocket",
    "EventSource",
    "XMLHttpRequest",
    "requestAnimationFrame",
    "cancelAnimationFrame",
    "getComputedStyle",
    "history",
    "location",
    "Function",
    "Image",
    "Audio",
];
const TEST_GLOBALS: &[&str] = &[
    "expect",
    "it",
    "describe",
    "test",
    "beforeEach",
    "afterEach",
    "beforeAll",
    "afterAll",
    "jest",
    "vi",
    "cy",
    "suite",
    "setup",
    "teardown",
    "fit",
    "xit",
    "fdescribe",
    "xdescribe",
    "before",
    "after",
];
pub(super) const TS_BUILTIN_TYPES: &[&str] = &[
    "string",
    "number",
    "boolean",
    "any",
    "unknown",
    "void",
    "never",
    "object",
    "null",
    "undefined",
    "symbol",
    "bigint",
    "Array",
    "ReadonlyArray",
    "Record",
    "Partial",
    "Required",
    "Readonly",
    "Pick",
    "Omit",
    "Promise",
    "Map",
    "Set",
    "WeakMap",
    "WeakSet",
    "Date",
    "RegExp",
    "Error",
    "Buffer",
    "Uint8Array",
    "Function",
    "Iterable",
    "Iterator",
    "AsyncIterable",
    "Generator",
    "ReturnType",
    "Parameters",
    "Awaited",
    "NonNullable",
    "Exclude",
    "Extract",
    "JSX",
    "ArrayBuffer",
    "Blob",
    "URL",
    "Response",
    "Request",
    "Headers",
    "Event",
    "HTMLElement",
    "Element",
    "Document",
    "Window",
    "Console",
];
const PY_BUILTINS: &[&str] = &[
    "print",
    "len",
    "range",
    "open",
    "isinstance",
    "issubclass",
    "str",
    "int",
    "float",
    "bool",
    "list",
    "dict",
    "set",
    "tuple",
    "frozenset",
    "enumerate",
    "zip",
    "map",
    "filter",
    "sorted",
    "reversed",
    "sum",
    "min",
    "max",
    "abs",
    "round",
    "any",
    "all",
    "iter",
    "next",
    "getattr",
    "setattr",
    "hasattr",
    "delattr",
    "type",
    "super",
    "id",
    "repr",
    "format",
    "input",
    "vars",
    "dir",
    "callable",
    "property",
    "staticmethod",
    "classmethod",
    "bytes",
    "bytearray",
    "object",
    "hash",
    "divmod",
    "pow",
    "chr",
    "ord",
    "hex",
    "bin",
    "oct",
    "slice",
    "memoryview",
    "Exception",
    "ValueError",
    "TypeError",
    "KeyError",
    "IndexError",
    "RuntimeError",
    "AttributeError",
    "NotImplementedError",
    "StopIteration",
    "OSError",
    "IOError",
    "ImportError",
    "AssertionError",
    "FileNotFoundError",
];
const GO_BUILTINS: &[&str] = &[
    "append", "cap", "clear", "close", "complex", "copy", "delete", "imag", "len", "make", "max",
    "min", "new", "panic", "print", "println", "real", "recover", "string", "int", "int8", "int16",
    "int32", "int64", "uint", "uint8", "uint16", "uint32", "uint64", "uintptr", "float32",
    "float64", "byte", "rune", "bool", "error", "any",
];
const RUST_PRELUDE: &[&str] = &[
    "Some", "Ok", "Err", "Box", "Vec", "String", "Option", "Result", "drop", "Rc", "Arc",
    "RefCell", "Cell", "Default", "From", "Into",
];

pub(super) fn is_ts_builtin_type(name: &str) -> bool {
    TS_BUILTIN_TYPES.contains(&name)
}
fn is_js(file: &ParsedFile) -> bool {
    matches!(file.language.as_str(), "typescript" | "javascript")
}
/// Why this unresolved reference targets something outside the repository, if that is provable.
pub(super) fn reason(
    snapshot: &Lookup<'_>,
    file: &ParsedFile,
    r: &Reference,
    binding: &str,
    shadowed: bool,
    imports: &[&Import],
    go_module: Option<&str>,
) -> Option<String> {
    if binding.is_empty() || binding == "this" || binding == "self" {
        return None;
    }
    if is_js(file) {
        // Methods of string/regex/number literals are language builtins; `import(...)` is syntax.
        if binding.starts_with(['\'', '"', '`', '/'])
            || binding.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            return Some("builtin literal receiver".into());
        }
        if binding == "import" && r.qualifier.is_none() {
            return Some("language construct dynamic import".into());
        }
    }
    // 1. The root name is bound by an import whose module has no file in the repository.
    if !shadowed && let Some(import) = imports.iter().find(|i| i.local == binding) {
        let module = import.module.as_str();
        if super::module_files(snapshot, file, module, go_module).is_empty() {
            let external = match file.language.as_str() {
                "typescript" | "javascript" => !module.starts_with('.') && !module.starts_with('/'),
                "python" => !module.starts_with('.'),
                "go" => go_module.is_none_or(|m| !module.starts_with(m)),
                "rust" => {
                    let head = module.split("::").next().unwrap_or("");
                    !matches!(head, "crate" | "self" | "super" | "")
                }
                "java" | "kotlin" | "scala" | "csharp" | "php" | "dart" => {
                    snapshot.extended_module(&file.language, module).is_empty()
                }
                _ => false,
            };
            if external {
                return Some(format!("package {}", module.trim_start_matches("node:")));
            }
        }
        return None;
    }
    if shadowed {
        return None;
    }
    // 2. A language or test-framework global with no repository declaration of that name.
    let declared_here = snapshot.local(file, binding).next().is_some();
    if declared_here {
        return None;
    }
    let global = match file.language.as_str() {
        "typescript" | "javascript" if JS_GLOBALS.contains(&binding) => Some("runtime global"),
        "typescript" | "javascript" if TEST_GLOBALS.contains(&binding) => {
            Some("test-framework global")
        }
        "python" if PY_BUILTINS.contains(&binding) => Some("python builtin"),
        "go" if GO_BUILTINS.contains(&binding) => Some("go builtin"),
        "rust"
            if RUST_PRELUDE.contains(&binding) || matches!(binding, "std" | "core" | "alloc") =>
        {
            Some("rust std")
        }
        _ => None,
    };
    if is_js(file) && r.kind == "USES_TYPE" && is_ts_builtin_type(binding) {
        return Some(format!("builtin type {binding}"));
    }
    global.map(|g| format!("{g} {binding}"))
}
