use super::*;

fn cluster_source(prefix: &str, other: Option<&str>) -> String {
    // Five functions that call each other densely, one of which optionally reaches into another module.
    let mut s = String::new();
    if let Some(o) = other {
        s.push_str(&format!("from {o}.core import {o}_f0\n"));
    }
    for i in 0..5 {
        s.push_str(&format!("def {prefix}_f{i}():\n"));
        for j in 0..5 {
            if j != i {
                s.push_str(&format!("    {prefix}_f{j}()\n"));
            }
        }
        if let (0, Some(o)) = (i, other) {
            s.push_str(&format!("    {o}_f0()\n"));
        }
    }
    s
}
fn project() -> (TempDir, Service) {
    indexed(&[
        ("alpha/core.py", &cluster_source("alpha", None)),
        ("beta/core.py", &cluster_source("beta", Some("alpha"))),
        (
            "api.py",
            "from fastapi import FastAPI\nfrom beta.core import beta_f1\napp = FastAPI()\n@app.get('/go')\ndef go():\n    beta_f1()\n",
        ),
        (
            "tests/test_core.py",
            "from beta.core import beta_f2\ndef test_it():\n    beta_f2()\n",
        ),
    ])
}
fn names(item: &Value) -> Vec<String> {
    item["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn communities_separate_densely_connected_groups_and_are_deterministic() {
    let (_temp, service) = project();
    let args = json!({"min_size":3,"limit":50});
    let first = service.execute("communities", &args).unwrap();
    let items = first["data"]["items"].as_array().unwrap();
    assert!(items.len() >= 2, "{first:#}");
    let of = |name: &str| {
        items
            .iter()
            .find(|c| {
                c["top_symbols"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|s| s["name"].as_str().is_some_and(|n| n.starts_with(name)))
            })
            .map(|c| c["community_id"].as_str().unwrap().to_owned())
    };
    let (alpha, beta) = (of("alpha_f"), of("beta_f"));
    assert!(alpha.is_some() && beta.is_some(), "{first:#}");
    assert_ne!(alpha, beta, "dense groups must not merge: {first:#}");
    for c in items {
        assert!(c["size"].as_u64().unwrap() >= 3);
        let cohesion = c["cohesion"].as_f64().unwrap();
        assert!((0.0..=1.0).contains(&cohesion));
        assert!(!c["name"].as_str().unwrap().is_empty());
    }
    assert_eq!(first["data"]["summary"]["algorithm"], "louvain-v1");
    let second = service.execute("communities", &args).unwrap();
    assert_eq!(first["data"], second["data"], "same graph, same clusters");
    // Detail by id prefix lists the members.
    let id = alpha.unwrap();
    let detail = service
        .execute("communities", &json!({"community":&id[..8],"limit":100}))
        .unwrap();
    assert_eq!(detail["data"]["mode"], "detail");
    assert_eq!(detail["data"]["community"]["community_id"], id);
    let members = detail["data"]["items"].as_array().unwrap();
    assert!(
        members.iter().all(|m| m["file_path"] == "alpha/core.py"),
        "{detail:#}"
    );
    assert!(
        service
            .execute("communities", &json!({"community":"zzzzzz"}))
            .is_err()
    );
}
#[test]
fn communities_page_with_pinned_cursors() {
    let (_temp, service) = project();
    let first = service
        .execute("communities", &json!({"min_size":1,"limit":1}))
        .unwrap();
    assert_eq!(first["data"]["items"].as_array().unwrap().len(), 1);
    let cursor = first["page"]["next_cursor"].clone();
    assert!(cursor.is_string(), "{first:#}");
    let second = service
        .execute(
            "communities",
            &json!({"min_size":1,"limit":1,"cursor":cursor}),
        )
        .unwrap();
    assert_ne!(
        first["data"]["items"][0]["community_id"],
        second["data"]["items"][0]["community_id"]
    );
    assert!(
        service
            .execute(
                "communities",
                &json!({"min_size":1,"limit":1,"cursor":"kx1.bad.1"})
            )
            .is_err()
    );
}
#[test]
fn flows_follow_resolved_calls_from_routes_and_report_crossings() {
    let (_temp, service) = project();
    let result = service.execute("flows", &json!({"limit":50})).unwrap();
    let items = result["data"]["items"].as_array().unwrap();
    let route = items
        .iter()
        .find(|f| f["entry_kind"] == "route")
        .unwrap_or_else(|| panic!("{result:#}"));
    assert_eq!(route["entry"]["name"], "go");
    assert_eq!(route["routes"][0], "GET /go");
    let steps = names(route);
    assert_eq!(steps[0], "go");
    assert!(
        steps.contains(&"beta_f1".to_owned()) && steps.contains(&"alpha_f0".to_owned()),
        "{steps:?}"
    );
    assert!(route["step_count"].as_u64().unwrap() >= 3);
    assert!(route["file_count"].as_u64().unwrap() >= 3);
    assert!(route["community_count"].as_u64().unwrap() >= 2, "{route:#}");
    // Depth ordering and the entry step carry no relationship.
    assert!(route["steps"][0]["resolution"].is_null());
    let depths: Vec<u64> = route["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["depth"].as_u64().unwrap())
        .collect();
    assert!(depths.windows(2).all(|w| w[0] <= w[1]));
    for step in &route["steps"].as_array().unwrap()[1..] {
        assert!(matches!(
            step["resolution"].as_str(),
            Some("exact" | "inferred")
        ));
    }
    // Test entry points are left out unless requested.
    assert!(
        items
            .iter()
            .all(|f| f["entry"]["file_path"] != "tests/test_core.py")
    );
    // Deterministic order.
    let again = service.execute("flows", &json!({"limit":50})).unwrap();
    assert_eq!(result["data"], again["data"]);
}
#[test]
fn flow_bounds_are_explicit_and_marked() {
    let (_temp, service) = project();
    let shallow = service
        .execute("flows", &json!({"kind":"route","depth":1,"min_steps":1}))
        .unwrap();
    let flow = &shallow["data"]["items"][0];
    assert_eq!(flow["depth"], 1);
    assert_eq!(flow["truncated"], true, "{flow:#}");
    assert_eq!(flow["step_count"], 2);
    let capped = service
        .execute("flows", &json!({"kind":"route","max_steps":3}))
        .unwrap();
    let flow = &capped["data"]["items"][0];
    assert_eq!(flow["step_count"], 3);
    assert_eq!(flow["truncated"], true);
    let none = service
        .execute("flows", &json!({"kind":"route","min_steps":50}))
        .unwrap();
    assert!(none["data"]["items"].as_array().unwrap().is_empty());
    assert!(service.execute("flows", &json!({"depth":0})).is_err());
    assert!(service.execute("flows", &json!({"kind":"bogus"})).is_err());
}
#[test]
fn explicit_entry_and_test_inclusion() {
    let (_temp, service) = project();
    let one = service
        .execute("flows", &json!({"entry":"beta_f3"}))
        .unwrap();
    let items = one["data"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["entry_kind"], "selected");
    assert_eq!(items[0]["entry"]["name"], "beta_f3");
    assert!(
        service
            .execute("flows", &json!({"entry":"no_such_symbol"}))
            .is_err()
    );
    let with_tests = service
        .execute(
            "flows",
            &json!({"include_tests":true,"min_steps":2,"limit":100}),
        )
        .unwrap();
    assert!(
        with_tests["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["entry"]["file_path"] == "tests/test_core.py")
    );
}
#[test]
fn many_unresolved_calls_are_reported_not_hidden() {
    let (_temp, service) = indexed(&[(
        "a.py",
        "def one():\n    missing_a()\n    missing_b()\n    two()\ndef two():\n    missing_c()\n    three()\ndef three():\n    missing_d()\n",
    )]);
    let result = service.execute("flows", &json!({"entry":"one"})).unwrap();
    let flow = &result["data"]["items"][0];
    assert_eq!(flow["partial"], true);
    assert!(flow["unresolved_calls"].as_u64().unwrap() >= 3, "{flow:#}");
    assert_eq!(result["partial"], true);
    assert!(
        result["warnings"].to_string().contains("unresolved"),
        "{result:#}"
    );
}

#[test]
fn rich_outputs_validate_against_the_exported_schemas() {
    let (_temp, service) = project();
    let list = service
        .execute("communities", &json!({"min_size":3}))
        .unwrap();
    let id = list["data"]["items"][0]["community_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let detail = service
        .execute("communities", &json!({"community":id,"limit":3}))
        .unwrap();
    let flows = service.execute("flows", &json!({})).unwrap();
    assert!(!flows["data"]["items"].as_array().unwrap().is_empty());
    for (op, result) in [
        ("communities", list),
        ("communities", detail),
        ("flows", flows),
    ] {
        let validator = jsonschema::validator_for(&response_schema(op)).unwrap();
        assert!(
            validator.is_valid(&result),
            "{op}: {}\n{result:#}",
            validator
                .iter_errors(&result)
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
}
