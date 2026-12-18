//! Shared eager/lazy request, freshness and response contracts.
use crate::{
    contracts::{self, CursorContext},
    number,
};
use kortex_config::Config;
use kortex_core::{Error, RequestControl, Result, hash};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub(crate) fn prepare(
    context: &CursorContext<'_>,
    operation: &str,
    args: &Value,
    control: &RequestControl,
) -> Result<(Instant, RequestControl)> {
    control.check()?;
    let started = Instant::now();
    contracts::validate_input(operation, args)?;
    let timeout = number(
        args,
        "timeout_ms",
        context.config.analysis.query_timeout_ms as usize,
    )? as u64;
    if timeout > context.config.analysis.query_timeout_ms {
        return Err(Error::new(
            "QUERY_LIMIT",
            "timeout exceeds repository policy",
            2,
        ));
    }
    let control = control.restrict_deadline(started + std::time::Duration::from_millis(timeout));
    if args
        .get("generation_id")
        .and_then(Value::as_str)
        .is_some_and(|id| id != context.generation_id)
    {
        return Err(Error::new(
            "GENERATION_MISMATCH",
            "requested generation is not the pinned reader generation",
            2,
        ));
    }
    Ok((started, control))
}

pub(crate) struct FreshnessHeader<'a> {
    pub resolution_hash: &'a str,
    pub config_hash: &'a str,
    pub grammar_hash: &'a str,
    pub git_head: &'a Option<String>,
}
pub(crate) fn freshness_header(
    root: &Path,
    config: &Config,
    header: FreshnessHeader<'_>,
    control: &RequestControl,
) -> Result<bool> {
    control.check()?;
    let head = kortex_repo::git_with_control(root, &["rev-parse", "--verify", "HEAD"], control)
        .ok()
        .map(|s| s.trim().to_owned());
    control.check()?;
    Ok(
        kortex_repo::inputs::resolution_fingerprint_with_control(root, control)?
            == header.resolution_hash
            && config.fingerprint()? == header.config_hash
            && header.grammar_hash == kortex_core::PARSER_VERSION
            && &head == header.git_head,
    )
}
type Prefetched = (
    std::path::PathBuf,
    std::thread::JoinHandle<Result<kortex_repo::Inventory>>,
);
static PREFETCH: std::sync::Mutex<Option<Prefetched>> = std::sync::Mutex::new(None);

/// Start discovering and hashing the working tree now, on another thread, so that it overlaps with
/// loading the index (each takes seconds on a large repository). `freshness_files` collects it.
pub(crate) fn prefetch_freshness(root: &Path, config: &Config, control: &RequestControl) {
    let (root_owned, config, control) = (root.to_path_buf(), config.clone(), control.clone());
    let handle = std::thread::spawn({
        let root = root_owned.clone();
        move || kortex_repo::discover_with_control(&root, &config, &control)
    });
    if let Ok(mut slot) = PREFETCH.lock() {
        *slot = Some((root_owned, handle));
    }
}
fn take_prefetched(root: &Path) -> Option<Result<kortex_repo::Inventory>> {
    let taken = PREFETCH.lock().ok()?.take()?;
    if taken.0 != root {
        return None;
    }
    taken.1.join().ok()
}
pub(crate) fn freshness_files<'a>(
    root: &Path,
    config: &Config,
    before: impl Iterator<Item = (&'a str, &'a str)>,
    control: &RequestControl,
) -> Result<String> {
    control.check()?;
    // Discovery still reads/hashes every source; no metadata-only freshness shortcut.
    let discovered = std::time::Instant::now();
    let inventory = match take_prefetched(root) {
        Some(result) => result?,
        None => kortex_repo::discover_with_control(root, config, control)?,
    };
    kortex_core::trace("freshness: discover and hash the working tree", discovered);
    control.check()?;
    let mut before = before;
    for file in &inventory.files {
        control.check()?;
        if before.next() != Some((file.path.as_str(), file.content_hash.as_str())) {
            return Ok("stale".into());
        }
    }
    Ok(if before.next().is_none() {
        "fresh"
    } else {
        "stale"
    }
    .into())
}

pub(crate) struct ResponseParts {
    pub started: Instant,
    pub freshness: String,
    pub indexed_partial: bool,
    pub truncated: bool,
    pub next_cursor: Option<String>,
    pub data: Value,
}
pub(crate) fn finish(
    context: &CursorContext<'_>,
    operation: &str,
    args: &Value,
    parts: ResponseParts,
    control: &RequestControl,
) -> Result<Value> {
    let ResponseParts {
        started,
        freshness,
        indexed_partial,
        mut truncated,
        next_cursor,
        mut data,
    } = parts;
    control.check()?;
    data["schema_version"] = json!("1.0");
    data["operation"] = json!(operation);
    if operation == "check" && freshness != "fresh" {
        data["complete"] = json!(false);
        data["passed"] = json!(false);
        data["partial"] = json!(true);
        if data["exit_code"] == 0 {
            data["exit_code"] = json!(7);
        }
    }
    truncated |= data["truncated"].as_bool().unwrap_or(false);
    let partial = data["partial"].as_bool().unwrap_or(false) || indexed_partial;
    let mut warnings = if freshness == "fresh" {
        vec![]
    } else {
        vec!["Index does not match repository state; citations refer to indexed generation."]
    };
    if matches!(operation, "changes" | "communities" | "flows")
        && let Some(items) = data["warnings"].as_array()
    {
        warnings.extend(items.iter().filter_map(Value::as_str));
    }
    let request_id = hash(format!(
        "{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let mut response = json!({"schema_version":"1.0","request_id":request_id,"repo_id":context.repo_id,"generation_id":context.generation_id,"index_status":freshness,"partial":partial,"truncated":truncated,"warnings":warnings,"data":data,"page":{"next_cursor":next_cursor},"timing_ms":started.elapsed().as_millis()});
    let budget = number(
        args,
        "max_response_bytes",
        context.config.mcp.max_response_bytes,
    )?;
    if budget > context.config.mcp.max_response_bytes {
        return Err(Error::new(
            "QUERY_LIMIT",
            "response budget exceeds repository policy",
            2,
        ));
    }
    while serde_json::to_vec(&response)?.len() > budget {
        // The layers beside the ranked list are the first thing to give way to a byte budget.
        if operation == "query"
            && let Some(layers) = response
                .get_mut("data")
                .and_then(|d| d.get_mut("layers"))
                .and_then(Value::as_object_mut)
        {
            let mut trimmed = false;
            for key in ["meaning", "determined"] {
                if let Some(list) = layers.get_mut(key).and_then(Value::as_array_mut)
                    && list.pop().is_some()
                {
                    trimmed = true;
                    break;
                }
            }
            if trimmed {
                let note = json!("layers trimmed to fit the response byte budget");
                match layers.get_mut("notes").and_then(Value::as_array_mut) {
                    Some(notes) if !notes.contains(&note) => notes.push(note),
                    Some(_) => {}
                    None => {
                        layers.insert("notes".into(), json!([note]));
                    }
                }
                control.check()?;
                continue;
            }
        }
        if !matches!(
            operation,
            "query" | "routes" | "files" | "docs" | "drift" | "communities" | "flows"
        ) || response["data"]["items"]
            .as_array()
            .is_none_or(|items| items.len() <= 1)
        {
            // Operations that return several lists (changes, context, impact...) give up the tail of
            // their longest list instead of failing: the answer is marked truncated and says which.
            if let Some(data) = response.get_mut("data").and_then(Value::as_object_mut)
                && let Some(name) = trim_longest_list(data)
            {
                response["truncated"] = json!(true);
                let note = json!(format!("{name} shortened to fit the response byte budget"));
                match response.get_mut("warnings").and_then(Value::as_array_mut) {
                    Some(w) if !w.contains(&note) => w.push(note),
                    Some(_) => {}
                    None => response["warnings"] = json!([note]),
                }
                control.check()?;
                continue;
            }
            return Err(Error::new(
                "RESPONSE_BUDGET",
                "response exceeds byte budget; narrow the query or reduce limit/depth",
                7,
            ));
        }
        let items = response["data"]["items"].as_array_mut().unwrap();
        items.pop();
        let count = items.len();
        response["page"]["next_cursor"] = json!(context.cursor(
            operation,
            args,
            context.cursor_offset(operation, args)? + count
        ));
        response["truncated"] = json!(true);
        control.check()?;
    }
    control.check()?;
    Ok(response)
}

/// Lists that summarise an answer and must survive trimming: the per-file view, the risk reasoning
/// and the alternatives for an ambiguous name are small and are what a reader needs most.
const KEEP_WHOLE: &[&str] = &[
    "affected_files",
    "risk_factors",
    "files",
    "targets",
    "ambiguity",
    "warnings",
    "changes",
];

/// Drop the last fifth of the bulkiest list in `data` (a top-level list or one inside a top-level
/// object, such as `traversal.edges`); returns its name, or None when nothing is left to drop.
fn trim_longest_list(data: &mut serde_json::Map<String, Value>) -> Option<String> {
    let size = |v: &Value| serde_json::to_vec(v).map_or(0, |b| b.len());
    let mut best: Option<(String, Option<String>, usize)> = None;
    for (key, value) in data.iter() {
        if KEEP_WHOLE.contains(&key.as_str()) {
            continue;
        }
        match value {
            Value::Array(list) if list.len() > 1 => {
                let n = size(value);
                if best.as_ref().is_none_or(|b| n > b.2) {
                    best = Some((key.clone(), None, n));
                }
            }
            Value::Object(inner) => {
                for (inner_key, inner_value) in inner {
                    if let Value::Array(list) = inner_value
                        && list.len() > 1
                    {
                        let n = size(inner_value);
                        if best.as_ref().is_none_or(|b| n > b.2) {
                            best = Some((key.clone(), Some(inner_key.clone()), n));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let (key, inner, _) = best?;
    let (list, name) = match inner {
        None => (data.get_mut(&key)?.as_array_mut()?, key.clone()),
        Some(inner) => (
            data.get_mut(&key)?
                .as_object_mut()?
                .get_mut(&inner)?
                .as_array_mut()?,
            format!("{key}.{inner}"),
        ),
    };
    let keep = (list.len() * 4 / 5).min(list.len() - 1);
    list.truncate(keep);
    Some(name)
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    #[test]
    fn the_longest_list_is_shortened_until_nothing_is_left_to_drop() {
        let mut data = json!({"small":[1,2],"big":(0..100).collect::<Vec<_>>(),"scalar":5})
            .as_object()
            .cloned()
            .unwrap();
        assert_eq!(trim_longest_list(&mut data).as_deref(), Some("big"));
        assert_eq!(data["big"].as_array().unwrap().len(), 80);
        assert_eq!(data["small"].as_array().unwrap().len(), 2);
        let mut rounds = 0;
        while trim_longest_list(&mut data).is_some() {
            rounds += 1;
            assert!(rounds < 200, "must terminate");
        }
        assert!(
            data["big"].as_array().unwrap().len() <= 1
                && data["small"].as_array().unwrap().len() <= 1
        );
    }
}
