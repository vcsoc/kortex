//! Confined repository discovery and read-only Git inspection.
mod confined;
mod policy;
mod reader;
pub use policy::{
    AuthorizedPolicy, PolicyAncestor, PolicyCategory, PolicyContext, PolicyEvidence, PolicyInputs,
    PolicyProvenance, PolicyRepository, discover_authorized_profiled,
    discover_authorized_with_control,
};
#[cfg(test)]
mod reader_tests;
pub use reader::{ConfinedReadStats, ConfinedReader};
pub mod experimental;
pub mod git_index;
pub mod inputs;
pub mod placement;
pub mod policy_authority;
pub mod watch;
pub mod workspace;
use kortex_config::Config;
use kortex_core::{Error, RequestControl, Result, hash, public_path};

pub(crate) fn checkpoint(control: Option<&RequestControl>) -> Result<()> {
    if let Some(control) = control {
        control.check()?;
    }
    Ok(())
}

pub(crate) fn hash_controlled(bytes: &[u8], control: Option<&RequestControl>) -> Result<String> {
    let Some(control) = control else {
        return Ok(hash(bytes));
    };
    let mut hasher = blake3::Hasher::new();
    for chunk in bytes.chunks(64 * 1024) {
        control.check()?;
        hasher.update(chunk);
    }
    control.check()?;
    Ok(hasher.finalize().to_hex().to_string())
}
#[cfg(test)]
use std::fs;
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

pub struct SourceFile {
    pub path: String,
    pub source: String,
    pub content_hash: String,
}
pub struct Inventory {
    pub files: Vec<SourceFile>,
    pub diagnostics: Vec<String>,
}
pub fn root(path: &Path) -> Result<PathBuf> {
    let canonical = path
        .canonicalize()
        .map_err(|e| Error::new("REPO_NOT_FOUND", e.to_string(), 3))?;
    if canonical.to_str().is_none() {
        return Err(Error::new(
            "INVALID_PATH_ENCODING",
            "repository paths must be UTF-8",
            2,
        ));
    }
    if !canonical.is_dir() {
        return Err(Error::new(
            "REPO_NOT_FOUND",
            "repository root must be a directory",
            3,
        ));
    }
    if let Ok(top) = git(&canonical, &["rev-parse", "--show-toplevel"]) {
        let top = Path::new(top.strip_suffix('\n').unwrap_or(&top)).canonicalize()?;
        if canonical.starts_with(&top) {
            // core.worktree is untrusted repository configuration. An ancestor is
            // only a root when its own .git marker resolves to this repository,
            // including linked worktrees and submodule gitfiles.
            let marker_dir = git(&top, &["rev-parse", "--resolve-git-dir", ".git"])
                .ok()
                .and_then(|p| {
                    top.join(p.strip_suffix('\n').unwrap_or(&p))
                        .canonicalize()
                        .ok()
                });
            let actual_dir = git(&canonical, &["rev-parse", "--absolute-git-dir"])
                .ok()
                .and_then(|p| {
                    Path::new(p.strip_suffix('\n').unwrap_or(&p))
                        .canonicalize()
                        .ok()
                });
            if marker_dir.is_none() || marker_dir != actual_dir {
                return Err(Error::new(
                    "PATH_REFUSED",
                    "Git worktree root lacks a matching .git marker; refusing root expansion",
                    8,
                ));
            }
            return Ok(top);
        }
    }
    Ok(canonical)
}
/// Lockfiles and minified data are generated, not authored configuration.
fn machine_generated(path: &str) -> bool {
    let name = Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    // Kortex's own index ownership marker may live inside a repository when storage is relocated.
    name == "index-owner.json"
        || name.ends_with("-lock.json")
        || name.ends_with(".min.json")
        || matches!(
            name,
            "Cargo.lock" | "composer.lock" | "poetry.lock" | "uv.lock" | "Pipfile.lock"
        )
        || name.ends_with(".lock")
}
/// Plain-text files that are build inputs or data rather than prose documentation.
fn data_text(path: &str) -> bool {
    let name = Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_lowercase();
    name == "cmakelists.txt"
        || name == "robots.txt"
        || name.starts_with("requirements")
        || name.starts_with("constraints")
        || name.ends_with("-requirements.txt")
}
pub fn language(path: &str) -> Option<&'static str> {
    match Path::new(path).extension()?.to_str()? {
        "rs" => Some("rust"),
        "py" | "pyi" => Some("python"),
        "ts" | "tsx" => Some("typescript"),
        "js" | "jsx" | "mjs" | "cjs" => Some("javascript"),
        "go" => Some("go"),
        "gd" => Some("gdscript"),
        "tscn" | "tres" => Some("godot"),
        "godot" if Path::new(path).file_name()? == "project.godot" => Some("godot"),
        "java" => Some("java"),
        "cs" => Some("csharp"),
        "c" | "h" => Some("c"),
        "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" => Some("cpp"),
        "rb" | "rake" | "gemspec" => Some("ruby"),
        "php" | "phtml" => Some("php"),
        "kt" | "kts" => Some("kotlin"),
        "swift" => Some("swift"),
        "scala" | "sc" => Some("scala"),
        "lua" => Some("lua"),
        "sh" | "bash" | "zsh" => Some("bash"),
        "dart" => Some("dart"),
        "zig" => Some("zig"),
        "sql" => Some("sql"),
        "json" if !machine_generated(path) => Some("json"),
        "yaml" | "yml" => Some("yaml"),
        "toml" if !machine_generated(path) => Some("toml"),
        "md" | "markdown" | "mdx" | "mkd" => Some("markdown"),
        "rst" => Some("rst"),
        "adoc" | "asciidoc" | "asc" => Some("asciidoc"),
        "txt" | "text" if !data_text(path) => Some("text"),
        "html" | "htm" | "xhtml" => Some("html"),
        "pdf" | "doc" | "docx" | "docm" | "dotx" | "odt" | "ott" | "odp" | "ods" | "pptx"
        | "xlsx" | "rtf" | "epub" => Some("document"),
        _ => None,
    }
}
/// Read bounded bytes through the same descriptor-relative confinement used for source.
///
/// `root` must be canonical and trusted at acquisition. Binary data is allowed;
/// use [`read_confined`] for source-text validation. No ambient file-open fallback.
pub fn read_confined_bytes(root: &Path, relative: &str, max: u64) -> Result<Vec<u8>> {
    let path = resolve_confined(root, relative)?;
    confined::read_bytes(root, &path, max)
}

/// Bounded confined bytes with cooperative checkpoints between actual read chunks.
pub fn read_confined_bytes_with_control(
    root: &Path,
    relative: &str,
    max: u64,
    control: &RequestControl,
) -> Result<Vec<u8>> {
    control.check()?;
    let path = resolve_confined(root, relative)?;
    confined::read_bytes_with_control(root, &path, max, Some(control))
}

fn resolve_confined(root: &Path, relative: &str) -> Result<PathBuf> {
    let input = Path::new(relative);
    if input.is_absolute()
        || input
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        return Err(Error::new(
            "PATH_REFUSED",
            "expected normal repository-relative path",
            8,
        ));
    }
    let path = root.join(input).canonicalize()?;
    if !path.starts_with(root) {
        return Err(Error::new("PATH_REFUSED", "symlink escapes repository", 8));
    }
    Ok(path)
}
/// Read confined UTF-8 source text, preserving binary/encoding diagnostics.
pub fn read_confined(root: &Path, relative: &str, max: u64) -> Result<String> {
    let bytes = read_confined_bytes(root, relative, max)?;
    if bytes.contains(&0) {
        return Err(Error::new("BINARY_FILE", "binary file", 7));
    }
    String::from_utf8(bytes).map_err(|_| Error::new("INVALID_ENCODING", "not UTF-8", 7))
}
/// Confined text read sharing the request cancellation/deadline.
pub fn read_confined_with_control(
    root: &Path,
    relative: &str,
    max: u64,
    control: &RequestControl,
) -> Result<String> {
    let bytes = read_confined_bytes_with_control(root, relative, max, control)?;
    if bytes.contains(&0) {
        return Err(Error::new("BINARY_FILE", "binary file", 7));
    }
    String::from_utf8(bytes).map_err(|_| Error::new("INVALID_ENCODING", "not UTF-8", 7))
}

/// Opt-in discovery diagnostics. Durations include instrumentation overhead;
/// counters are reader operations, not a kernel syscall trace.
#[derive(Debug, Default)]
pub struct DiscoveryStats {
    pub total: std::time::Duration,
    pub setup: std::time::Duration,
    pub walk: std::time::Duration,
    pub canonicalize: std::time::Duration,
    pub read: std::time::Duration,
    pub hash: std::time::Duration,
    pub entry_canonicalizations: u64,
    pub descriptor_paths: u64,
    pub reader: ConfinedReadStats,
}

// Legacy CLI discovery stays separate from explicit policy authority. Never
// retry failed discover_authorized_* calls through the legacy walker.
pub fn discover(root: &Path, config: &Config) -> Result<Inventory> {
    discover_impl(root, config, None, None)
}

/// Cancellation/timeout aborts the inventory, never becomes a skipped-file diagnostic.
pub fn discover_with_control(
    root: &Path,
    config: &Config,
    control: &RequestControl,
) -> Result<Inventory> {
    discover_impl(root, config, Some(control), None)
}

/// Same discovery/security policy with opt-in stage timings and actual read counters.
/// All accepted bytes are read and hashed anew; no names or source enter the stats.
pub fn discover_profiled(
    root: &Path,
    config: &Config,
    control: &RequestControl,
) -> Result<(Inventory, DiscoveryStats)> {
    let start = std::time::Instant::now();
    let mut stats = DiscoveryStats::default();
    let inventory = discover_impl(root, config, Some(control), Some(&mut stats))?;
    stats.total = start.elapsed();
    Ok((inventory, stats))
}

fn discover_impl(
    root: &Path,
    config: &Config,
    control: Option<&RequestControl>,
    mut stats: Option<&mut DiscoveryStats>,
) -> Result<Inventory> {
    checkpoint(control)?;
    let mut reader = ConfinedReader::new(root)?;
    let inventory = discover_using(
        root,
        config,
        control,
        false,
        stats.as_deref_mut(),
        |canonical, path| {
            reader
                .read_resolved(canonical, reader::read_limit(path, config), control)
                .and_then(|bytes| reader::decode(path, bytes))
        },
    )?;
    // Also bind an empty/unsupported-only inventory to the acquired root.
    reader.validate(control)?;
    if let Some(stats) = stats {
        stats.reader = reader.stats().clone();
    }
    Ok(inventory)
}

fn discover_using(
    root: &Path,
    config: &Config,
    control: Option<&RequestControl>,
    canonicalize_entries: bool,
    mut stats: Option<&mut DiscoveryStats>,
    read: impl FnMut(&Path, &str) -> Result<String>,
) -> Result<Inventory> {
    let setup_start = stats.as_ref().map(|_| std::time::Instant::now());
    checkpoint(control)?;
    let mut overrides = ignore::overrides::OverrideBuilder::new(root);
    for pattern in &config.repository.include {
        checkpoint(control)?;
        overrides
            .add(pattern)
            .map_err(|e| Error::new("INVALID_GLOB", e.to_string(), 2))?;
    }
    for pattern in &config.repository.exclude {
        checkpoint(control)?;
        overrides
            .add(&format!("!{pattern}"))
            .map_err(|e| Error::new("INVALID_GLOB", e.to_string(), 2))?;
    }
    let overrides = overrides
        .build()
        .map_err(|e| Error::new("INVALID_GLOB", e.to_string(), 2))?;
    let mut builder = ignore::WalkBuilder::new(root);
    let walk_control = control.cloned();
    builder
        .hidden(!config.repository.include_hidden)
        .follow_links(config.repository.follow_symlinks)
        .add_custom_ignore_filename(".kortexignore")
        .overrides(overrides)
        .filter_entry(move |e| {
            if walk_control.as_ref().is_some_and(|c| c.check().is_err()) {
                return false;
            }
            ![
                ".git",
                ".godot",
                ".import",
                ".kortex",
                "node_modules",
                "target",
                "dist",
                "build",
                "vendor",
                ".venv",
                "venv",
                "__pycache__",
            ]
            .iter()
            .any(|n| e.file_name() == *n)
        });
    builder.sort_by_file_name(|a, b| a.cmp(b));
    if let Some(stats) = stats.as_deref_mut() {
        stats.setup = setup_start.unwrap().elapsed();
    }
    discover_prepared(
        root,
        config,
        control,
        stats,
        DiscoveryWalk {
            builder,
            canonicalize_entries,
            inspect_git: true,
        },
        read,
        || Ok(()),
    )
}

struct DiscoveryWalk {
    builder: ignore::WalkBuilder,
    canonicalize_entries: bool,
    inspect_git: bool,
}

fn discover_prepared(
    root: &Path,
    config: &Config,
    control: Option<&RequestControl>,
    mut stats: Option<&mut DiscoveryStats>,
    prepared: DiscoveryWalk,
    mut read: impl FnMut(&Path, &str) -> Result<String>,
    mut pending: impl FnMut() -> Result<()>,
) -> Result<Inventory> {
    let DiscoveryWalk {
        builder,
        canonicalize_entries,
        inspect_git,
    } = prepared;
    let setup_start = stats.as_ref().map(|_| std::time::Instant::now());
    let mut total_bytes = 0u64;
    let mut inventory = Inventory {
        files: vec![],
        diagnostics: vec![],
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut case_paths = std::collections::BTreeMap::<String, String>::new();
    // A case-insensitive checkout cannot hold both spellings, but Git's index can.
    // Inspect names only; ls-files never runs clean filters or repository code.
    if inspect_git && let Ok(tracked) = git_impl(root, &["ls-files", "--cached", "-z"], control) {
        for path in tracked.split('\0').filter(|path| !path.is_empty()) {
            checkpoint(control)?;
            if let Some(previous) = case_paths.insert(path.to_lowercase(), path.to_owned())
                && previous != path
            {
                return Err(Error::new(
                    "CASE_COLLISION",
                    format!("tracked case-insensitive path collision: {previous:?} and {path:?}"),
                    8,
                ));
            }
        }
    }
    // Git may retain an old spelling after a legitimate unstaged case-only rename.
    // Detect collisions within each inventory, not between old Git names and current files.
    case_paths.clear();
    let mut considered = 0;
    let mut walk = builder.build();
    if let Some(stats) = stats.as_deref_mut() {
        stats.setup += setup_start.unwrap().elapsed();
    }
    loop {
        checkpoint(control)?;
        let start = stats.as_ref().map(|_| std::time::Instant::now());
        let entry = walk.next();
        // A filter callback may fail while next() skips the last entry and
        // returns None. Never publish a partial inventory (or stats) then.
        pending()?;
        if let Some(stats) = stats.as_deref_mut() {
            stats.walk += start.unwrap().elapsed();
        }
        let Some(entry) = entry else { break };
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                inventory.diagnostics.push(e.to_string());
                continue;
            }
        };
        if entry.depth() == 0 || entry.file_type().is_some_and(|t| t.is_dir()) {
            continue;
        }
        if !config.repository.follow_symlinks && entry.file_type().is_some_and(|t| t.is_symlink()) {
            inventory
                .diagnostics
                .push(format!("{}: symlink skipped", entry.path().display()));
            continue;
        }
        considered += 1;
        if considered > config.repository.max_files {
            inventory
                .diagnostics
                .push("max_files reached; inventory truncated".into());
            break;
        }
        // This walk never follows links in this mode. The lexical spelling is
        // only a dedup candidate: read_resolved still proves EVERY component
        // descriptor-relatively with NOFOLLOW, including cached-parent rechecks.
        // A regular leaf alone is not evidence that its parents are safe.
        let descriptor_path = cfg!(unix)
            && !canonicalize_entries
            && !config.repository.follow_symlinks
            && entry.file_type().is_some_and(|t| t.is_file());
        let canonical = if descriptor_path {
            if let Some(stats) = stats.as_deref_mut() {
                stats.descriptor_paths += 1;
            }
            entry.path().to_owned()
        } else {
            let start = stats.as_ref().map(|_| std::time::Instant::now());
            let resolved = entry.path().canonicalize();
            if let Some(stats) = stats.as_deref_mut() {
                stats.entry_canonicalizations += 1;
                stats.canonicalize += start.unwrap().elapsed();
            }
            match resolved {
                Ok(p) if p.starts_with(root) => p,
                _ => {
                    inventory
                        .diagnostics
                        .push(format!("{}: path refused", entry.path().display()));
                    continue;
                }
            }
        };
        let relative = entry
            .path()
            .strip_prefix(root)
            .map_err(|e| Error::new("PATH_REFUSED", e.to_string(), 8))?;
        if relative.to_str().is_none() {
            inventory.diagnostics.push(format!(
                "{:?}: unsupported filename encoding; skipped",
                relative
            ));
            continue;
        }
        let path = public_path(relative);
        let Some(lang) = language(&path) else {
            inventory
                .diagnostics
                .push(format!("{path}: unsupported language"));
            continue;
        };
        if !config.repository.languages.is_empty()
            && !config.repository.languages.iter().any(|l| l == lang)
        {
            continue;
        }
        // Refuse portable identity collisions rather than silently choosing one spelling.
        // This also prevents a Linux-built inventory becoming lossy on case-insensitive hosts.
        if let Some(previous) = case_paths.insert(path.to_lowercase(), path.clone())
            && previous != path
        {
            return Err(Error::new(
                "CASE_COLLISION",
                format!("case-insensitive path collision: {previous:?} and {path:?}"),
                8,
            ));
        }
        // A skipped alias must not consume the canonical source's dedup slot.
        if !seen.insert(canonical.clone()) {
            continue;
        }
        let start = stats.as_ref().map(|_| std::time::Instant::now());
        let read = read(&canonical, &path);
        if let Some(stats) = stats.as_deref_mut() {
            stats.read += start.unwrap().elapsed();
        }
        checkpoint(control)?;
        match read {
            Ok(source) => {
                total_bytes += source.len() as u64;
                if total_bytes > config.repository.max_total_bytes {
                    inventory
                        .diagnostics
                        .push("max_total_bytes reached; inventory truncated".into());
                    break;
                }
                checkpoint(control)?;
                let start = stats.as_ref().map(|_| std::time::Instant::now());
                let content_hash = hash_controlled(source.as_bytes(), control)?;
                if let Some(stats) = stats.as_deref_mut() {
                    stats.hash += start.unwrap().elapsed();
                }
                checkpoint(control)?;
                inventory.files.push(SourceFile {
                    path,
                    source,
                    content_hash,
                });
            }
            Err(e) => inventory.diagnostics.push(format!("{path}: {e}")),
        }
    }
    pending()?;
    checkpoint(control)?;
    inventory.files.sort_by(|a, b| a.path.cmp(&b.path));
    inventory.diagnostics.sort();
    checkpoint(control)?;
    Ok(inventory)
}
pub fn git(root: &Path, args: &[&str]) -> Result<String> {
    git_impl(root, args, None)
}

/// Trusted Git subprocess with shared cancellation/deadline polling.
pub fn git_with_control(root: &Path, args: &[&str], control: &RequestControl) -> Result<String> {
    git_impl(root, args, Some(control))
}

fn git_impl(root: &Path, args: &[&str], control: Option<&RequestControl>) -> Result<String> {
    checkpoint(control)?;
    const OUTPUT_LIMIT: u64 = 8 * 1024 * 1024;
    let mut child = Command::new("git")
        .arg("--no-pager")
        .arg("-c")
        .arg("core.fsmonitor=false")
        .arg("-c")
        .arg("diff.external=")
        .arg("-C")
        .arg(root)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    fn collect(
        reader: impl Read + Send + 'static,
        control: Option<RequestControl>,
    ) -> std::thread::JoinHandle<Result<Vec<u8>>> {
        std::thread::spawn(move || {
            let mut reader = reader.take(OUTPUT_LIMIT + 1);
            let mut bytes = vec![];
            let mut chunk = [0u8; 64 * 1024];
            loop {
                checkpoint(control.as_ref())?;
                let count = match reader.read(&mut chunk) {
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                checkpoint(control.as_ref())?;
                if count == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..count]);
            }
            Ok(bytes)
        })
    }
    let stdout = collect(
        child
            .stdout
            .take()
            .ok_or_else(|| Error::new("GIT_ERROR", "missing stdout", 1))?,
        control.cloned(),
    );
    let stderr = collect(
        child
            .stderr
            .take()
            .ok_or_else(|| Error::new("GIT_ERROR", "missing stderr", 1))?,
        control.cloned(),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if checkpoint(control).is_err() || std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    };
    let out = stdout
        .join()
        .map_err(|_| Error::new("GIT_ERROR", "stdout reader panicked", 1))?;
    let err = stderr
        .join()
        .map_err(|_| Error::new("GIT_ERROR", "stderr reader panicked", 1))?;
    checkpoint(control)?;
    let out = out?;
    let err = err?;
    let status = status.ok_or_else(|| Error::new("GIT_TIMEOUT", "Git exceeded five seconds", 9))?;
    if out.len() as u64 > OUTPUT_LIMIT || err.len() as u64 > OUTPUT_LIMIT {
        return Err(Error::new(
            "GIT_OUTPUT_LIMIT",
            "Git output exceeds 8 MiB",
            7,
        ));
    }
    if !status.success() {
        return Err(Error::new(
            "GIT_ERROR",
            String::from_utf8_lossy(&err).trim(),
            2,
        ));
    }
    String::from_utf8(out).map_err(|_| {
        Error::new(
            "GIT_ENCODING",
            "Git output is not UTF-8; unsupported filename encoding",
            7,
        )
    })
}
pub fn head(root: &Path) -> Option<String> {
    git(root, &["rev-parse", "--verify", "HEAD"])
        .ok()
        .map(|s| s.trim().to_owned())
}

#[cfg(test)]
mod byte_tests;
#[cfg(test)]
mod confinement_tests;
#[cfg(test)]
mod control_tests;
#[cfg(test)]
mod filename_tests;
#[cfg(test)]
mod root_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_and_limits() {
        let d = tempfile::tempdir().unwrap();
        let r = root(d.path()).unwrap();
        fs::create_dir(r.join(".git")).unwrap();
        fs::create_dir(r.join("target")).unwrap();
        fs::write(r.join("ok.rs"), "fn ok(){} ").unwrap();
        fs::write(r.join("skip.py"), "x=1").unwrap();
        fs::write(r.join(".gitignore"), "skip.py\n").unwrap();
        fs::write(r.join("target/bad.rs"), "fn bad(){}").unwrap();
        let c = Config::default();
        let inv = discover(&r, &c).unwrap();
        assert_eq!(inv.files.len(), 1);
        assert_eq!(inv.files[0].path, "ok.rs");
        assert!(read_confined(&r, "../x", 100).is_err());
        assert!(read_confined(&r, "ok.rs", 1).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.rs"), "fn secret(){}").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret.rs"), d.path().join("link.rs"))
            .unwrap();
        let r = root(d.path()).unwrap();
        assert!(read_confined(&r, "link.rs", 100).is_err());
        let mut c = Config::default();
        c.repository.follow_symlinks = true;
        assert!(discover(&r, &c).unwrap().files.is_empty());
    }
}
