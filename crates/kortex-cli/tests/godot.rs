//! Exercise discovery, parsing, graph resolution and persisted CLI queries together.
mod support;
use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn run(root: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_kortex"))
        .current_dir(root)
        .env("KORTEX_REGISTRY", root.join("registry.db"))
        .args(["--repo", ".", "--json"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {} {}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn godot_project_links_and_refresh() {
    let dir = support::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join(".godot")).unwrap();
    fs::write(root.join(".gitignore"), ".kortex/\nregistry.db*\n").unwrap();
    for (path, source) in [
        (
            "project.godot",
            r#"config_version=5
[application]
run/main_scene="res://map.tscn"
[autoload]
Saves="*res://save.gd"
"#,
        ),
        (
            "map.gd",
            r#"class_name MapView
extends Node
signal waypoint_changed
@export var scale_factor: float = 1.0
const INFO = preload("res://info.tres")
func update_waypoint():
    refresh_map()
    Saves.save_waypoint()
    waypoint_changed.emit()
func refresh_map():
    pass
func on_changed():
    pass
"#,
        ),
        (
            "save.gd",
            r#"extends Node
func save_waypoint():
    pass
"#,
        ),
        (
            "map.tscn",
            r#"[gd_scene load_steps=2 format=3]
[ext_resource type="Script" path="res://map.gd" id="1_map"]
[node name="Map" type="Node"]
script = ExtResource("1_map")
[connection signal="waypoint_changed" from="." to="." method="on_changed"]
"#,
        ),
        (
            "info.tres",
            r#"[gd_resource type="Resource" format=3]
[resource]
resource_name = "Info"
"#,
        ),
        (
            "child.gd",
            r#"extends MapView
"#,
        ),
        (
            ".godot/cache.gd",
            r#"func bogus():
    pass
"#,
        ),
    ] {
        fs::write(root.join(path), source).unwrap();
    }
    let indexed = run(root, &["index", ".", "--verify"]);
    assert_eq!(indexed["files"], 6, "{indexed}");
    assert_eq!(indexed["diagnostic_count"], 0, "{indexed}");
    let query = run(root, &["query", "scale_factor"]);
    assert_eq!(query["data"]["items"][0]["symbol"]["span"]["start_line"], 4);
    let trace = |from: &str, to: &str| {
        run(
            root,
            &["--require-fresh", "trace", "--from", from, "--to", to],
        )["data"]["found"]
            .as_bool()
            .unwrap()
    };
    for (from, to) in [
        ("map.gd:update_waypoint", "map.gd:refresh_map"),
        ("map.gd:update_waypoint", "map.gd:waypoint_changed"),
        ("map.gd:update_waypoint", "save.gd:save_waypoint"),
        ("map.tscn", "map.gd:on_changed"),
        ("map.gd:INFO", "info.tres"),
        ("project.godot", "map.tscn"),
        ("child.gd", "map.gd:MapView"),
    ] {
        assert!(trace(from, to), "{from} -> {to}");
    }
    fs::write(root.join("project.godot"), "config_version=5\n").unwrap();
    let refreshed = run(root, &["index", ".", "--verify"]);
    assert_eq!(refreshed["parsed"], 1);
    assert!(!trace("map.gd:update_waypoint", "save.gd:save_waypoint"));
}
