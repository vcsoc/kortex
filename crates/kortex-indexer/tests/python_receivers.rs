//! Python calls on a local whose class is stated (annotation) or evident (constructor call) resolve to that
//! class's method; calls on anything else stay unresolved instead of being guessed.
use kortex_config::Config;
use kortex_core::Snapshot;
use kortex_indexer::{Options, index};
use std::fs;

fn graph(files: &[(&str, &str)]) -> Snapshot {
    let root = tempfile::tempdir().unwrap();
    for (path, source) in files {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    index(
        root.path(),
        &Config::default(),
        &Options {
            keep_locals: true,
            ..Options::default()
        },
    )
    .unwrap()
    .snapshot
}

const PROC: &str = "class Processor:\n    def __init__(self, data):\n        self.data = data\n\n    def run(self, request):\n        return self.step(request)\n\n    def step(self, request):\n        return request\n\n\ndef make_processor(data):\n    return Processor(data)\n";

fn call_target<'a>(s: &'a Snapshot, from: &str, name: &str) -> Option<(&'a str, String)> {
    let source = s
        .symbols()
        .find(|x| x.name == from && x.kind == "function")?;
    let edge = s.edges.iter().find(|e| {
        e.kind == "CALLS"
            && e.source_id == source.symbol_id
            && e.evidence.contains(name)
            && !e.evidence.contains(&format!("::{name}(external"))
            && e.evidence.contains("::")
    })?;
    let target = edge.target_id.as_deref().and_then(|id| s.symbol(id));
    Some((
        edge.resolution.as_str(),
        target.map_or_else(String::new, |t| t.qualified_name.clone()),
    ))
}

#[test]
fn constructor_call_and_annotation_type_the_receiver_even_under_final_and_optional() {
    let s = graph(&[
        ("pkg/__init__.py", ""),
        ("pkg/proc.py", PROC),
        (
            "pkg/server.py",
            "from typing import Final, Optional\nfrom pkg.proc import Processor\n\n\nasync def handler(request, data):\n    worker: Final = Processor(data=data)\n    return await worker.run(request=request)\n\n\ndef annotated(p: Optional[Processor], q: \"Processor\"):\n    p.step(1)\n    q.step(2)\n\n\ndef plain():\n    w = Processor(1)\n    return w.run(2)\n",
        ),
    ]);
    for (from, method) in [("handler", "run"), ("plain", "run")] {
        let (resolution, target) =
            call_target(&s, from, method).unwrap_or_else(|| panic!("no {from} -> {method} edge"));
        assert_eq!(resolution, "exact", "{from}");
        assert_eq!(target, "Processor::run");
    }
    let annotated_calls: Vec<_> = s
        .edges
        .iter()
        .filter(|e| e.kind == "CALLS" && e.evidence.contains("::step"))
        .filter(|e| {
            s.symbol(&e.source_id)
                .is_some_and(|x| x.name == "annotated")
        })
        .collect();
    assert_eq!(annotated_calls.len(), 2);
    assert!(
        annotated_calls.iter().all(|e| e.resolution == "exact"
            && e.target_id
                .as_deref()
                .and_then(|t| s.symbol(t))
                .is_some_and(|t| t.qualified_name == "Processor::step")),
        "{annotated_calls:#?}"
    );
}

#[test]
fn untyped_and_function_returned_receivers_are_not_guessed() {
    let s = graph(&[
        ("pkg/__init__.py", ""),
        ("pkg/proc.py", PROC),
        (
            "pkg/other.py",
            "from pkg.proc import Processor, make_processor\n\n\ndef untyped(z):\n    return z.run(1)\n\n\ndef via_factory(data):\n    w = make_processor(data)\n    return w.run(1)\n",
        ),
    ]);
    for from in ["untyped", "via_factory"] {
        let edge = s
            .edges
            .iter()
            .find(|e| {
                e.kind == "CALLS"
                    && e.evidence.contains("::run")
                    && s.symbol(&e.source_id).is_some_and(|x| x.name == from)
            })
            .unwrap_or_else(|| panic!("no edge for {from}"));
        assert_ne!(
            edge.resolution, "exact",
            "{from} must not be tied to Processor::run"
        );
        assert!(edge.target_id.is_none(), "{from}: {edge:?}");
    }
}
