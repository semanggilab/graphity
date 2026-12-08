-- T3.03: index job metrics. Scoped operational records only: statuses,
-- counters and bounded error summaries (indexer/reason, never file content
-- or query text). One row per index run; errors capped by the writer.
CREATE TABLE IF NOT EXISTS index_job (
    job_id TEXT PRIMARY KEY,
    started_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
    finished_at TEXT,
    status TEXT NOT NULL DEFAULT 'running'
        CHECK (status IN ('running','complete','partial','failed')),
    origin TEXT NOT NULL DEFAULT 'manual'
        CHECK (origin IN ('manual','watch','mcp','api','scheduled'))
);

-- Bounded per-job error ledger: at most MAX_JOB_ERRORS rows per job, written
-- by finish_index_job. `path` holds the indexer/scope label, `error_kind` a
-- truncated, content-free reason summary.
CREATE TABLE IF NOT EXISTS index_job_error (
    job_id TEXT NOT NULL REFERENCES index_job(job_id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    path TEXT NOT NULL,
    error_kind TEXT NOT NULL,
    PRIMARY KEY (job_id, seq)
);

CREATE INDEX IF NOT EXISTS idx_index_job_started ON index_job(started_at);
