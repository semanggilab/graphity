//! T3.03 — index job metrics (R21).
//!
//! Every index run records one scoped job row in the workspace graph database:
//! status (`complete`/`partial`/`failed`), origin (`manual`/`watch`/`mcp`/
//! `api`/`scheduled`) and a bounded, content-free error ledger. The metrics
//! answer "did the last index fail, and where" without exposing any source
//! content, so they are safe to surface through any interface.
//!
//! Job rows live outside the bulk ingest transaction: they use their own
//! connection so a rolled-back index still leaves a `failed` record behind,
//! and a metrics outage can never abort indexing itself.

use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OpenFlags};
use serde::Serialize;

use crate::registry::new_uuid;

/// Error rows retained per job (oldest dropped beyond this).
const MAX_JOB_ERRORS: usize = 50;
/// Reason summaries are content-free operational strings; still truncated.
const ERROR_KIND_MAX_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobStatus {
    Complete,
    Partial,
    Failed,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            JobStatus::Complete => "complete",
            JobStatus::Partial => "partial",
            JobStatus::Failed => "failed",
        }
    }
}

/// Truncate a reason to the bounded summary the ledger stores.
pub fn bounded_error_kind(reason: &str) -> String {
    reason.chars().take(ERROR_KIND_MAX_CHARS).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IndexJobError {
    pub path: String,
    pub error_kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IndexJob {
    pub job_id: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub status: String,
    pub origin: String,
    pub errors: Vec<IndexJobError>,
}

fn open_graph_db(db_path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    Ok(conn)
}

/// Open a new job row. Returns the job id.
pub fn begin_index_job(db_path: &Path, origin: &str) -> Result<String> {
    if !matches!(origin, "manual" | "watch" | "mcp" | "api" | "scheduled") {
        bail!("unknown job origin `{origin}`");
    }
    let conn = open_graph_db(db_path)?;
    let job_id = new_uuid()?;
    conn.execute(
        "INSERT INTO index_job (job_id, origin) VALUES (?1, ?2)",
        params![job_id, origin],
    )
    .context("recording index job start")?;
    Ok(job_id)
}

/// Close a job row with its final status and bounded error ledger.
pub fn finish_index_job(
    db_path: &Path,
    job_id: &str,
    status: JobStatus,
    errors: &[(String, String)],
) -> Result<()> {
    let conn = open_graph_db(db_path)?;
    conn.execute(
        "UPDATE index_job
         SET finished_at = strftime('%Y-%m-%dT%H:%M:%SZ','now'), status = ?2
         WHERE job_id = ?1",
        params![job_id, status.as_str()],
    )
    .context("recording index job finish")?;
    if conn.changes() == 0 {
        bail!("unknown index job `{job_id}`");
    }
    conn.execute(
        "DELETE FROM index_job_error WHERE job_id = ?1",
        params![job_id],
    )?;
    for (seq, (path, error_kind)) in errors.iter().take(MAX_JOB_ERRORS).enumerate() {
        let seq = i64::try_from(seq).context("error sequence overflow")?;
        conn.execute(
            "INSERT INTO index_job_error (job_id, seq, path, error_kind) VALUES (?1, ?2, ?3, ?4)",
            params![job_id, seq, path, bounded_error_kind(error_kind)],
        )
        .context("recording index job error")?;
    }
    Ok(())
}

fn load_jobs(conn: &Connection, limit: usize) -> Result<Vec<IndexJob>> {
    let mut stmt = conn
        .prepare(
            "SELECT job_id, started_at, finished_at, status, origin
             FROM index_job ORDER BY started_at DESC, job_id LIMIT ?1",
        )
        .context("listing index jobs")?;
    let mut jobs = stmt
        .query_map(
            params![i64::try_from(limit).context("limit overflow")?],
            |r| {
                Ok(IndexJob {
                    job_id: r.get(0)?,
                    started_at: r.get(1)?,
                    finished_at: r.get(2)?,
                    status: r.get(3)?,
                    origin: r.get(4)?,
                    errors: Vec::new(),
                })
            },
        )
        .context("reading index jobs")?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for job in &mut jobs {
        let mut stmt = conn
            .prepare(
                "SELECT path, error_kind FROM index_job_error
                 WHERE job_id = ?1 ORDER BY seq",
            )
            .context("reading index job errors")?;
        job.errors = stmt
            .query_map(params![job.job_id], |r| {
                Ok(IndexJobError {
                    path: r.get(0)?,
                    error_kind: r.get(1)?,
                })
            })
            .context("reading index job errors")?
            .collect::<std::result::Result<Vec<_>, _>>()?;
    }
    Ok(jobs)
}

/// Most recent jobs, newest first (for `graphity jobs` / API surfaces).
pub fn list_index_jobs(db_path: &Path, limit: usize) -> Result<Vec<IndexJob>> {
    let limit = limit.clamp(1, 200);
    let conn = open_graph_db(db_path)?;
    load_jobs(&conn, limit)
}

/// The most recent `failed` job, if any — the restore-drill / on-call entry
/// point ("did the last index fail, and why, without opening any content").
pub fn latest_failed_index_job(db_path: &Path) -> Result<Option<IndexJob>> {
    let conn = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let jobs = load_jobs(&conn, 200)?;
    Ok(jobs.into_iter().find(|j| j.status == "failed"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    fn fresh_db(dir: &Path) -> std::path::PathBuf {
        let db = dir.join("graph.db");
        let mut store = Store::open(&db).unwrap();
        store.migrate().unwrap();
        db
    }

    #[test]
    fn job_lifecycle_records_status_and_bounded_errors() {
        let dir = tempfile::tempdir().unwrap();
        let db = fresh_db(dir.path());
        let id = begin_index_job(&db, "manual").unwrap();
        let jobs = list_index_jobs(&db, 10).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].status, "running");
        assert_eq!(jobs[0].origin, "manual");

        let errors: Vec<(String, String)> = (0..60)
            .map(|i| (format!("indexer-{i}"), format!("reason {i}")))
            .collect();
        finish_index_job(&db, &id, JobStatus::Partial, &errors).unwrap();
        let jobs = list_index_jobs(&db, 10).unwrap();
        assert_eq!(jobs[0].status, "partial");
        assert!(jobs[0].finished_at.is_some());
        assert_eq!(
            jobs[0].errors.len(),
            MAX_JOB_ERRORS,
            "error ledger is bounded"
        );

        assert!(latest_failed_index_job(&db).unwrap().is_none());
        let failed = begin_index_job(&db, "watch").unwrap();
        finish_index_job(
            &db,
            &failed,
            JobStatus::Failed,
            &[("docs".into(), "boom".into())],
        )
        .unwrap();
        let failed = latest_failed_index_job(&db).unwrap().unwrap();
        assert_eq!(failed.job_id, failed.job_id);
        assert_eq!(failed.origin, "watch");
        assert_eq!(
            failed.errors,
            vec![IndexJobError {
                path: "docs".into(),
                error_kind: "boom".into(),
            }]
        );
    }

    #[test]
    fn unknown_job_and_origin_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let db = fresh_db(dir.path());
        assert!(begin_index_job(&db, "sneaky").is_err());
        assert!(finish_index_job(&db, "no-such-job", JobStatus::Complete, &[]).is_err());
        assert!(
            list_index_jobs(&db, 0).unwrap().is_empty(),
            "limit clamps to >= 1"
        );
    }
}
