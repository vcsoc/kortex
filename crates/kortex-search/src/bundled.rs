//! The embedding model that ships inside Kortex: all-MiniLM-L6-v2 (Apache-2.0), with its 2-D
//! weights stored as float16 (see `model/README.md`). Compiled into the binary, run on the CPU by
//! the fixed native BERT engine; nothing is downloaded and no network or Python is involved.
use crate::{
    hybrid::{Artifact, LocalModelManifest},
    local::NativeBert,
};
use kortex_core::Result;
use std::path::PathBuf;

static WEIGHTS: &[u8] = include_bytes!("../model/minilm-l6-v2.f16.safetensors");
static TOKENIZER: &[u8] = include_bytes!("../model/tokenizer.json");
static CONFIG: &[u8] = include_bytes!("../model/config.json");

/// Identifies the vectors this model produces. Stored with every vector so a different model or
/// preprocessing never gets mixed with old data.
pub const MODEL_KEY: &str = "all-minilm-l6-v2-f16-mean64-v1";
pub const DIMENSIONS: usize = 384;
pub const MAX_TOKENS: usize = 64;
pub const WEIGHTS_BLAKE3: &str = "7bedabdfc9a83f47a308e6d494938e8fcad4c8cfc15789bc6d9816fedd8383ed";
pub const TOKENIZER_BLAKE3: &str =
    "82483bb4f0bdb81779f295ecc5a93285d2156834e994a2169f9800e4c8f250c1";
pub const CONFIG_BLAKE3: &str = "02ba870d29dc00b373fe71bd273baca30586d6577def4130456e756c7b286890";

pub fn manifest() -> LocalModelManifest {
    let embedded = |name: &str, blake3: &str| Artifact {
        path: PathBuf::from(format!("embedded:{name}")),
        blake3: blake3.to_owned(),
    };
    LocalModelManifest {
        schema_version: "1.0".into(),
        model_id: "sentence-transformers/all-MiniLM-L6-v2".into(),
        revision: "1110a243fdf4706b3f48f1d95db1a4f5529b4d41".into(),
        license: "Apache-2.0".into(),
        architecture: "bert".into(),
        model: embedded("minilm-l6-v2.f16.safetensors", WEIGHTS_BLAKE3),
        tokenizer: embedded("tokenizer.json", TOKENIZER_BLAKE3),
        config: embedded("config.json", CONFIG_BLAKE3),
        dimensions: DIMENSIONS,
        max_tokens: MAX_TOKENS,
        pooling: "attention_mean_l2".into(),
    }
}

/// Load the embedded model (about 0.15 s and ~100 MB of memory; share one instance).
pub fn load() -> Result<NativeBert> {
    NativeBert::from_bytes(manifest(), CONFIG, TOKENIZER, WEIGHTS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b).map(|(x, y)| x * y).sum()
    }

    #[test]
    fn embedded_files_match_their_pinned_digests() {
        assert_eq!(kortex_core::hash(WEIGHTS), WEIGHTS_BLAKE3);
        assert_eq!(kortex_core::hash(TOKENIZER), TOKENIZER_BLAKE3);
        assert_eq!(kortex_core::hash(CONFIG), CONFIG_BLAKE3);
    }

    #[test]
    fn meaning_beats_spelling() {
        let model = load().expect("embedded model loads");
        let query = model.embed_shared("authentication").unwrap();
        assert_eq!(query.len(), DIMENSIONS);
        let norm: f32 = query.iter().map(|v| v * v).sum();
        assert!((norm - 1.0).abs() < 1e-3, "vectors are unit length");
        let related = model
            .embed_shared("function requireAuth: reject requests without a valid login session")
            .unwrap();
        let unrelated = model
            .embed_shared("function renderChart: draw a bar chart of monthly revenue")
            .unwrap();
        assert!(dot(&query, &related) > dot(&query, &unrelated) + 0.1);
    }

    #[test]
    fn one_loaded_model_serves_several_threads() {
        let model = load().unwrap();
        let expected = model.embed_shared("parse the configuration file").unwrap();
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..3)
                .map(|_| {
                    scope.spawn(|| model.embed_shared("parse the configuration file").unwrap())
                })
                .collect();
            for h in handles {
                assert_eq!(h.join().unwrap(), expected);
            }
        });
    }
}
