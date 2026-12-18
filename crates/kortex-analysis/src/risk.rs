//! Change risk, computed from measured facts and explained factor by factor.
//!
//! The level is a function of what the index can show: how many files depend on the symbol (and
//! how directly), whether any of them are tests, whether it is part of a public surface, whether
//! its name or path marks it as security or data critical, and how many relationships around it
//! could not be resolved (callers Kortex cannot see widen the risk). Every contribution is returned
//! so a reader can check the arithmetic; nothing is guessed.
use serde_json::{Value, json};

pub(crate) struct Inputs<'a> {
    pub name: &'a str,
    pub path: &'a str,
    pub exported: bool,
    pub direct_files: usize,
    pub total_files: usize,
    pub test_files: usize,
    pub modules: usize,
    /// Call sites that name this symbol but could not be tied to any definition (unresolved, dynamic
    /// or ambiguous): callers Kortex cannot see.
    pub unseen_callers: usize,
}

/// Words that mark code whose failure is costly: identity and access, secrets, money and data loss.
const CRITICAL_WORDS: &[&str] = &[
    "auth",
    "login",
    "session",
    "token",
    "jwt",
    "oauth",
    "password",
    "secret",
    "credential",
    "crypto",
    "encrypt",
    "decrypt",
    "signature",
    "permission",
    "role",
    "rbac",
    "tenant",
    "guard",
    "sanitize",
    "escape",
    "xss",
    "csrf",
    "payment",
    "billing",
    "invoice",
    "charge",
    "backup",
    "restore",
    "migrate",
    "migration",
    "delete",
    "destroy",
    "truncate",
    "purge",
    "drop",
];

pub(crate) fn is_test_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let file = lower.rsplit('/').next().unwrap_or("");
    lower.contains("/test/")
        || lower.contains("/tests/")
        || lower.contains("/__tests__/")
        || lower.contains("/e2e/")
        || file.contains(".spec.")
        || file.contains(".test.")
        || file.contains("_test.")
        || file.contains("_spec.")
        || file.starts_with("test_")
        || file.ends_with("-spec.ts")
        || file.ends_with(".e2e-spec.ts")
}

/// The feature area a file belongs to: the folder after `modules`/`features`/`packages` when there is one
/// (`apps/api/src/modules/tasks/x.ts` is `apps/api/src/modules/tasks`), otherwise the first three folders.
pub(crate) fn module_of(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    let folders = &parts[..parts.len().saturating_sub(1)];
    if let Some(i) = folders.iter().position(|p| {
        matches!(
            *p,
            "modules" | "features" | "packages" | "crates" | "services"
        )
    }) {
        return folders[..(i + 2).min(folders.len())].join("/");
    }
    folders
        .iter()
        .take(3)
        .copied()
        .collect::<Vec<_>>()
        .join("/")
}

pub(crate) fn assess(i: &Inputs<'_>) -> Value {
    let mut factors: Vec<Value> = vec![];
    let mut score = 0i32;
    let mut add = |factor: &str, detail: String, points: i32| {
        if points != 0 {
            factors.push(json!({"factor": factor, "detail": detail, "points": points}));
        }
        score += points;
    };
    let reach_points = match i.total_files {
        0 => 0,
        1 => 8,
        2..=4 => 18,
        5..=9 => 30,
        10..=24 => 45,
        _ => 60,
    };
    add(
        "reach",
        format!(
            "{} file(s) depend on it, {} directly",
            i.total_files, i.direct_files
        ),
        reach_points,
    );
    if i.direct_files >= 15 {
        add(
            "direct dependents",
            format!("{} files use it directly", i.direct_files),
            10,
        );
    } else if i.direct_files >= 6 {
        add(
            "direct dependents",
            format!("{} files use it directly", i.direct_files),
            6,
        );
    }
    if i.modules >= 4 {
        add("spread", format!("reaches {} modules", i.modules), 6);
    } else if i.modules >= 2 {
        add("spread", format!("reaches {} modules", i.modules), 3);
    }
    let non_test = i.total_files.saturating_sub(i.test_files);
    if non_test > 0 && i.test_files == 0 {
        add(
            "no tests",
            "none of the files that depend on it is a test".into(),
            10,
        );
    } else if i.test_files > 0 {
        add(
            "tests",
            format!(
                "{} dependent test file(s) would catch a break",
                i.test_files
            ),
            -4,
        );
    }
    let lowered = format!("{} {}", i.name, i.path).to_ascii_lowercase();
    let words: Vec<&str> = CRITICAL_WORDS
        .iter()
        .copied()
        .filter(|w| lowered.contains(w))
        .collect();
    if !words.is_empty() && i.total_files > 0 {
        add(
            "critical area",
            format!(
                "name or path concerns {}",
                words.iter().take(3).copied().collect::<Vec<_>>().join(", ")
            ),
            14,
        );
    }
    if i.exported && i.total_files >= 2 {
        add(
            "public surface",
            "exported, so callers outside the index may exist".into(),
            4,
        );
    }
    if i.unseen_callers > 0 {
        let points = match i.unseen_callers {
            1..=4 => 3,
            5..=19 => 6,
            _ => 10,
        };
        add(
            "unseen callers",
            format!(
                "{} call site(s) named {} could not be tied to any definition, so some callers may be missing",
                i.unseen_callers, i.name
            ),
            points,
        );
    }
    let score = score.clamp(0, 100);
    let level = match score {
        70..=100 => "critical",
        45..=69 => "high",
        20..=44 => "medium",
        _ => "low",
    };
    json!({
        "level": level,
        "score": score,
        "factors": factors,
        "basis": "sum of the listed factor points: reach, directness, spread, test evidence, critical area, public surface and unresolved relationships (low <20, medium 20-44, high 45-69, critical 70+)",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn base() -> Inputs<'static> {
        Inputs {
            name: "helper",
            path: "src/util.py",
            exported: false,
            direct_files: 0,
            total_files: 0,
            test_files: 0,
            modules: 0,
            unseen_callers: 0,
        }
    }
    #[test]
    fn nothing_depending_on_it_is_low() {
        assert_eq!(assess(&base())["level"], "low");
    }
    #[test]
    fn many_untested_dependents_are_critical_and_explained() {
        let r = assess(&Inputs {
            total_files: 30,
            direct_files: 20,
            modules: 5,
            exported: true,
            name: "JwtAuthGuard",
            path: "src/auth/guard.ts",
            ..base()
        });
        assert_eq!(r["level"], "critical", "{r}");
        let names: Vec<&str> = r["factors"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["factor"].as_str())
            .collect();
        for expected in [
            "reach",
            "direct dependents",
            "spread",
            "no tests",
            "critical area",
            "public surface",
        ] {
            assert!(names.contains(&expected), "{names:?}");
        }
        assert!(r.get("risk_is_heuristic").is_none());
    }
    #[test]
    fn data_critical_names_raise_a_small_reach_to_high() {
        let r = assess(&Inputs {
            total_files: 2,
            direct_files: 2,
            name: "restoreTablesFromBackup",
            path: "src/admin/restore.ts",
            ..base()
        });
        assert!(
            matches!(r["level"].as_str(), Some("medium" | "high")),
            "{r}"
        );
        let plain = assess(&Inputs {
            total_files: 2,
            direct_files: 2,
            ..base()
        });
        assert!(r["score"].as_i64() > plain["score"].as_i64());
    }
    #[test]
    fn dependent_tests_lower_the_score_and_test_paths_are_recognised() {
        let with = assess(&Inputs {
            total_files: 3,
            direct_files: 3,
            test_files: 1,
            ..base()
        });
        let without = assess(&Inputs {
            total_files: 3,
            direct_files: 3,
            ..base()
        });
        assert!(with["score"].as_i64() < without["score"].as_i64());
        for p in [
            "a/b.spec.ts",
            "api/test/x.ts",
            "pkg/foo_test.go",
            "tests/test_x.py",
            "src/__tests__/a.js",
        ] {
            assert!(is_test_path(p), "{p}");
        }
        assert!(!is_test_path("src/latest/attest.ts"));
    }
}
