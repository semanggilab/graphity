-- T3.03: append-only operations audit in the registry. Actions and targets
-- are identifiers only (slugs, ids, bundle paths) — never source content.
CREATE TABLE IF NOT EXISTS audit_event (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    ts TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
    actor TEXT NOT NULL DEFAULT 'local',
    action TEXT NOT NULL,
    target TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('ok','error'))
);

CREATE INDEX IF NOT EXISTS idx_audit_event_ts ON audit_event(ts);
