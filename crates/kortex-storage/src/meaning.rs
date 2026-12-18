//! Search by meaning: two layers over one index.
//!
//! **Layer 1, "Determined"**: deterministic text matching with no model. Identifiers are split
//! into words (`requireAuth` -> `require`, `auth`), stemmed, compared against doc comments and
//! the headings of documents/requirements that point at a symbol, and expanded through a small
//! fixed concept lexicon (`authentication` ~ `auth`, `login`, `session`...). Every hit says why.
//!
//! **Layer 2, "Meaning"**: vectors from the embedded model, stored here and compared by cosine
//! similarity. Vectors only *rank* results; they never create graph edges, and their text is
//! never stored (only its hash).
//!
//! This module is pure SQLite and arithmetic. Running the model lives in `kortex-search`.
use crate::{Store, WriterLock, db_error};
use kortex_core::{Error, Result, hash};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meaning_card(generation_id TEXT NOT NULL REFERENCES generations(id) ON DELETE CASCADE,ref TEXT NOT NULL,kind TEXT NOT NULL,text_hash TEXT NOT NULL,PRIMARY KEY(generation_id,ref)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_meaning_card_hash ON meaning_card(text_hash);
CREATE TABLE IF NOT EXISTS meaning_vector(model TEXT NOT NULL,text_hash TEXT NOT NULL,scale REAL NOT NULL,vec BLOB NOT NULL,PRIMARY KEY(model,text_hash)) WITHOUT ROWID;
CREATE VIRTUAL TABLE IF NOT EXISTS meaning_fts USING fts5(ref UNINDEXED,generation_id UNINDEXED,name,path,doc,linked,tokenize='unicode61');
";

/// Bumped whenever card text or term preparation changes, so old data is rebuilt.
pub const CARD_VERSION: &str = "cards-v1";

// ---------------------------------------------------------------------------------------------
// Words
// ---------------------------------------------------------------------------------------------

/// `requireAuth` -> [require, auth]; `HTTPServer_v2` -> [http, server, v, 2]; lowercase.
pub fn split_identifier(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut words: Vec<String> = vec![];
    let mut cur = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_alphanumeric() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let prev = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1).copied();
        let boundary = match prev {
            Some(p) if p.is_alphanumeric() => {
                (p.is_lowercase() && c.is_uppercase())
                    || (p.is_alphabetic() != c.is_alphabetic())
                    || (p.is_uppercase()
                        && c.is_uppercase()
                        && next.is_some_and(|n| n.is_lowercase()))
            }
            _ => false,
        };
        if boundary && !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
        cur.extend(c.to_lowercase());
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// A small deterministic suffix stripper (plural, verb and common derivational endings).
/// It is not linguistics; it only has to map related forms of a word to the same key.
pub fn stem(word: &str) -> String {
    let mut w = word.to_lowercase();
    if w.len() <= 3 || !w.is_ascii() {
        return w;
    }
    const SUFFIXES: &[&str] = &[
        "ications", "ication", "izations", "ization", "isation", "ations", "ation", "itions",
        "ition", "ators", "ator", "ating", "ated", "ments", "ment", "ness", "ables", "able",
        "ibles", "ible", "ities", "ity", "ives", "ive", "izes", "ize", "ises", "ise", "ings",
        "ing", "ies", "ied", "ers", "er", "ors", "or", "ates", "ate", "ous", "ful", "ly", "ed",
        "es", "ic", "al", "s",
    ];
    for _ in 0..3 {
        let mut changed = false;
        for suf in SUFFIXES {
            if w.len() >= suf.len() + 3 && w.ends_with(suf) {
                if *suf == "s" && (w.ends_with("ss") || w.ends_with("us") || w.ends_with("is")) {
                    break;
                }
                let cut = w.len() - suf.len();
                w.truncate(cut);
                if matches!(*suf, "ies" | "ied") {
                    w.push('y');
                }
                changed = true;
                break;
            }
        }
        if !changed {
            break;
        }
    }
    if w.len() > 4 && w.ends_with('e') {
        w.pop();
    }
    w
}

const STOP: &[&str] = &[
    "a", "an", "the", "of", "to", "in", "on", "for", "and", "or", "is", "are", "be", "it", "this",
    "that", "with", "by", "as", "at", "from", "how", "what", "where", "which", "do", "does", "all",
    "any", "my", "me", "i", "we", "get",
];

/// Groups of words that mean roughly the same thing in software. Fixed and reviewable; matching
/// through a group is reported as `concept`.
const LEXICON: &[(&str, &[&str])] = &[
    (
        "authentication",
        &[
            "auth",
            "authentication",
            "authenticate",
            "login",
            "logout",
            "signin",
            "signout",
            "session",
            "token",
            "jwt",
            "oauth",
            "sso",
            "credential",
            "password",
            "identity",
            "principal",
            "guard",
        ],
    ),
    (
        "authorization",
        &[
            "authorization",
            "authorize",
            "auth",
            "permission",
            "role",
            "rbac",
            "acl",
            "policy",
            "access",
            "grant",
            "forbidden",
            "guard",
            "privilege",
        ],
    ),
    (
        "users",
        &[
            "user",
            "account",
            "profile",
            "member",
            "person",
            "customer",
            "individual",
        ],
    ),
    (
        "payments",
        &[
            "payment",
            "pay",
            "billing",
            "invoice",
            "charge",
            "stripe",
            "checkout",
            "subscription",
            "refund",
            "price",
            "pricing",
            "money",
            "currency",
        ],
    ),
    (
        "orders",
        &[
            "order", "cart", "purchase", "basket", "shipment", "delivery",
        ],
    ),
    (
        "messaging",
        &[
            "email",
            "mail",
            "smtp",
            "message",
            "notification",
            "notify",
            "alert",
            "sms",
            "push",
            "webhook",
            "slack",
        ],
    ),
    (
        "database",
        &[
            "database",
            "db",
            "sql",
            "query",
            "table",
            "migration",
            "schema",
            "repository",
            "orm",
            "transaction",
            "postgres",
            "mysql",
            "sqlite",
            "entity",
            "model",
            "persist",
        ],
    ),
    (
        "caching",
        &["cache", "caching", "redis", "memoize", "ttl", "invalidate"],
    ),
    (
        "configuration",
        &[
            "config",
            "configuration",
            "setting",
            "option",
            "env",
            "environment",
            "preference",
            "flag",
            "feature",
        ],
    ),
    (
        "logging",
        &[
            "log",
            "logging",
            "logger",
            "audit",
            "trace",
            "tracing",
            "telemetry",
            "metric",
            "monitor",
            "observability",
        ],
    ),
    (
        "errors",
        &[
            "error",
            "exception",
            "failure",
            "fail",
            "retry",
            "fallback",
            "handler",
            "catch",
            "panic",
            "recover",
        ],
    ),
    (
        "validation",
        &[
            "validate",
            "validation",
            "validator",
            "sanitize",
            "verify",
            "check",
            "constraint",
            "schema",
            "assert",
        ],
    ),
    (
        "search",
        &[
            "search", "find", "lookup", "filter", "index", "fulltext", "match", "rank", "suggest",
        ],
    ),
    (
        "files",
        &[
            "file",
            "upload",
            "download",
            "attachment",
            "storage",
            "blob",
            "stream",
            "document",
            "import",
            "export",
        ],
    ),
    (
        "testing",
        &[
            "test",
            "spec",
            "mock",
            "fixture",
            "stub",
            "expect",
            "assert",
            "e2e",
            "integration",
        ],
    ),
    (
        "http",
        &[
            "http",
            "request",
            "response",
            "route",
            "endpoint",
            "controller",
            "api",
            "rest",
            "middleware",
            "handler",
            "url",
            "cors",
        ],
    ),
    (
        "parsing",
        &[
            "parse",
            "parser",
            "tokenize",
            "lexer",
            "serialize",
            "deserialize",
            "json",
            "yaml",
            "format",
            "decode",
            "encode",
        ],
    ),
    (
        "crypto",
        &[
            "encrypt",
            "decrypt",
            "encryption",
            "hash",
            "crypto",
            "secret",
            "key",
            "signature",
            "sign",
            "salt",
            "cipher",
        ],
    ),
    (
        "scheduling",
        &[
            "schedule",
            "scheduler",
            "cron",
            "job",
            "queue",
            "worker",
            "task",
            "background",
            "timer",
            "delay",
        ],
    ),
    (
        "interface",
        &[
            "ui",
            "component",
            "page",
            "view",
            "render",
            "button",
            "form",
            "modal",
            "dialog",
            "layout",
            "style",
            "theme",
        ],
    ),
    (
        "documentation",
        &[
            "documentation",
            "doc",
            "readme",
            "guide",
            "requirement",
            "specification",
            "adr",
            "design",
        ],
    ),
    (
        "time",
        &[
            "date",
            "time",
            "timestamp",
            "timezone",
            "calendar",
            "duration",
            "deadline",
            "expire",
            "expiry",
        ],
    ),
];

fn expansions(stems: &[String]) -> Vec<(String, String)> {
    // (expanded stem, concept name) for every concept group containing a query word.
    let mut out: Vec<(String, String)> = vec![];
    let mut seen: HashSet<String> = stems.iter().cloned().collect();
    for (concept, words) in LEXICON {
        let group: Vec<String> = words.iter().map(|w| stem(w)).collect();
        if stems.iter().any(|s| group.contains(s)) {
            for g in group {
                if seen.insert(g.clone()) {
                    out.push((g, (*concept).to_owned()));
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Cards
// ---------------------------------------------------------------------------------------------

/// What gets searched for one symbol or file.
#[derive(Debug, Clone)]
pub struct Card {
    /// Symbol id, or `f:<path>` for a file.
    pub reference: String,
    pub kind: String,
    /// Short natural-language text the model embeds.
    pub text: String,
    name_terms: String,
    path_terms: String,
    doc_terms: String,
    linked_terms: String,
}
impl Card {
    pub fn text_hash(&self) -> String {
        hash(format!("{CARD_VERSION}\n{}", self.text).as_bytes())
    }
}

const SYMBOL_KINDS: &[&str] = &[
    "function",
    "method",
    "constructor",
    "class",
    "struct",
    "enum",
    "interface",
    "trait",
    "type_alias",
    "module",
    "namespace",
    "table",
    "view",
    "route",
    "test",
    "doc_section",
    "doc_requirement",
];

fn truncate_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}
fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
fn words_line(text: &str) -> String {
    split_identifier(text).join(" ")
}
fn path_tail(path: &str, n: usize) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    parts[parts.len().saturating_sub(n)..].join(" / ")
}
fn terms_of(text: &str) -> String {
    let mut set: Vec<String> = vec![];
    for w in split_identifier(text) {
        if STOP.contains(&w.as_str()) || w.len() < 2 {
            continue;
        }
        set.push(stem(&w));
    }
    set.join(" ")
}

/// Build the cards for the active generation: embeddable symbol kinds and one card per file.
pub fn cards(conn: &Connection, generation: &str) -> Result<Vec<Card>> {
    // Documents/requirements that point at a symbol lend it their headings.
    let mut linked: HashMap<String, Vec<String>> = HashMap::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT e.target_id, s.name FROM edges e JOIN nodes s ON s.generation_id=e.generation_id AND s.id=e.source_id \
                 WHERE e.generation_id=?1 AND e.kind IN ('DOCUMENTS','SPECIFIES','MENTIONS','SATISFIES','VERIFIES') \
                 AND e.resolution IN ('exact','inferred') AND e.target_id IS NOT NULL AND s.kind IN ('doc_section','doc_requirement')",
            )
            .map_err(db_error)?;
        let rows = stmt
            .query_map([generation], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(db_error)?;
        for row in rows {
            let (target, name) = row.map_err(db_error)?;
            let list = linked.entry(target).or_default();
            if list.len() < 4 && !list.contains(&name) {
                list.push(name);
            }
        }
    }
    let kinds = SYMBOL_KINDS
        .iter()
        .map(|k| format!("'{k}'"))
        .collect::<Vec<_>>()
        .join(",");
    let mut stmt = conn
        .prepare(&format!(
            "SELECT id,kind,name,qualified_name,file_path,json_extract(data_json,'$.signature'),json_extract(data_json,'$.doc_comment') \
             FROM nodes WHERE generation_id=?1 AND kind IN ({kinds}) ORDER BY id"
        ))
        .map_err(db_error)?;
    let rows = stmt
        .query_map([generation], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, Option<String>>(6)?,
            ))
        })
        .map_err(db_error)?;
    let mut out = vec![];
    let mut per_file: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows {
        let (id, kind, name, qualified, path, signature, doc) = row.map_err(db_error)?;
        let path = path.unwrap_or_default();
        let docs = clean(doc.as_deref().unwrap_or(""));
        let sig = clean(signature.as_deref().unwrap_or(""));
        let link_names = linked.get(&id).cloned().unwrap_or_default();
        let mut text = format!("{} {}", kind.replace('_', " "), words_line(&name));
        if qualified != name {
            text.push_str(&format!(
                " in {}",
                words_line(&truncate_chars(&qualified, 80))
            ));
        }
        if !docs.is_empty() {
            text.push_str(&format!(". {}", truncate_chars(&docs, 160)));
        }
        if !sig.is_empty() && kind != "doc_section" && kind != "doc_requirement" {
            text.push_str(&format!(". {}", words_line(&truncate_chars(&sig, 100))));
        }
        if !link_names.is_empty() {
            text.push_str(&format!(". Described in: {}", link_names.join("; ")));
        }
        text.push_str(&format!(". {}", words_line(&path_tail(&path, 3))));
        if !path.is_empty()
            && matches!(
                kind.as_str(),
                "function" | "method" | "class" | "interface" | "struct" | "enum" | "trait"
            )
        {
            let names = per_file.entry(path.clone()).or_default();
            if names.len() < 14 {
                names.push(name.clone());
            }
        }
        out.push(Card {
            reference: id,
            kind: kind.clone(),
            text: truncate_chars(&text, 480),
            name_terms: format!("{} {}", terms_of(&name), name.to_lowercase()),
            path_terms: terms_of(&path_tail(&path, 4)),
            doc_terms: terms_of(&format!("{docs} {sig}")),
            linked_terms: terms_of(&link_names.join(" ")),
        });
    }
    let mut files = conn
        .prepare("SELECT path FROM files WHERE generation_id=?1 ORDER BY path")
        .map_err(db_error)?;
    let paths = files
        .query_map([generation], |r| r.get::<_, String>(0))
        .map_err(db_error)?;
    for path in paths {
        let path = path.map_err(db_error)?;
        let names = per_file.get(&path).cloned().unwrap_or_default();
        let mut text = format!("file {}", words_line(&path_tail(&path, 3)));
        if !names.is_empty() {
            text.push_str(&format!(
                ". Defines {}",
                names
                    .iter()
                    .map(|n| words_line(n))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        out.push(Card {
            reference: format!("f:{path}"),
            kind: "file".into(),
            text: truncate_chars(&text, 480),
            name_terms: terms_of(path.rsplit('/').next().unwrap_or(&path)),
            path_terms: terms_of(&path_tail(&path, 4)),
            doc_terms: terms_of(&names.join(" ")),
            linked_terms: String::new(),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

/// What `build` did, for `kortex index` output.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MeaningStatus {
    pub cards: usize,
    pub terms_built: bool,
    pub vectors: usize,
    pub missing_vectors: usize,
}

fn active_generation(conn: &Connection) -> Result<String> {
    conn.query_row(
        "SELECT g.id FROM index_state s JOIN generations g ON g.id=s.active_generation_id WHERE g.status='committed'",
        [],
        |r| r.get(0),
    )
    .optional()
    .map_err(db_error)?
    .ok_or_else(|| Error::new("INDEX_NOT_FOUND", "no committed generation", 3))
}

impl Store {
    /// Create the tables and build Layer 1 (cards and term index) for the active generation if it
    /// has none yet. Derived data only: nodes and edges are untouched. Returns the card count.
    pub fn ensure_meaning_terms(&mut self, lock: &WriterLock) -> Result<(String, usize, bool)> {
        if lock.directory != self.directory {
            return Err(Error::new(
                "WRITER_LOCK_MISMATCH",
                "writer lock belongs to another repository",
                8,
            ));
        }
        self.conn.execute_batch(SCHEMA).map_err(db_error)?;
        let generation = active_generation(&self.conn)?;
        let have: i64 = self
            .conn
            .query_row(
                "SELECT count(*) FROM meaning_card WHERE generation_id=?1",
                [&generation],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        if have > 0 {
            return Ok((generation, have as usize, false));
        }
        self.conn
            .pragma_update(None, "cache_size", -65_536)
            .map_err(db_error)?;
        let cards = cards(&self.conn, &generation)?;
        let tx = self.conn.transaction().map_err(db_error)?;
        tx.execute(
            "DELETE FROM meaning_card WHERE generation_id<>?1",
            [&generation],
        )
        .map_err(db_error)?;
        tx.execute(
            "DELETE FROM meaning_fts WHERE generation_id<>?1",
            [&generation],
        )
        .map_err(db_error)?;
        {
            let mut card = tx
                .prepare("INSERT OR REPLACE INTO meaning_card(generation_id,ref,kind,text_hash) VALUES(?1,?2,?3,?4)")
                .map_err(db_error)?;
            let mut fts = tx
                .prepare("INSERT INTO meaning_fts(ref,generation_id,name,path,doc,linked) VALUES(?1,?2,?3,?4,?5,?6)")
                .map_err(db_error)?;
            for c in &cards {
                card.execute(params![generation, c.reference, c.kind, c.text_hash()])
                    .map_err(db_error)?;
                fts.execute(params![
                    c.reference,
                    generation,
                    c.name_terms,
                    c.path_terms,
                    c.doc_terms,
                    c.linked_terms
                ])
                .map_err(db_error)?;
            }
        }
        tx.commit().map_err(db_error)?;
        Ok((generation, cards.len(), true))
    }

    /// Card texts whose vector for `model` is not stored yet (one entry per distinct text).
    pub fn cards_missing_vectors(
        &self,
        generation: &str,
        model: &str,
    ) -> Result<Vec<(String, String)>> {
        let have: HashSet<String> = {
            let mut stmt = self
                .conn
                .prepare("SELECT text_hash FROM meaning_vector WHERE model=?1")
                .map_err(db_error)?;
            stmt.query_map([model], |r| r.get::<_, String>(0))
                .map_err(db_error)?
                .collect::<std::result::Result<_, _>>()
                .map_err(db_error)?
        };
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = vec![];
        for c in cards(&self.conn, generation)? {
            let h = c.text_hash();
            if !have.contains(&h) && seen.insert(h.clone()) {
                out.push((h, c.text));
            }
        }
        Ok(out)
    }

    /// Store vectors (int8, one scale each) and drop vectors no card refers to any more.
    pub fn store_vectors(
        &mut self,
        lock: &WriterLock,
        model: &str,
        items: &[(String, Vec<f32>)],
    ) -> Result<()> {
        if lock.directory != self.directory {
            return Err(Error::new(
                "WRITER_LOCK_MISMATCH",
                "writer lock belongs to another repository",
                8,
            ));
        }
        let tx = self.conn.transaction().map_err(db_error)?;
        {
            let mut put = tx
                .prepare("INSERT OR REPLACE INTO meaning_vector(model,text_hash,scale,vec) VALUES(?1,?2,?3,?4)")
                .map_err(db_error)?;
            for (h, v) in items {
                let (scale, bytes) = quantize(v);
                put.execute(params![model, h, f64::from(scale), bytes])
                    .map_err(db_error)?;
            }
        }
        tx.execute(
            "DELETE FROM meaning_vector WHERE model=?1 AND text_hash NOT IN (SELECT text_hash FROM meaning_card)",
            [model],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        Ok(())
    }

    /// Cheap status of what exists for the active generation (read-only).
    pub fn meaning_status(&self, model: &str) -> Result<MeaningStatus> {
        let table: bool = self
            .conn
            .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='meaning_card')", [], |r| r.get(0))
            .map_err(db_error)?;
        if !table {
            return Ok(MeaningStatus::default());
        }
        let generation = active_generation(&self.conn)?;
        let cards: i64 = self
            .conn
            .query_row(
                "SELECT count(*) FROM meaning_card WHERE generation_id=?1",
                [&generation],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        let vectors: i64 = self
            .conn
            .query_row(
                "SELECT count(*) FROM meaning_card c JOIN meaning_vector v ON v.model=?2 AND v.text_hash=c.text_hash WHERE c.generation_id=?1",
                params![generation, model],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        Ok(MeaningStatus {
            cards: cards as usize,
            terms_built: cards > 0,
            vectors: vectors as usize,
            missing_vectors: (cards - vectors).max(0) as usize,
        })
    }
}

fn quantize(v: &[f32]) -> (f32, Vec<u8>) {
    let max = v.iter().fold(0.0_f32, |m, x| m.max(x.abs())).max(1e-9);
    let scale = max / 127.0;
    (
        scale,
        v.iter()
            .map(|x| ((x / scale).round().clamp(-127.0, 127.0) as i8) as u8)
            .collect(),
    )
}

// ---------------------------------------------------------------------------------------------
// Searching
// ---------------------------------------------------------------------------------------------

/// A Layer 1 hit with the reasons it matched.
#[derive(Debug, Clone, Serialize)]
pub struct DeterminedHit {
    pub reference: String,
    pub kind: String,
    pub score: f64,
    pub why: Vec<String>,
}
/// A Layer 2 hit: cosine similarity to the query (0..1).
#[derive(Debug, Clone, Serialize)]
pub struct MeaningHit {
    pub reference: String,
    pub kind: String,
    pub similarity: f64,
}
#[derive(Debug, Clone, Default, Serialize)]
pub struct Layered {
    pub determined: Vec<DeterminedHit>,
    pub meaning: Vec<MeaningHit>,
    /// Why a layer is empty or limited (index not built, model unavailable...).
    pub notes: Vec<String>,
}

/// Turns text into a unit vector with the model that built the stored vectors.
pub trait QueryEmbedder: Sync {
    fn model_key(&self) -> &str;
    fn embed_query(&self, text: &str) -> Result<Vec<f32>>;
}

/// Minimum cosine similarity for a Meaning hit. MiniLM gives 0.2-0.6 for related text of this
/// kind (short code cards against a question), so the cut is low and a relative cut trims the tail.
pub const MIN_SIMILARITY: f64 = 0.22;
/// A hit must also reach this fraction of the best hit's similarity.
pub const RELATIVE_CUT: f64 = 0.6;

fn has_tables(conn: &Connection) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='meaning_card')",
        [],
        |r| r.get(0),
    )
    .map_err(db_error)
}

/// Layer 1.
pub fn determined(
    conn: &Connection,
    generation: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<DeterminedHit>> {
    if !has_tables(conn)? {
        return Ok(vec![]);
    }
    let direct: Vec<String> = split_identifier(query)
        .into_iter()
        .filter(|w| !STOP.contains(&w.as_str()) && w.len() >= 2)
        .map(|w| stem(&w))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if direct.is_empty() {
        return Ok(vec![]);
    }
    let expanded = expansions(&direct);
    let quote = |s: &String| format!("\"{}\"", s.replace('"', ""));
    let all: Vec<String> = direct
        .iter()
        .chain(expanded.iter().map(|e| &e.0))
        .take(60)
        .map(quote)
        .collect();
    let mut stmt = conn
        .prepare(
            "SELECT f.ref,c.kind,f.name,f.path,f.doc,f.linked,bm25(meaning_fts,0,0,10,2,3,1.5) \
             FROM meaning_fts f JOIN meaning_card c ON c.generation_id=f.generation_id AND c.ref=f.ref \
             WHERE meaning_fts MATCH ?1 AND f.generation_id=?2 ORDER BY bm25(meaning_fts,0,0,10,2,3,1.5) LIMIT 1500",
        )
        .map_err(db_error)?;
    let rows = stmt
        .query_map(params![all.join(" OR "), generation], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, f64>(6)?,
            ))
        })
        .map_err(db_error)?;
    let mut hits = vec![];
    for row in rows {
        let (reference, kind, name, path, doc, linked, bm) = row.map_err(db_error)?;
        let columns = [
            (&name, 6.0, "name"),
            (&doc, 2.5, "doc comment"),
            (&linked, 2.0, "linked document"),
            (&path, 1.0, "path"),
        ];
        let mut score = (-bm).clamp(0.0, 30.0) * 0.15;
        let mut why: Vec<String> = vec![];
        let mut covered = 0usize;
        for d in &direct {
            let mut best: Option<(f64, &str)> = None;
            for (text, weight, label) in &columns {
                if text.split(' ').any(|t| t == d) && best.is_none_or(|b| *weight > b.0) {
                    best = Some((*weight, label));
                }
            }
            if let Some((w, label)) = best {
                score += w;
                covered += 1;
                why.push(format!("word \"{d}\" in {label}"));
            }
        }
        let mut seen_concepts: BTreeSet<&str> = BTreeSet::new();
        for (ex, concept) in &expanded {
            for (text, weight, label) in &columns {
                if text.split(' ').any(|t| t == ex) {
                    score += weight * 0.4;
                    if seen_concepts.insert(concept) {
                        why.push(format!("concept {concept}: \"{ex}\" in {label}"));
                    }
                    break;
                }
            }
        }
        // Reward results that answer every word of the query.
        if direct.len() > 1 && covered == direct.len() {
            score += 4.0;
        }
        if score > 0.0 && !why.is_empty() {
            why.truncate(4);
            hits.push(DeterminedHit {
                reference,
                kind,
                score,
                why,
            });
        }
    }
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.reference.cmp(&b.reference))
    });
    hits.truncate(limit);
    Ok(hits)
}

/// Layer 2.
pub fn by_meaning(
    conn: &Connection,
    generation: &str,
    model: &str,
    query_vector: &[f32],
    limit: usize,
) -> Result<Vec<MeaningHit>> {
    if !has_tables(conn)? {
        return Ok(vec![]);
    }
    let mut stmt = conn
        .prepare(
            "SELECT c.ref,c.kind,v.scale,v.vec FROM meaning_card c JOIN meaning_vector v ON v.model=?2 AND v.text_hash=c.text_hash WHERE c.generation_id=?1",
        )
        .map_err(db_error)?;
    let rows = stmt
        .query_map(params![generation, model], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, Vec<u8>>(3)?,
            ))
        })
        .map_err(db_error)?;
    let mut scored: Vec<MeaningHit> = vec![];
    for row in rows {
        let (reference, kind, scale, vec) = row.map_err(db_error)?;
        if vec.len() != query_vector.len() {
            continue;
        }
        let dot: f32 = vec
            .iter()
            .zip(query_vector)
            .map(|(b, q)| f32::from(*b as i8) * q)
            .sum();
        let similarity = f64::from(dot) * scale;
        if similarity >= MIN_SIMILARITY {
            scored.push(MeaningHit {
                reference,
                kind,
                similarity,
            });
        }
    }
    scored.sort_by(|a, b| {
        b.similarity
            .total_cmp(&a.similarity)
            .then(a.reference.cmp(&b.reference))
    });
    scored.truncate(limit);
    Ok(scored)
}

/// Both layers for one query. The embedder is optional: without it (or without stored vectors)
/// the Meaning layer is empty and a note says why.
pub fn layered(
    conn: &Connection,
    generation: &str,
    query: &str,
    limit: usize,
    embedder: Option<&dyn QueryEmbedder>,
) -> Result<Layered> {
    let mut out = Layered::default();
    if !has_tables(conn)? {
        out.notes
            .push("meaning index not built yet: run `kortex index .`".into());
        return Ok(out);
    }
    out.determined = determined(conn, generation, query, limit)?;
    match embedder {
        None => out
            .notes
            .push("meaning layer unavailable: embedding model not loaded".into()),
        Some(e) => {
            let vectors: i64 = conn
                .query_row(
                    "SELECT count(*) FROM meaning_card c JOIN meaning_vector v ON v.model=?2 AND v.text_hash=c.text_hash WHERE c.generation_id=?1",
                    params![generation, e.model_key()],
                    |r| r.get(0),
                )
                .map_err(db_error)?;
            if vectors == 0 {
                out.notes
                    .push("meaning vectors not built yet: run `kortex index .`".into());
            } else {
                let q = e.embed_query(query)?;
                let taken: HashSet<&str> = out
                    .determined
                    .iter()
                    .map(|d| d.reference.as_str())
                    .collect();
                let mut meaning =
                    by_meaning(conn, generation, e.model_key(), &q, limit + taken.len())?;
                meaning.retain(|m| !taken.contains(m.reference.as_str()));
                meaning.truncate(limit);
                out.meaning = meaning;
            }
        }
    }
    Ok(out)
}

impl Store {
    /// Search both layers and describe every hit (name, kind, file, line, reasons). Works on a
    /// pinned read connection. `limit` applies to each layer separately.
    pub fn search_layers(
        &self,
        query: &str,
        limit: usize,
        embedder: Option<&dyn QueryEmbedder>,
    ) -> Result<serde_json::Value> {
        self.search_layers_with(query, limit, embedder, &[])
    }
    /// Like [`Store::search_layers`], and also fuses `name_hits` (symbol ids ranked by name and
    /// path elsewhere) into the combined `best` list.
    pub fn search_layers_with(
        &self,
        query: &str,
        limit: usize,
        embedder: Option<&dyn QueryEmbedder>,
        name_hits: &[String],
    ) -> Result<serde_json::Value> {
        let generation = active_generation(&self.conn)?;
        let layers = layered(&self.conn, &generation, query, limit, embedder)?;
        let refs: Vec<&str> = layers
            .determined
            .iter()
            .map(|h| h.reference.as_str())
            .chain(layers.meaning.iter().map(|h| h.reference.as_str()))
            .chain(name_hits.iter().map(String::as_str))
            .collect();
        let info = self.describe_refs(&generation, &refs)?;
        let one = |reference: &str, extra: serde_json::Value| {
            let mut v = info
                .get(reference)
                .cloned()
                .unwrap_or_else(|| serde_json::json!({"ref": reference}));
            if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
                for (k, x) in e {
                    o.insert(k.clone(), x.clone());
                }
            }
            v
        };
        // One list for readers who want a single answer: both layers fused by reciprocal rank, so a
        // symbol that the words and the model agree on comes first. Each entry says who found it.
        let mut fused: Vec<(String, f64, Vec<&str>)> = Vec::new();
        let wants_tests = query.split(|c: char| !c.is_alphanumeric()).any(|w| {
            matches!(
                w.to_ascii_lowercase().as_str(),
                "test" | "tests" | "spec" | "specs" | "fixture" | "fixtures" | "mock" | "mocks"
            )
        });
        let wants_docs = query.split(|c: char| !c.is_alphanumeric()).any(|w| {
            matches!(
                w.to_ascii_lowercase().as_str(),
                "doc" | "docs" | "documentation" | "readme" | "guide"
            )
        });
        let name_refs: Vec<&str> = name_hits.iter().map(String::as_str).collect();
        for (weight, tag, refs) in [
            (
                1.0,
                "words",
                layers
                    .determined
                    .iter()
                    .map(|h| h.reference.as_str())
                    .collect::<Vec<_>>(),
            ),
            (
                0.7,
                "meaning",
                layers
                    .meaning
                    .iter()
                    .map(|h| h.reference.as_str())
                    .collect::<Vec<_>>(),
            ),
            (0.6, "name", name_refs),
        ] {
            for (rank, reference) in refs.into_iter().enumerate() {
                let gain = weight / (60.0 + rank as f64);
                match fused.iter_mut().find(|(r, _, _)| r == reference) {
                    Some(entry) => {
                        entry.1 += gain;
                        entry.2.push(tag);
                    }
                    None => fused.push((reference.to_owned(), gain, vec![tag])),
                }
            }
        }
        // Someone looking for where something is implemented rarely wants its tests or the prose about
        // it first, unless they asked for those.
        for entry in &mut fused {
            let path = info
                .get(entry.0.as_str())
                .and_then(|v| v["path"].as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_test = path.split('/').any(|s| {
                matches!(
                    s,
                    "test"
                        | "tests"
                        | "__tests__"
                        | "spec"
                        | "e2e"
                        | "fixtures"
                        | "__mocks__"
                        | "testdata"
                )
            }) || path.contains(".test.")
                || path.contains(".spec.")
                || path
                    .rsplit('/')
                    .next()
                    .is_some_and(|f| f.starts_with("test_") || f.contains("_test."));
            let is_doc = path.ends_with(".md") || path.ends_with(".rst") || path.ends_with(".txt");
            if is_test && !wants_tests {
                entry.1 *= 0.4;
            } else if is_doc && !wants_docs {
                entry.1 *= 0.75;
            }
        }
        fused.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        let best: Vec<serde_json::Value> = fused
            .iter()
            .take(limit)
            .map(|(reference, score, found_by)| one(reference, serde_json::json!({"score": (score * 10000.0).round() / 10000.0, "found_by": found_by})))
            .collect();
        Ok(serde_json::json!({
            "best": best,
            "determined": layers.determined.iter().map(|h| one(&h.reference, serde_json::json!({"score": (h.score * 100.0).round() / 100.0, "why": h.why}))).collect::<Vec<_>>(),
            "meaning": layers.meaning.iter().map(|h| one(&h.reference, serde_json::json!({"similarity": (h.similarity * 1000.0).round() / 1000.0}))).collect::<Vec<_>>(),
            "notes": layers.notes,
        }))
    }

    /// Display facts for symbol ids and `f:<path>` file references.
    pub fn describe_refs(
        &self,
        generation: &str,
        refs: &[&str],
    ) -> Result<HashMap<String, serde_json::Value>> {
        let mut out = HashMap::new();
        let symbols: Vec<&str> = refs
            .iter()
            .copied()
            .filter(|r| !r.starts_with("f:"))
            .collect();
        for chunk in symbols.chunks(400) {
            let marks = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT id,kind,name,qualified_name,file_path,start_line,json_extract(data_json,'$.language') FROM nodes WHERE generation_id=?1 AND id IN ({marks})"
            );
            let mut stmt = self.conn.prepare(&sql).map_err(db_error)?;
            let mut all: Vec<&dyn rusqlite::ToSql> = vec![&generation];
            all.extend(chunk.iter().map(|s| s as &dyn rusqlite::ToSql));
            let rows = stmt
                .query_map(rusqlite::params_from_iter(all), |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        serde_json::json!({
                            "ref": r.get::<_, String>(0)?, "t": "s", "kind": r.get::<_, String>(1)?, "name": r.get::<_, String>(2)?,
                            "qualified_name": r.get::<_, String>(3)?, "path": r.get::<_, Option<String>>(4)?, "line": r.get::<_, Option<i64>>(5)?,
                            "language": r.get::<_, Option<String>>(6)?,
                        }),
                    ))
                })
                .map_err(db_error)?;
            for row in rows {
                let (id, v) = row.map_err(db_error)?;
                out.insert(id, v);
            }
        }
        for r in refs.iter().filter(|r| r.starts_with("f:")) {
            let path = &r[2..];
            out.insert((*r).to_owned(), serde_json::json!({"ref": r, "t": "f", "kind": "file", "name": path.rsplit('/').next().unwrap_or(path), "path": path}));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_split_into_words() {
        assert_eq!(split_identifier("requireAuth"), ["require", "auth"]);
        assert_eq!(
            split_identifier("HTTPServer_v2"),
            ["http", "server", "v", "2"]
        );
        assert_eq!(
            split_identifier("parse-config.file"),
            ["parse", "config", "file"]
        );
        assert_eq!(split_identifier("getUserByID"), ["get", "user", "by", "id"]);
    }

    #[test]
    fn related_word_forms_share_a_stem() {
        assert_eq!(stem("authentication"), stem("authenticate"));
        assert_eq!(stem("authenticated"), stem("authenticator"));
        assert_eq!(stem("validations"), stem("validate"));
        assert_eq!(stem("queries"), stem("query"));
        assert_eq!(stem("users"), stem("user"));
        assert_ne!(stem("user"), stem("order"));
    }

    #[test]
    fn concept_lexicon_bridges_authentication_and_auth() {
        let direct = vec![stem("authentication")];
        let ex: Vec<String> = expansions(&direct).into_iter().map(|e| e.0).collect();
        assert!(ex.contains(&stem("auth")), "{ex:?}");
        assert!(ex.contains(&stem("login")));
    }
}
