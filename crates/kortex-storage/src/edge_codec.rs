//! Compact stored form of a relationship. The columns of the `edges` table already hold the
//! identifiers, kind, resolution and confidence, so the JSON next to them keeps only the rest
//! (span, resolver, evidence, candidates). That roughly halves the bytes of the largest table.
//! Rows written by older versions hold the complete edge and are still read.
use kortex_core::{Edge, Result, Span};
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
struct ResidualRef<'a> {
    /// `[start_byte, end_byte, start_line, start_col, end_line, end_col]`.
    source_span: [usize; 6],
    resolver: &'a str,
    evidence: &'a str,
    #[serde(skip_serializing_if = "<[String]>::is_empty")]
    candidates: &'a [String],
}
#[derive(Deserialize)]
#[serde(untagged)]
enum StoredSpan {
    Compact([usize; 6]),
    Full(Span),
}
impl StoredSpan {
    fn into_span(self) -> Span {
        match self {
            Self::Full(span) => span,
            Self::Compact(
                [
                    start_byte,
                    end_byte,
                    start_line,
                    start_col,
                    end_line,
                    end_col,
                ],
            ) => Span {
                start_byte,
                end_byte,
                start_line,
                start_col,
                end_line,
                end_col,
            },
        }
    }
}
#[derive(Deserialize)]
struct Residual {
    source_span: StoredSpan,
    #[serde(default)]
    resolver: String,
    #[serde(default)]
    evidence: String,
    #[serde(default)]
    candidates: Vec<String>,
}

/// The JSON stored in `edges.data_json`.
pub(crate) fn residual_json(edge: &Edge) -> Result<String> {
    Ok(serde_json::to_string(&ResidualRef {
        source_span: [
            edge.source_span.start_byte,
            edge.source_span.end_byte,
            edge.source_span.start_line,
            edge.source_span.start_col,
            edge.source_span.end_line,
            edge.source_span.end_col,
        ],
        resolver: &edge.resolver,
        evidence: &edge.evidence,
        candidates: &edge.candidates,
    })?)
}

/// Columns of an `edges` row that `edge_from_row` expects, in order:
/// `id,repo_id,source_id,target_id,kind,resolution,confidence,data_json`.
pub(crate) fn edge_from_row(
    row: &rusqlite::Row<'_>,
    first: usize,
) -> rusqlite::Result<(Edge, bool)> {
    let raw: String = row.get(first + 7)?;
    let complete = raw.contains("\"source_id\"");
    if complete {
        // Written by an older version: the JSON is the whole edge.
        return Ok((
            serde_json::from_str(&raw).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    first + 7,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?,
            true,
        ));
    }
    let residual: Residual = serde_json::from_str(&raw).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            first + 7,
            rusqlite::types::Type::Text,
            Box::new(e),
        )
    })?;
    Ok((
        Edge {
            id: row.get(first)?,
            repo_id: row.get(first + 1)?,
            source_id: row.get(first + 2)?,
            target_id: row.get(first + 3)?,
            kind: row.get(first + 4)?,
            resolution: row.get(first + 5)?,
            confidence: row.get(first + 6)?,
            source_span: residual.source_span.into_span(),
            resolver: residual.resolver,
            evidence: residual.evidence,
            candidates: residual.candidates,
        },
        false,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn residual_round_trips_through_columns_and_old_rows_still_read() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE edges(id,repo_id,source_id,target_id,kind,resolution,confidence,data_json)").unwrap();
        let edge = Edge {
            id: "e1".into(),
            repo_id: "r".into(),
            source_id: "s".into(),
            target_id: None,
            kind: "CALLS".into(),
            source_span: Span::default(),
            resolution: "unresolved".into(),
            confidence: 0.25,
            resolver: "x".into(),
            evidence: "a.py:3: f".into(),
            candidates: vec!["c1".into()],
        };
        let small = residual_json(&edge).unwrap();
        assert!(!small.contains("repo_id") && !small.contains("source_id"));
        conn.execute(
            "INSERT INTO edges VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            rusqlite::params![
                edge.id,
                edge.repo_id,
                edge.source_id,
                edge.target_id,
                edge.kind,
                edge.resolution,
                edge.confidence,
                small
            ],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO edges VALUES('e2','r','s',NULL,'CALLS','unresolved',0.25,?1)",
            [serde_json::to_string(&Edge {
                id: "e2".into(),
                ..edge.clone()
            })
            .unwrap()],
        )
        .unwrap();
        let mut stmt = conn.prepare("SELECT id,repo_id,source_id,target_id,kind,resolution,confidence,data_json FROM edges ORDER BY id").unwrap();
        let rows: Vec<(Edge, bool)> = stmt
            .query_map([], |r| edge_from_row(r, 0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(rows[0].0, edge);
        assert!(!rows[0].1);
        assert_eq!(rows[1].0.id, "e2");
        assert!(rows[1].1);
    }
}
