//! Search by meaning, end to end: build the meaning index after indexing, and answer queries
//! with the embedded model. Layer 1 (deterministic) and the storage live in `kortex-storage`;
//! this module runs the model.
use kortex_core::{Error, Result};
use kortex_search::{bundled, local::NativeBert};
use kortex_storage::{
    Store,
    meaning::{MeaningStatus, QueryEmbedder},
};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Mutex, OnceLock},
    time::Instant,
};

pub use kortex_search::bundled::MODEL_KEY;

/// The embedded model, loaded on first use and then kept (about 100 MB) for the process.
pub struct SharedEmbedder {
    model: OnceLock<std::result::Result<NativeBert, String>>,
    // Embedding is read-only, but one query at a time keeps peak memory and latency predictable.
    gate: Mutex<()>,
}
impl SharedEmbedder {
    pub const fn new() -> Self {
        Self {
            model: OnceLock::new(),
            gate: Mutex::new(()),
        }
    }
    pub fn model(&self) -> Result<&NativeBert> {
        self.model
            .get_or_init(|| bundled::load().map_err(|e| e.to_string()))
            .as_ref()
            .map_err(|message| Error::new("LOCAL_MODEL_UNAVAILABLE", message.clone(), 7))
    }
}
impl Default for SharedEmbedder {
    fn default() -> Self {
        Self::new()
    }
}
impl QueryEmbedder for SharedEmbedder {
    fn model_key(&self) -> &str {
        bundled::MODEL_KEY
    }
    fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        let _one_at_a_time = self.gate.lock().unwrap_or_else(|p| p.into_inner());
        self.model()?
            .embed_shared(&text.chars().take(512).collect::<String>())
    }
}
static SHARED: SharedEmbedder = SharedEmbedder::new();
/// Process-wide embedder for queries (the model loads only when a query needs vectors).
pub fn shared_embedder() -> &'static SharedEmbedder {
    &SHARED
}

/// Create the meaning index for the active generation if it is missing or incomplete: cards and
/// the deterministic term index, then vectors for every card text not embedded before. Vectors are
/// cached by text hash, so re-indexing only embeds what changed. `progress(done, total)` is called
/// while embedding. Derived data only; takes the writer lock.
pub fn build_meaning(
    root: &Path,
    config: &kortex_config::Config,
    progress: &mut dyn FnMut(usize, usize),
) -> Result<Value> {
    let started = Instant::now();
    let mut store = Store::open_with_storage(root, &config.index.storage, true)?;
    let lock = store.writer_lock()?;
    let (generation, cards, built) = store.ensure_meaning_terms(&lock)?;
    let missing = store.cards_missing_vectors(&generation, bundled::MODEL_KEY)?;
    let total = missing.len();
    let mut embedded = 0usize;
    if total > 0 {
        let model = SHARED.model()?;
        let threads = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .clamp(1, 8);
        progress(0, total);
        // Batches keep progress visible and mean an interrupted run still keeps its work.
        for batch in missing.chunks(2000) {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let results: Mutex<Vec<(String, Vec<f32>)>> =
                Mutex::new(Vec::with_capacity(batch.len()));
            let failure: Mutex<Option<Error>> = Mutex::new(None);
            std::thread::scope(|scope| {
                for _ in 0..threads {
                    scope.spawn(|| {
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some((hash, text)) = batch.get(i) else {
                                break;
                            };
                            match model.embed_shared(text) {
                                Ok(v) => results
                                    .lock()
                                    .unwrap_or_else(|p| p.into_inner())
                                    .push((hash.clone(), v)),
                                Err(e) => {
                                    *failure.lock().unwrap_or_else(|p| p.into_inner()) = Some(e);
                                    break;
                                }
                            }
                        }
                    });
                }
            });
            if let Some(error) = failure.into_inner().unwrap_or_else(|p| p.into_inner()) {
                return Err(error);
            }
            let vectors = results.into_inner().unwrap_or_else(|p| p.into_inner());
            embedded += vectors.len();
            store.store_vectors(&lock, bundled::MODEL_KEY, &vectors)?;
            progress(embedded, total);
        }
    } else {
        // Still drop vectors for texts that no longer exist.
        store.store_vectors(&lock, bundled::MODEL_KEY, &[])?;
    }
    let status: MeaningStatus = store.meaning_status(bundled::MODEL_KEY)?;
    Ok(json!({
        "model": bundled::MODEL_KEY,
        "cards": cards,
        "terms_built": built,
        "vectors": status.vectors,
        "embedded_now": embedded,
        "missing_vectors": status.missing_vectors,
        "seconds": (started.elapsed().as_secs_f64() * 100.0).round() / 100.0,
    }))
}

/// Whether the active generation of this repository already has a complete meaning index.
pub fn meaning_complete(root: &Path, config: &kortex_config::Config) -> Result<bool> {
    let store = Store::open_with_storage(root, &config.index.storage, false)?;
    store.read_session()?;
    let status = store.meaning_status(bundled::MODEL_KEY)?;
    Ok(status.terms_built && status.missing_vectors == 0)
}
