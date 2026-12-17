//! Every call ends in a named outcome: resolved to repository code, `external` (with its basis),
//! `dynamic` (a value whose type is not declared) or, only when nothing matched, `unresolved`.
use kortex_core::Snapshot;
use kortex_languages::ResolutionContext;
use kortex_parse::parse;
use std::collections::HashMap;

fn resolve(files: &[(&str, &str)], context: &ResolutionContext) -> Snapshot {
    let mut s = Snapshot {
        repo_id: "fixture".into(),
        files: files
            .iter()
            .map(|(path, source)| {
                let lang = if path.ends_with(".json") {
                    "json"
                } else {
                    "typescript"
                };
                parse("fixture", path, lang, source).unwrap()
            })
            .collect(),
        ..Default::default()
    };
    s.edges = kortex_languages::resolve_with_context(&s, context);
    s
}
/// Resolution and evidence of the CALLS edge whose reference is `callee` (`qualifier::name`).
fn call(s: &Snapshot, callee: &str) -> (String, Option<String>, String) {
    let (q, n) = callee
        .rsplit_once("::")
        .map_or((None, callee), |(q, n)| (Some(q), n));
    let r = s
        .files
        .iter()
        .flat_map(|f| &f.references)
        .find(|r| r.kind == "CALLS" && r.name == n && r.qualifier.as_deref() == q)
        .unwrap_or_else(|| panic!("no call to {callee}"));
    let e = s
        .edges
        .iter()
        .find(|e| e.kind == "CALLS" && e.source_id == r.source_id && e.source_span == r.span)
        .unwrap();
    let target = e.target_id.as_deref().and_then(|id| {
        s.files
            .iter()
            .flat_map(|f| &f.symbols)
            .find(|x| x.symbol_id == id)
            .map(|x| x.qualified_name.clone())
    });
    (e.resolution.clone(), target, e.evidence.clone())
}
fn no_context() -> ResolutionContext {
    ResolutionContext::default()
}

#[test]
fn workspace_packages_and_extended_tsconfig_paths_resolve_to_repository_files() {
    let mut ctx = ResolutionContext::default();
    ctx.add_package_json(
        "packages/shared",
        r#"{"name":"@acme/shared","main":"dist/index.js","types":"dist/index.d.ts"}"#,
    );
    let configs: HashMap<&str, &str> = HashMap::from([(
        "tsconfig.base.json",
        r#"{"compilerOptions":{"paths":{"@lib/*":["packages/lib/src/*"]}}}"#,
    )]);
    ctx.add_tsconfig(
        "apps/api",
        r#"{"extends":"../../tsconfig.base.json"}"#,
        &|p| configs.get(p).map(|s| s.to_string()),
    )
    .unwrap();
    let s = resolve(
        &[
            (
                "packages/shared/src/index.ts",
                "export function helper() {}\n",
            ),
            ("packages/lib/src/math.ts", "export function add() {}\n"),
            (
                "apps/api/src/a.ts",
                "import { helper } from '@acme/shared';\nimport { add } from '@lib/math';\nexport function run() { helper(); add(); }\n",
            ),
        ],
        &ctx,
    );
    assert_eq!(
        call(&s, "helper").1.as_deref(),
        Some("helper"),
        "workspace package name resolves via its sources"
    );
    assert_eq!(
        call(&s, "add").1.as_deref(),
        Some("add"),
        "paths inherited through `extends` resolve"
    );
    // Without that configuration the same imports are external packages, not repository code.
    let s = resolve(
        &[(
            "apps/api/src/a.ts",
            "import { helper } from '@acme/shared';\nexport function run() { helper(); }\n",
        )],
        &no_context(),
    );
    let (resolution, target, evidence) = call(&s, "helper");
    assert_eq!((resolution.as_str(), target), ("external", None));
    assert!(
        evidence.contains("external: package @acme/shared"),
        "{evidence}"
    );
}
#[test]
fn typed_receivers_resolve_injected_services_this_super_and_new_initialisers() {
    let s = resolve(
        &[
            (
                "svc.ts",
                "export class Base { ping() {} }\nexport class Svc extends Base { go() {} }\n",
            ),
            (
                "ctl.ts",
                "import { Svc } from './svc';\nexport class Ctl {\n  private readonly log = new Svc();\n  constructor(private readonly svc: Svc) {}\n  helper() {}\n  run() { this.svc.go(); this.svc.ping(); this.helper(); this.log.go(); }\n}\nexport function make() { const local = new Svc(); local.go(); }\n",
            ),
            (
                "sub.ts",
                "import { Base } from './svc';\nexport class Sub extends Base { ping() { super.ping(); } }\n",
            ),
        ],
        &no_context(),
    );
    assert_eq!(
        call(&s, "this.svc::go").1.as_deref(),
        Some("Svc::go"),
        "constructor-injected service"
    );
    assert_eq!(
        call(&s, "this.svc::ping").1.as_deref(),
        Some("Base::ping"),
        "inherited method"
    );
    assert_eq!(
        call(&s, "this::helper").1.as_deref(),
        Some("Ctl::helper"),
        "this.method()"
    );
    assert_eq!(
        call(&s, "this.log::go").1.as_deref(),
        Some("Svc::go"),
        "field initialised with new"
    );
    assert_eq!(
        call(&s, "local::go").1.as_deref(),
        Some("Svc::go"),
        "local initialised with new"
    );
    assert_eq!(
        call(&s, "super::ping").1.as_deref(),
        Some("Base::ping"),
        "super.method()"
    );
}
#[test]
fn calls_outside_the_repository_are_external_with_their_basis() {
    let s = resolve(
        &[(
            "a.ts",
            "import { useState } from 'react';\nimport { Repository } from 'typeorm';\nexport class A {\n  constructor(private readonly repo: Repository<User>) {}\n  run(names: string[], id: string) {\n    useState();\n    JSON.stringify(1);\n    expect(1);\n    this.repo.find();\n    names.map(x => x);\n    id.trim();\n    'a'.repeat(2);\n  }\n}\n",
        )],
        &no_context(),
    );
    for (callee, basis) in [
        ("useState", "package react"),
        ("JSON::stringify", "runtime global JSON"),
        ("expect", "test-framework global expect"),
        ("this.repo::find", "package typeorm"),
        ("names::map", "builtin type Array"),
        ("id::trim", "builtin type string"),
        ("'a'::repeat", "builtin literal receiver"),
    ] {
        let (resolution, target, evidence) = call(&s, callee);
        assert_eq!(
            (resolution.as_str(), target.is_none()),
            ("external", true),
            "{callee}: {evidence}"
        );
        assert!(
            evidence.contains(&format!("external: {basis}")),
            "{callee}: {evidence}"
        );
    }
}
#[test]
fn undeclared_receivers_are_dynamic_and_only_failed_lookups_are_unresolved() {
    let s = resolve(
        &[
            ("store.ts", "export const store = create();\n"),
            (
                "a.ts",
                "import { store } from './store';\nexport function run(p, cb) {\n  p.go();\n  store.getState();\n  [1].forEach(e => e.stop());\n  cb();\n  missingFunction();\n}\n",
            ),
        ],
        &no_context(),
    );
    for callee in ["p::go", "store::getState", "e::stop"] {
        assert_eq!(
            call(&s, callee).0,
            "dynamic",
            "{callee}: a local or repository value whose type is not declared"
        );
    }
    assert_eq!(
        call(&s, "missingFunction").0,
        "unresolved",
        "nothing declares or imports it"
    );
    // Dynamic edges still make graph answers partial, like any uncertain relationship.
    assert_eq!(call(&s, "cb").0, "dynamic");
}
#[test]
fn callable_module_values_resolve_and_jsx_intrinsics_are_not_references() {
    let s = resolve(
        &[
            (
                "deco.ts",
                "export const TenantId = createParamDecorator();\n",
            ),
            (
                "view.tsx",
                "import { TenantId } from './deco';\nexport function V(p) { TenantId(); return <div style={p.s} onClick={p.f}><Item /></div>; }\nfunction Item() { return null; }\n",
            ),
        ],
        &no_context(),
    );
    assert_eq!(
        call(&s, "TenantId").1.as_deref(),
        Some("TenantId"),
        "a call to an exported const-bound callable"
    );
    let names: Vec<_> = s.files[1]
        .references
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert!(
        !names.contains(&"div") && !names.contains(&"style") && !names.contains(&"onClick"),
        "{names:?}"
    );
    assert!(
        names.contains(&"Item"),
        "component tags are real references: {names:?}"
    );
}
