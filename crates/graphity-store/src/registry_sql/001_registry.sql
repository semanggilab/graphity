-- Graphity registry (T1.02): global metadata only. Workspace graph data lives in
-- one separate database per workspace (T1.03). IDs are immutable UUIDs; slugs
-- are renameable aliases.
CREATE TABLE workspace (
    workspace_id TEXT PRIMARY KEY,
    slug TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    db_path TEXT NOT NULL,
    policy_version INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now'))
);

CREATE TABLE project (
    project_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspace(workspace_id),
    slug TEXT NOT NULL,
    name TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
    UNIQUE (workspace_id, slug),
    UNIQUE (workspace_id, project_id)
);

-- project_id NULL = shared source (visible to every project in the workspace).
CREATE TABLE source (
    source_id TEXT PRIMARY KEY,
    workspace_id TEXT NOT NULL REFERENCES workspace(workspace_id),
    project_id TEXT,
    slug TEXT NOT NULL,
    root_path TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('code','documentation','mixed')),
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ','now')),
    UNIQUE (workspace_id, slug),
    UNIQUE (workspace_id, root_path),
    FOREIGN KEY (workspace_id, project_id) REFERENCES project(workspace_id, project_id)
);

CREATE INDEX idx_project_workspace ON project(workspace_id);
CREATE INDEX idx_source_workspace_project ON source(workspace_id, project_id);
