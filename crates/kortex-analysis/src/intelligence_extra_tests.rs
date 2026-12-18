use super::*;

#[test]
fn explicit_unittest_and_rust_test_attributes_have_reachable_association_proof() {
    let (_temp, service) = indexed(&[
        (
            "api.py",
            "from fastapi import FastAPI\nimport unittest\napp = FastAPI()\n@app.get('/value')\ndef value():\n    return 1\nclass ApiTests(unittest.TestCase):\n    def test_value(self):\n        value()\n",
        ),
        (
            "src/lib.rs",
            "fn value() {}\n#[test]\nfn exercises_value() { value(); }\n",
        ),
    ]);
    let routes = service.execute("routes", &json!({})).unwrap();
    let tests = routes["data"]["items"][0]["tests"].as_array().unwrap();
    assert_eq!(tests.len(), 1, "{routes:#}");
    assert_eq!(
        tests[0]["test_evidence"]["framework"],
        "unittest-testcase-method"
    );
    assert!(!tests[0]["edge_path"].as_array().unwrap().is_empty());
    let context = service
        .execute("context", &json!({"symbol":"src/lib.rs:value"}))
        .unwrap();
    assert_eq!(
        context["data"]["test_associations"][0]["test_evidence"]["framework"],
        "rust-test-attribute",
        "{context:#}"
    );
}
#[test]
fn opaque_route_pages_and_budget_shrink_never_skip_independent_items() {
    let source = format!(
        "from fastapi import FastAPI\napp = FastAPI()\n{}",
        (0..12)
            .map(|n| format!("@app.get('/r{n:02}')\ndef route_{n}():\n    pass\n"))
            .collect::<String>()
    );
    let (_temp, service) = indexed(&[("api.py", &source)]);
    let mut cursor = Value::Null;
    let mut ids = std::collections::BTreeSet::new();
    let mut pages = 0;
    loop {
        let result=service.execute("routes",&json!({"limit":12,"max_response_bytes":7000,"include_processes":false,"cursor":cursor})).unwrap();
        assert!(serde_json::to_vec(&result).unwrap().len() <= 7000);
        for item in result["data"]["items"].as_array().unwrap() {
            assert!(ids.insert(item["route_id"].as_str().unwrap().to_owned()));
        }
        pages += 1;
        cursor = result["page"]["next_cursor"].clone();
        if cursor.is_null() {
            break;
        }
        assert!(pages < 20);
    }
    assert!(pages > 1);
    assert_eq!(ids.len(), 12);
}
#[test]
fn architecture_truncation_ambiguity_and_stale_generations_cannot_be_clean() {
    let (temp, service) = indexed(&[
        (
            "ui/a.py",
            "from db.a import save\ndef render():\n    save()\ndef other():\n    save()\n",
        ),
        ("db/a.py", "def save():\n    pass\n"),
    ]);
    let report = service
        .execute("check", &json!({"rules":[rule()],"max_violations":1}))
        .unwrap();
    assert_eq!(report["data"]["exit_code"], 10);
    assert_eq!(report["data"]["complete"], false);
    assert_eq!(report["truncated"], true);
    assert_eq!(report["data"]["evaluated"][0]["complete"], false);
    let mut safe = rule();
    safe["to"]["path"] = json!("other/**");
    fs::write(temp.path().join("db/a.py"), "def changed():\n    pass\n").unwrap();
    let stale = service.execute("check", &json!({"rules":[safe]})).unwrap();
    assert_eq!(stale["index_status"], "stale");
    assert_eq!(stale["data"]["exit_code"], 7);
    assert_eq!(stale["data"]["passed"], false);
    let (_ambiguous_temp, ambiguous) = indexed(&[
        (
            "ui/view.py",
            "from db.a import save\nfrom db.b import save\ndef render():\n    save()\n",
        ),
        ("db/a.py", "def save():\n    pass\n"),
        ("db/b.py", "def save():\n    pass\n"),
    ]);
    let uncertain = ambiguous
        .execute("check", &json!({"rules":[rule()]}))
        .unwrap();
    assert_eq!(uncertain["data"]["exit_code"], 7, "{uncertain:#}");
    assert!(
        uncertain["data"]["uncertain"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u["resolution"] == "ambiguous")
    );
    assert!(
        uncertain["data"]["violations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
#[test]
fn common_deadline_and_policy_overrides_are_validated() {
    let source = (0..4000)
        .map(|n| format!("def item_{n}():\n    pass\n"))
        .collect::<String>();
    let (_temp, service) = indexed(&[("many.py", &source)]);
    let error = service
        .execute("query", &json!({"text":"item","timeout_ms":1}))
        .unwrap_err();
    assert_eq!(error.exit, 9);
    for args in [
        json!({"text":"item","timeout_ms":600001}),
        json!({"text":"item","max_response_bytes":16777217}),
        json!({"text":"item","limit":0}),
    ] {
        assert_eq!(service.execute("query", &args).unwrap_err().exit, 2);
    }
}
#[test]
fn common_context_has_actual_reference_and_type_edges() {
    let (_temp, service) = indexed(&[(
        "a.py",
        "class Item:\n    pass\ndef consume(value: Item):\n    return value\ndef call():\n    consume(Item())\n",
    )]);
    let context = service
        .execute("context", &json!({"symbol":"consume"}))
        .unwrap();
    assert!(!context["data"]["callers"].as_array().unwrap().is_empty());
    assert!(context["data"]["references"].is_array());
    assert!(context["data"]["types"].is_array());
    for edge in context["data"]["types"].as_array().unwrap() {
        assert_eq!(edge["kind"], "USES_TYPE");
        assert!(!edge["evidence"].as_str().unwrap().is_empty());
    }
}

#[test]
fn framework_binding_order_shadowing_and_dynamic_method_lists_do_not_become_routes() {
    let (_temp, service) = indexed(&[
        (
            "late.py",
            "from fastapi import FastAPI\n@app.get('/late')\ndef handler():\n    pass\napp = FastAPI()\n",
        ),
        (
            "flask_api.py",
            "from flask import Flask\napp = Flask(__name__)\n@app.route('/dynamic', methods=['GET', METHODS])\ndef handler():\n    pass\n",
        ),
        (
            "late.js",
            "import express from 'express';\nconst app = express();\napp.get('/late-arrow', handler);\nconst handler = () => {};\n",
        ),
        (
            "nested.py",
            "from fastapi import FastAPI\napp = FastAPI()\ndef factory():\n    @app.get('/nested')\n    def handler():\n        pass\n",
        ),
        (
            "overwritten.py",
            "from fastapi import FastAPI\napp = FastAPI()\nfrom fake import app\n@app.get('/overwritten')\ndef handler():\n    pass\n",
        ),
    ]);
    let routes = service.execute("routes", &json!({})).unwrap();
    assert!(
        routes["data"]["items"].as_array().unwrap().is_empty(),
        "{routes:#}"
    );
    assert_eq!(routes["partial"], true);
}
#[test]
fn test_framework_shadowing_is_not_a_test_association() {
    let (_temp, service) = indexed(&[(
        "test_shadow.py",
        "import unittest\nunittest = Fake\ndef target():\n    pass\nclass LooksLikeTests(unittest.TestCase):\n    def test_target(self):\n        target()\n",
    )]);
    let context = service
        .execute("context", &json!({"symbol":"target"}))
        .unwrap();
    assert!(
        context["data"]["tests"].as_array().unwrap().is_empty(),
        "{context:#}"
    );
    assert!(
        context["data"]["test_associations"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}
#[test]
fn framework_module_alias_commonjs_and_typescript_are_ast_evidenced() {
    let (_temp, service) = indexed(&[
        (
            "module.py",
            "import fastapi as framework\napp = framework.FastAPI()\n@app.post('/python')\ndef handler():\n    pass\n",
        ),
        (
            "common.js",
            "const express = require('express');\nconst app = express();\nfunction handler() {}\napp.put('/common', handler);\n",
        ),
        (
            "typed.ts",
            "import express from 'express';\nconst app = express();\nfunction handler(): void {}\napp.delete('/typed', handler);\n",
        ),
    ]);
    let routes = service.execute("routes", &json!({})).unwrap();
    assert_eq!(
        routes["data"]["items"].as_array().unwrap().len(),
        3,
        "{routes:#}"
    );
    for item in routes["data"]["items"].as_array().unwrap() {
        assert_eq!(item["resolution"], "exact");
        assert_eq!(
            item["provenance"]["generation_id"],
            service.snapshot.generation_id
        );
    }
}

fn route_table(service: &Service) -> Vec<(String, String, String, String)> {
    let result = service
        .execute("routes", &json!({"limit":500,"include_processes":false}))
        .unwrap();
    result["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["http_method"].as_str().unwrap().to_owned(),
                r["path"].as_str().unwrap().to_owned(),
                r["resolution"].as_str().unwrap().to_owned(),
                r["mounted"].to_string(),
            )
        })
        .collect()
}
fn row(m: &str, p: &str, r: &str, mounted: &str) -> (String, String, String, String) {
    (m.into(), p.into(), r.into(), mounted.into())
}
#[test]
fn fastapi_router_prefix_and_mounts_compose_best_effort() {
    let (_temp, service) = indexed(&[
        (
            "app/main.py",
            "from fastapi import FastAPI\nfrom app.users import router as users_router\nfrom app import items\nimport app.admin\napp = FastAPI()\napp.include_router(users_router, prefix='/api')\napp.include_router(items.router)\n@app.get('/health')\ndef health():\n    pass\n",
        ),
        (
            "app/users.py",
            "from fastapi import APIRouter\nPREFIX = '/users'\nrouter: Final = APIRouter(prefix=PREFIX)\n@router.get('/{id}')\ndef read_user(id):\n    pass\n@router.post('')\nasync def create_user():\n    pass\n",
        ),
        (
            "app/items.py",
            "from fastapi import APIRouter\nrouter = APIRouter(prefix='/items')\n@router.delete('/{id}')\ndef drop(id):\n    pass\n",
        ),
        (
            "app/orphan.py",
            "from fastapi import APIRouter\nrouter = APIRouter(prefix='/orphan')\n@router.get('/x')\ndef x():\n    pass\n",
        ),
        (
            "app/dynamic.py",
            "from fastapi import APIRouter\nimport os\nrouter = APIRouter(prefix=os.environ['P'])\n@router.get('/y')\ndef y():\n    pass\n",
        ),
        (
            "app/local.py",
            "from fastapi import FastAPI, APIRouter\napp = FastAPI()\nr = APIRouter(prefix='/v1')\napp.include_router(r, prefix='/api')\n@r.put('/z')\ndef z():\n    pass\n",
        ),
    ]);
    let table = route_table(&service);
    // Mounted across modules by name: inferred, mounted, full path.
    assert!(
        table.contains(&row("GET", "/api/users/{id}", "inferred", "true")),
        "{table:?}"
    );
    assert!(
        table.contains(&row("POST", "/api/users", "inferred", "true")),
        "{table:?}"
    );
    assert!(
        table.contains(&row("DELETE", "/items/{id}", "inferred", "true")),
        "{table:?}"
    );
    // Same file, literal everything: exact.
    assert!(
        table.contains(&row("PUT", "/api/v1/z", "exact", "true")),
        "{table:?}"
    );
    assert!(
        table.contains(&row("GET", "/health", "exact", "true")),
        "{table:?}"
    );
    // Never mounted: reported router-relative, flagged, never exact.
    assert!(
        table.contains(&row("GET", "/orphan/x", "inferred", "false")),
        "{table:?}"
    );
    // A non-literal prefix keeps the route with a partial path and a note.
    let dynamic = service
        .execute(
            "routes",
            &json!({"path_prefix":"/y","include_processes":false}),
        )
        .unwrap();
    let item = &dynamic["data"]["items"][0];
    assert_eq!(item["resolution"], "inferred");
    assert_eq!(item["mounted"], false);
    assert!(item["notes"].to_string().contains("not a static string"));
    for r in service.execute("routes", &json!({"limit":500})).unwrap()["data"]["items"]
        .as_array()
        .unwrap()
    {
        assert!(!r["handler_id"].as_str().unwrap().is_empty());
    }
}
#[test]
fn flask_blueprints_and_express_routers_compose() {
    let (_temp, service) = indexed(&[
        (
            "web/__init__.py",
            "from flask import Flask\nfrom web.shop import bp\napp = Flask(__name__)\napp.register_blueprint(bp, url_prefix='/shop')\n",
        ),
        (
            "web/shop.py",
            "from flask import Blueprint\nbp = Blueprint('shop', __name__)\n@bp.route('/cart', methods=['GET', 'POST'])\ndef cart():\n    pass\n@bp.get('/items')\ndef items():\n    pass\n@bp.route('/dyn', methods=METHODS)\ndef dyn():\n    pass\n",
        ),
        (
            "srv/app.js",
            "import express from 'express';\nimport users from './users';\nconst app = express();\napp.use('/api', users);\nfunction ping() {}\napp.get('/ping', ping);\n",
        ),
        (
            "srv/users.js",
            "import { Router } from 'express';\nconst router = Router();\nfunction list() {}\nfunction create() {}\nrouter.get('/users', list);\nrouter.post('/users', (a, b) => 1, create);\nrouter.get('/dynamic', makeHandler());\nexport default router;\n",
        ),
        (
            "srv/loose.ts",
            "import * as express from 'express';\nconst loose = express.Router();\nfunction h(): void {}\nloose.get('/loose', h);\n",
        ),
    ]);
    let table = route_table(&service);
    assert!(
        table.contains(&row("GET", "/shop/cart", "inferred", "true")),
        "{table:?}"
    );
    assert!(
        table.contains(&row("POST", "/shop/cart", "inferred", "true")),
        "{table:?}"
    );
    assert!(
        table.contains(&row("GET", "/shop/items", "inferred", "true")),
        "{table:?}"
    );
    assert!(
        !table.iter().any(|r| r.1.contains("dyn")),
        "dynamic method list must not become a route: {table:?}"
    );
    assert!(
        table.contains(&row("GET", "/api/users", "inferred", "true")),
        "{table:?}"
    );
    assert!(
        table.contains(&row("POST", "/api/users", "inferred", "true")),
        "{table:?}"
    );
    assert!(
        table.contains(&row("GET", "/ping", "exact", "true")),
        "{table:?}"
    );
    assert!(
        table.contains(&row("GET", "/loose", "inferred", "false")),
        "{table:?}"
    );
    assert!(!table.iter().any(|r| r.1.ends_with("/dynamic")));
}
const NEST_CONTROLLER: &str = "import { Controller, Get, Post, Param } from '@nestjs/common';\n@Controller({ path: 'tasks', version: '1' })\nexport class TasksController {\n  @Get()\n  list() { return []; }\n  @Get(':id')\n  one(@Param('id') id: string) { return id; }\n  @Post('bulk')\n  bulk() {}\n  helper() {}\n}\n@Controller('plain')\nclass PlainController {\n  @Get('x')\n  x() {}\n  @Get(DYNAMIC)\n  y() {}\n}\n";
#[test]
fn nestjs_controller_and_method_decorators_compose_with_handler_symbols() {
    let (_temp, service) = indexed(&[
        ("src/tasks.controller.ts", NEST_CONTROLLER),
        (
            "src/fake.ts",
            "import { Get } from './mine';\nclass NotNest {\n  @Get('nope')\n  x() {}\n}\n",
        ),
    ]);
    let result = service
        .execute("routes", &json!({"framework":"nestjs"}))
        .unwrap();
    let items = result["data"]["items"].as_array().unwrap();
    let find = |m: &str, p: &str| {
        items
            .iter()
            .find(|r| r["http_method"] == m && r["path"] == p)
            .unwrap_or_else(|| panic!("{m} {p} missing: {result:#}"))
    };
    for (m, p, handler) in [
        ("GET", "/tasks", "list"),
        ("GET", "/tasks/:id", "one"),
        ("POST", "/tasks/bulk", "bulk"),
        ("GET", "/plain/x", "x"),
    ] {
        let r = find(m, p);
        assert_eq!(r["framework"], "nestjs");
        let symbol = service
            .snapshot
            .symbol(r["handler_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(symbol.name, handler);
        assert_eq!(symbol.kind, "method");
    }
    // A declared version means the public URL may differ: not exact. No version: exact.
    assert_eq!(find("GET", "/tasks")["resolution"], "inferred");
    assert_eq!(find("GET", "/plain/x")["resolution"], "exact");
    assert!(items.iter().all(|r| r["path"] != "/nope"));
    assert_eq!(items.len(), 4, "{items:?}");
    assert!(
        result["data"]["diagnostics"]
            .to_string()
            .contains("dynamic or unsupported route decorator"),
        "{result:#}"
    );
}
#[test]
fn routes_page_without_renderering_the_whole_listing() {
    let source = format!(
        "from fastapi import APIRouter\nrouter = APIRouter(prefix='/p')\n{}",
        (0..30)
            .map(|n| format!("@router.get('/r{n:02}')\ndef route_{n}():\n    pass\n"))
            .collect::<String>()
    );
    let (_temp, service) = indexed(&[("api.py", &source)]);
    let first = service.execute("routes", &json!({"limit":10})).unwrap();
    assert_eq!(first["data"]["items"].as_array().unwrap().len(), 10);
    assert_eq!(first["data"]["total"], 30);
    let cursor = first["page"]["next_cursor"].clone();
    assert!(cursor.is_string());
    let second = service
        .execute("routes", &json!({"limit":10,"cursor":cursor}))
        .unwrap();
    assert_eq!(second["data"]["items"][0]["path"], "/p/r10");
    let all = service.execute("routes", &json!({"limit":2000})).unwrap();
    assert_eq!(all["data"]["items"].as_array().unwrap().len(), 30);
    assert!(all["page"]["next_cursor"].is_null());
}
#[test]
fn files_without_framework_facts_are_never_read() {
    // A candidate is chosen from index facts; this file is stale on disk but not a candidate,
    // so it must not even produce a diagnostic.
    let (temp, service) = indexed(&[
        ("plain.py", "def f():\n    pass\n"),
        (
            "api.py",
            "from fastapi import FastAPI\napp = FastAPI()\n@app.get('/a')\ndef a():\n    pass\n",
        ),
    ]);
    fs::write(temp.path().join("plain.py"), "# changed\n").unwrap();
    let result = service.execute("routes", &json!({})).unwrap();
    assert_eq!(result["data"]["items"].as_array().unwrap().len(), 1);
    assert!(
        result["data"]["diagnostics"].as_array().unwrap().is_empty(),
        "{result:#}"
    );
}

#[test]
fn import_cycles_are_found_with_a_real_closed_path_and_acyclic_code_is_clean() {
    let cycle_rule = json!({"rules_version":"1.0","rules":[{"id":"no-cycles","kind":"forbid_cycles","from":{"path":"**"},"to":{"path":"**"},"edge_kinds":["IMPORTS"]}]});
    let (_t, service) = indexed(&[
        (
            "pkg/a.py",
            "from pkg import b\n\n\ndef one():\n    return b.two()\n",
        ),
        (
            "pkg/b.py",
            "from pkg import a\n\n\ndef two():\n    return a.one()\n",
        ),
        (
            "pkg/c.py",
            "from pkg import a\n\n\ndef three():\n    return a.one()\n",
        ),
        ("pkg/__init__.py", ""),
    ]);
    let result = service.execute("check", &cycle_rule).unwrap();
    let violations = result["data"]["violations"].as_array().unwrap();
    assert_eq!(violations.len(), 1, "{result:#}");
    let v = &violations[0];
    assert_eq!(v["cycle_size"], 2);
    let files: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f.as_str())
        .collect();
    assert_eq!(
        files,
        vec!["pkg/a.py", "pkg/b.py"],
        "c.py only depends on the cycle"
    );
    assert_eq!(v["edge_path"].as_array().unwrap().len(), 2);
    assert!(
        v["edges"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["kind"] == "IMPORTS")
    );
    assert_eq!(result["data"]["exit_code"], 10);
    // Without the back edge there is no cycle.
    let (_t2, clean) = indexed(&[
        ("pkg/a.py", "def one():\n    return 1\n"),
        (
            "pkg/b.py",
            "from pkg import a\n\n\ndef two():\n    return a.one()\n",
        ),
        ("pkg/__init__.py", ""),
    ]);
    let ok = clean.execute("check", &cycle_rule).unwrap();
    assert!(
        ok["data"]["violations"].as_array().unwrap().is_empty(),
        "{ok:#}"
    );
    jsonschema::validator_for(&crate::response_schema("check"))
        .unwrap()
        .validate(&result)
        .unwrap();
}
