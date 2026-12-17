//! Compare local embedding models on a labelled concept-search set. Dev tool, not shipped.
//! cargo run --release -p kortex-search --features local-embeddings --example model_bench -- <model-dir> <mean|cls> <bench.json> [max_tokens]
use kortex_search::{
    hybrid::{Artifact, LocalEmbedder, LocalModelManifest},
    local::NativeBert,
};
use serde_json::Value;
use std::{path::PathBuf, time::Instant};

fn artifact(dir: &std::path::Path, name: &str) -> Artifact {
    let path = dir.join(name);
    Artifact {
        blake3: blake3::hash(&std::fs::read(&path).unwrap())
            .to_hex()
            .to_string(),
        path,
    }
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&a[1]).canonicalize().unwrap();
    let max_tokens: usize = a.get(4).and_then(|v| v.parse().ok()).unwrap_or(64);
    let manifest = LocalModelManifest {
        schema_version: "1.0".into(),
        model_id: a[1].clone(),
        revision: "bench".into(),
        license: "bench".into(),
        architecture: "bert".into(),
        model: artifact(
            &dir,
            &std::env::var("MODEL_FILE").unwrap_or("model.safetensors".into()),
        ),
        tokenizer: artifact(&dir, "tokenizer.json"),
        config: artifact(&dir, "config.json"),
        dimensions: 384,
        max_tokens,
        pooling: if a[2] == "cls" {
            "cls_l2"
        } else {
            "attention_mean_l2"
        }
        .into(),
    };
    let t0 = Instant::now();
    let mut model = NativeBert::load(manifest).expect("load");
    println!("load {:.0} ms", t0.elapsed().as_secs_f64() * 1000.0);
    let data: Value = serde_json::from_slice(&std::fs::read(&a[3]).unwrap()).unwrap();
    let cards = data["cards"].as_array().unwrap();
    let prefix = if a[1].contains("bge") {
        "Represent this sentence for searching relevant passages: "
    } else {
        ""
    };
    let t = Instant::now();
    let vecs: Vec<Vec<f32>> = cards
        .iter()
        .map(|c| model.embed(c["text"].as_str().unwrap()).unwrap())
        .collect();
    let per = t.elapsed().as_secs_f64() * 1000.0 / cards.len() as f64;
    println!(
        "embedded {} cards, {:.2} ms/card ({:.0}/s)",
        cards.len(),
        per,
        1000.0 / per
    );
    let (mut p10, mut p20, mut hit, mut n) = (0.0, 0.0, 0.0, 0.0);
    for q in data["queries"].as_array().unwrap() {
        let qv = model
            .embed(&format!("{prefix}{}", q["q"].as_str().unwrap()))
            .unwrap();
        let exp: std::collections::HashSet<&str> = q["exp"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let mut s: Vec<(f32, usize)> = vecs
            .iter()
            .enumerate()
            .map(|(i, v)| (v.iter().zip(&qv).map(|(x, y)| x * y).sum(), i))
            .collect();
        s.sort_by(|x, y| y.0.total_cmp(&x.0));
        let rel = |k: usize| {
            s.iter()
                .take(k)
                .filter(|(_, i)| exp.contains(cards[*i]["id"].as_str().unwrap()))
                .count() as f64
                / k as f64
        };
        let (a10, a20) = (rel(10), rel(20));
        p10 += a10;
        p20 += a20;
        hit += f64::from(a10 > 0.0);
        n += 1.0;
        let top: Vec<_> = s
            .iter()
            .take(4)
            .map(|(_, i)| cards[*i]["name"].as_str().unwrap())
            .collect();
        println!(
            "  P@10 {a10:.2}  {:32} -> {}",
            q["q"].as_str().unwrap(),
            top.join(", ")
        );
    }
    println!(
        "MEAN P@10 {:.3}  P@20 {:.3}  hit@10 {:.2}  over {} queries",
        p10 / n,
        p20 / n,
        hit / n,
        n as usize
    );
}
