//! Graphity registry (T1.02, R02): workspaces, projects and sources.
//!
//! Global metadata only (`registry.sqlite`); each workspace's graph lives in its
//! own database. Ids are immutable UUIDv4 strings, slugs are renameable aliases.
//! A workspace is the isolation boundary: every project/source operation is
//! scoped by `workspace_id`, and unknown or foreign ids fail closed.

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};

use crate::migrations::{apply_list, Migration};
use crate::StoreError;

const REGISTRY_MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("./registry_sql/001_registry.sql"),
    },
    Migration {
        version: 2,
        sql: include_str!("./registry_sql/002_source_view.sql"),
    },
    Migration {
        version: 3,
        sql: include_str!("./registry_sql/003_audit.sql"),
    },
];

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("invalid {what} `{value}`: {reason}")]
    Invalid {
        what: &'static str,
        value: String,
        reason: String,
    },
    #[error("{what} `{selector}` not found")]
    NotFound {
        what: &'static str,
        selector: String,
    },
    #[error("{what} `{value}` already exists")]
    Duplicate { what: &'static str, value: String },
    #[error("source root `{root}` is already registered as source `{existing}`")]
    DuplicateRoot { root: String, existing: String },
    #[error("path `{path}` escapes source root `{root}`")]
    PathEscape { path: String, root: String },
    #[error("destructive operation `{0}` requires explicit confirmation")]
    ConfirmationRequired(&'static str),
    #[error("{0} still has dependent records")]
    InUse(&'static str),
    #[error("io error on `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub type RegistryResult<T> = Result<T, RegistryError>;

/// One operations audit record (T3.03): identifiers and outcome only.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AuditEvent {
    pub seq: i64,
    pub ts: String,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub outcome: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    pub id: String,
    pub slug: String,
    pub name: String,
    /// Relative to the registry directory: `workspaces/<id>/graph.sqlite`.
    pub db_path: String,
    pub policy_version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub workspace_id: String,
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Code,
    Documentation,
    Mixed,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Code => "code",
            Self::Documentation => "documentation",
            Self::Mixed => "mixed",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "code" => Some(Self::Code),
            "documentation" => Some(Self::Documentation),
            "mixed" => Some(Self::Mixed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub id: String,
    pub workspace_id: String,
    /// `None` = shared source, visible to every project in the workspace.
    pub project_id: Option<String>,
    pub slug: String,
    /// Canonical (symlink-resolved) absolute path.
    pub root_path: PathBuf,
    pub kind: SourceKind,
    pub enabled: bool,
}

/// How a revision view relates to its base source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    /// A Git linked worktree whose gitdir was verified to belong to the base repo.
    GitWorktree,
    /// Any other separate checkout (clone, copy, export); no Git relation is claimed.
    Checkout,
}

impl ViewKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GitWorktree => "git-worktree",
            Self::Checkout => "checkout",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "git-worktree" => Some(Self::GitWorktree),
            "checkout" => Some(Self::Checkout),
            _ => None,
        }
    }
}

/// A source that is a revision view (branch/worktree/checkout) of `base_source_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceView {
    pub source_id: String,
    pub base_source_id: String,
    pub label: String,
    pub kind: ViewKind,
}

pub struct Registry {
    conn: Connection,
    path: PathBuf,
}

fn validate_slug(what: &'static str, slug: &str) -> RegistryResult<()> {
    let bad = |reason: &str| RegistryError::Invalid {
        what,
        value: slug.to_string(),
        reason: reason.to_string(),
    };
    let b = slug.as_bytes();
    if b.is_empty() || b.len() > 63 {
        return Err(bad("must be 1-63 characters"));
    }
    if !(b[0].is_ascii_lowercase() || b[0].is_ascii_digit()) {
        return Err(bad("must start with a lowercase letter or digit"));
    }
    if !b
        .iter()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-' || *c == b'_')
    {
        return Err(bad("only a-z, 0-9, '-' and '_' are allowed"));
    }
    // An alias shaped like a UUID could shadow another record's id in selectors.
    if b.len() == 36 && b[8] == b'-' && b[13] == b'-' && b[18] == b'-' && b[23] == b'-' {
        return Err(bad("must not look like a UUID"));
    }
    Ok(())
}

fn non_empty_name(name: &str) -> RegistryResult<()> {
    if name.trim().is_empty() {
        return Err(RegistryError::Invalid {
            what: "name",
            value: name.to_string(),
            reason: "must not be empty".into(),
        });
    }
    Ok(())
}

/// Random (version 4, RFC 4122 variant) UUID.
pub(crate) fn new_uuid() -> RegistryResult<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| RegistryError::Io {
        path: "<random>".into(),
        source: std::io::Error::other(e.to_string()),
    })?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &h[0..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..32]
    ))
}

fn row_workspace(r: &rusqlite::Row<'_>) -> rusqlite::Result<Workspace> {
    Ok(Workspace {
        id: r.get(0)?,
        slug: r.get(1)?,
        name: r.get(2)?,
        db_path: r.get(3)?,
        policy_version: r.get(4)?,
    })
}

fn row_project(r: &rusqlite::Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        slug: r.get(2)?,
        name: r.get(3)?,
    })
}

fn row_source(r: &rusqlite::Row<'_>) -> rusqlite::Result<Source> {
    let kind: String = r.get(5)?;
    let root: String = r.get(4)?;
    Ok(Source {
        id: r.get(0)?,
        workspace_id: r.get(1)?,
        project_id: r.get(2)?,
        slug: r.get(3)?,
        root_path: PathBuf::from(root),
        kind: SourceKind::parse(&kind).unwrap_or(SourceKind::Mixed),
        enabled: r.get::<_, i64>(6)? != 0,
    })
}

fn row_view(r: &rusqlite::Row<'_>) -> rusqlite::Result<SourceView> {
    let kind: String = r.get(3)?;
    Ok(SourceView {
        source_id: r.get(0)?,
        base_source_id: r.get(1)?,
        label: r.get(2)?,
        kind: ViewKind::parse(&kind).unwrap_or(ViewKind::Checkout),
    })
}

fn validate_view_label(label: &str) -> RegistryResult<()> {
    if label.is_empty() || label.len() > 128 || label.chars().any(char::is_control) {
        return Err(RegistryError::Invalid {
            what: "view label",
            value: label.chars().take(32).collect(),
            reason: "must be 1-128 characters without control characters".into(),
        });
    }
    Ok(())
}

/// Classifies `root` relative to the base repository without running Git.
/// A `.git` *file* (linked worktree) must point into `<base>/.git/worktrees/`
/// and the worktree admin dir must point back at `<root>/.git`; anything that
/// claims to be a worktree of another repository is rejected. A `.git`
/// directory or no `.git` is a plain checkout (no Git relation is claimed).
fn classify_checkout(base_root: &Path, root: &Path) -> RegistryResult<ViewKind> {
    use std::io::Read;
    let bad = |reason: &str| RegistryError::Invalid {
        what: "view root",
        value: root.display().to_string(),
        reason: reason.to_string(),
    };
    let git = root.join(".git");
    let Ok(meta) = std::fs::symlink_metadata(&git) else {
        return Ok(ViewKind::Checkout);
    };
    if meta.file_type().is_symlink() {
        return Err(bad(".git is a symlink"));
    }
    if !meta.is_file() {
        return Ok(ViewKind::Checkout);
    }
    let mut text = String::new();
    std::fs::File::open(&git)
        .and_then(|f| f.take(4097).read_to_string(&mut text))
        .map_err(|_| bad("cannot read .git file"))?;
    if text.len() > 4096 {
        return Err(bad(".git file is too large"));
    }
    let target = text
        .lines()
        .next()
        .and_then(|l| l.strip_prefix("gitdir: "))
        .ok_or_else(|| bad("unrecognised .git file"))?;
    let gitdir = std::fs::canonicalize(root.join(target.trim()))
        .map_err(|_| bad("worktree gitdir does not exist"))?;
    let admin = std::fs::canonicalize(base_root.join(".git").join("worktrees"))
        .map_err(|_| bad("base source has no linked worktrees"))?;
    if gitdir.parent() != Some(admin.as_path()) {
        return Err(bad(
            "worktree does not belong to the base source's repository",
        ));
    }
    let back = std::fs::read_to_string(gitdir.join("gitdir"))
        .map_err(|_| bad("worktree back-link missing"))?;
    let back =
        std::fs::canonicalize(back.trim()).map_err(|_| bad("worktree back-link is dangling"))?;
    if back != root.join(".git") {
        return Err(bad("worktree back-link does not point at this root"));
    }
    Ok(ViewKind::GitWorktree)
}

const WS_COLS: &str = "workspace_id, slug, name, db_path, policy_version";
const PROJECT_COLS: &str = "project_id, workspace_id, slug, name";
const SOURCE_COLS: &str = "source_id, workspace_id, project_id, slug, root_path, kind, enabled";

impl Registry {
    /// Open (or create) the registry database at `path` and apply migrations.
    pub fn open(path: impl AsRef<Path>) -> RegistryResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|source| RegistryError::Io {
                    path: parent.display().to_string(),
                    source,
                })?;
            }
        }
        let mut conn = Connection::open(&path)?;
        // Foreign keys are enforced (unlike the legacy graph store).
        conn.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000;",
        )?;
        apply_list(&mut conn, REGISTRY_MIGRATIONS)?;
        Ok(Self { conn, path })
    }

    /// Open an existing supported registry without creating or migrating it.
    pub fn open_read_only(path: impl AsRef<Path>) -> RegistryResult<Self> {
        let path = path.as_ref().to_path_buf();
        let conn = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let expected_max = REGISTRY_MIGRATIONS.len();
        let supported: bool = conn.query_row(
            &format!(
                "SELECT COUNT(*)>=1 AND MIN(version)=1 AND MAX(version)=COUNT(*) \
                 AND MAX(version)<={expected_max} FROM schema_version"
            ),
            [],
            |r| r.get(0),
        )?;
        if !supported {
            return Err(RegistryError::Invalid {
                what: "registry schema",
                value: "unsupported".into(),
                reason: "registry requires a supported schema".into(),
            });
        }
        Ok(Self { conn, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn create_workspace(&mut self, slug: &str, name: &str) -> RegistryResult<Workspace> {
        validate_slug("workspace slug", slug)?;
        non_empty_name(name)?;
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM workspace WHERE slug=?1)",
            params![slug],
            |r| r.get(0),
        )?;
        if exists {
            return Err(RegistryError::Duplicate {
                what: "workspace",
                value: slug.into(),
            });
        }
        let id = new_uuid()?;
        let db_path = format!("workspaces/{id}/graph.sqlite");
        self.conn.execute(
            "INSERT INTO workspace (workspace_id, slug, name, db_path) VALUES (?1,?2,?3,?4)",
            params![id, slug, name, db_path],
        )?;
        self.record_audit("workspace.create", &id)?;
        self.resolve_workspace(&id)
    }

    /// Resolve a workspace by UUID or unique alias; unknown selectors fail closed.
    pub fn resolve_workspace(&self, selector: &str) -> RegistryResult<Workspace> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {WS_COLS} FROM workspace WHERE workspace_id=?1 OR slug=?1 \
                     ORDER BY workspace_id=?1 DESC LIMIT 1"
                ),
                params![selector],
                row_workspace,
            )
            .optional()?
            .ok_or_else(|| RegistryError::NotFound {
                what: "workspace",
                selector: selector.into(),
            })
    }

    pub fn list_workspaces(&self) -> RegistryResult<Vec<Workspace>> {
        let mut st = self
            .conn
            .prepare(&format!("SELECT {WS_COLS} FROM workspace ORDER BY slug"))?;
        let rows = st.query_map([], row_workspace)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// At most 1001 rows: callers may report truncation at 1000.
    pub fn list_workspaces_bounded(&self) -> RegistryResult<Vec<Workspace>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {WS_COLS} FROM workspace ORDER BY slug LIMIT 1001"
        ))?;
        let rows = st.query_map([], row_workspace)?.collect::<Result<_, _>>()?;
        Ok(rows)
    }

    pub fn rename_workspace(
        &mut self,
        selector: &str,
        new_slug: &str,
    ) -> RegistryResult<Workspace> {
        validate_slug("workspace slug", new_slug)?;
        let ws = self.resolve_workspace(selector)?;
        let taken: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM workspace WHERE slug=?1 AND workspace_id<>?2)",
            params![new_slug, ws.id],
            |r| r.get(0),
        )?;
        if taken {
            return Err(RegistryError::Duplicate {
                what: "workspace",
                value: new_slug.into(),
            });
        }
        self.conn.execute(
            "UPDATE workspace SET slug=?1 WHERE workspace_id=?2",
            params![new_slug, ws.id],
        )?;
        self.record_audit("workspace.rename", &ws.id)?;
        self.resolve_workspace(&ws.id)
    }

    /// Absolute path of the workspace graph database (not created here).
    pub fn workspace_db_path(&self, ws: &Workspace) -> PathBuf {
        self.path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(&ws.db_path)
    }

    /// Validate the immutable workspace database location before opening it.
    /// Existing path components must not be symlinks; absent components may
    /// be created later by an authorized writer.
    pub fn workspace_db_path_checked(&self, ws: &Workspace) -> RegistryResult<PathBuf> {
        let bytes = ws.id.as_bytes();
        let valid_id = bytes.len() == 36
            && bytes.iter().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    *b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            });
        let expected = format!("workspaces/{}/graph.sqlite", ws.id);
        if !valid_id || ws.db_path != expected {
            return Err(RegistryError::Invalid {
                what: "workspace database path",
                value: "invalid".into(),
                reason: "path must match the workspace identity".into(),
            });
        }
        let base = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let base = base.canonicalize().map_err(|source| RegistryError::Io {
            path: "registry directory".into(),
            source,
        })?;
        let mut current = base.clone();
        for (i, part) in ["workspaces", ws.id.as_str(), "graph.sqlite"]
            .iter()
            .enumerate()
        {
            current.push(part);
            match std::fs::symlink_metadata(&current) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(RegistryError::PathEscape {
                        path: "workspace database".into(),
                        root: base.display().to_string(),
                    })
                }
                Ok(meta) if (i < 2 && !meta.is_dir()) || (i == 2 && !meta.is_file()) => {
                    return Err(RegistryError::Invalid {
                        what: "workspace database path",
                        value: "invalid".into(),
                        reason: "unexpected file type".into(),
                    })
                }
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
                Err(source) => {
                    return Err(RegistryError::Io {
                        path: "workspace database".into(),
                        source,
                    })
                }
            }
        }
        Ok(base.join(expected))
    }

    pub fn add_project(&mut self, ws: &str, slug: &str, name: &str) -> RegistryResult<Project> {
        validate_slug("project slug", slug)?;
        non_empty_name(name)?;
        let ws = self.resolve_workspace(ws)?;
        if self.resolve_project(&ws.id, slug).is_ok() {
            return Err(RegistryError::Duplicate {
                what: "project",
                value: slug.into(),
            });
        }
        let id = new_uuid()?;
        self.conn.execute(
            "INSERT INTO project (project_id, workspace_id, slug, name) VALUES (?1,?2,?3,?4)",
            params![id, ws.id, slug, name],
        )?;
        self.record_audit("project.add", &id)?;
        self.resolve_project(&ws.id, &id)
    }

    /// Resolve a project by UUID or alias *within* the given workspace.
    pub fn resolve_project(&self, ws: &str, selector: &str) -> RegistryResult<Project> {
        let ws = self.resolve_workspace(ws)?;
        self.conn
            .query_row(
                &format!(
                    "SELECT {PROJECT_COLS} FROM project WHERE workspace_id=?1 \
                     AND (project_id=?2 OR slug=?2) ORDER BY project_id=?2 DESC LIMIT 1"
                ),
                params![ws.id, selector],
                row_project,
            )
            .optional()?
            .ok_or_else(|| RegistryError::NotFound {
                what: "project",
                selector: selector.into(),
            })
    }

    pub fn list_projects(&self, ws: &str) -> RegistryResult<Vec<Project>> {
        let ws = self.resolve_workspace(ws)?;
        let mut st = self.conn.prepare(&format!(
            "SELECT {PROJECT_COLS} FROM project WHERE workspace_id=?1 ORDER BY slug"
        ))?;
        let rows = st.query_map(params![ws.id], row_project)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn list_projects_bounded(&self, ws: &str) -> RegistryResult<Vec<Project>> {
        let ws = self.resolve_workspace(ws)?;
        let mut st = self.conn.prepare(&format!(
            "SELECT {PROJECT_COLS} FROM project WHERE workspace_id=?1 ORDER BY slug LIMIT 1001"
        ))?;
        let rows = st
            .query_map(params![ws.id], row_project)?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    pub fn rename_project(
        &mut self,
        ws: &str,
        selector: &str,
        new_slug: &str,
    ) -> RegistryResult<Project> {
        validate_slug("project slug", new_slug)?;
        let p = self.resolve_project(ws, selector)?;
        let taken: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM project WHERE workspace_id=?1 AND slug=?2 AND project_id<>?3)",
            params![p.workspace_id, new_slug, p.id],
            |r| r.get(0),
        )?;
        if taken {
            return Err(RegistryError::Duplicate {
                what: "project",
                value: new_slug.into(),
            });
        }
        self.conn.execute(
            "UPDATE project SET slug=?1 WHERE project_id=?2",
            params![new_slug, p.id],
        )?;
        self.resolve_project(&p.workspace_id, &p.id)
    }

    /// Remove an empty project. Destructive: requires `confirm`.
    pub fn remove_project(
        &mut self,
        ws: &str,
        selector: &str,
        confirm: bool,
    ) -> RegistryResult<()> {
        if !confirm {
            return Err(RegistryError::ConfirmationRequired("remove_project"));
        }
        let p = self.resolve_project(ws, selector)?;
        let used: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM source WHERE workspace_id=?1 AND project_id=?2)",
            params![p.workspace_id, p.id],
            |r| r.get(0),
        )?;
        if used {
            return Err(RegistryError::InUse("project"));
        }
        self.conn
            .execute("DELETE FROM project WHERE project_id=?1", params![p.id])?;
        self.record_audit("project.remove", &p.id)?;
        Ok(())
    }

    /// Register a source root. `project = None` registers a shared source.
    /// The root is canonicalised (symlinks resolved) and must be an existing
    /// directory; the same canonical root cannot be registered twice in one
    /// workspace. Nested roots are allowed (see [`Registry::nested_roots`]).
    pub fn add_source(
        &mut self,
        ws: &str,
        project: Option<&str>,
        slug: &str,
        root: &Path,
        kind: SourceKind,
    ) -> RegistryResult<Source> {
        validate_slug("source slug", slug)?;
        let ws = self.resolve_workspace(ws)?;
        let project_id = match project {
            Some(p) => Some(self.resolve_project(&ws.id, p)?.id),
            None => None,
        };
        let canonical = std::fs::canonicalize(root).map_err(|source| RegistryError::Io {
            path: root.display().to_string(),
            source,
        })?;
        if !canonical.is_dir() {
            return Err(RegistryError::Invalid {
                what: "source root",
                value: canonical.display().to_string(),
                reason: "not a directory".into(),
            });
        }
        let root_str = canonical
            .to_str()
            .ok_or_else(|| RegistryError::Invalid {
                what: "source root",
                value: canonical.display().to_string(),
                reason: "path is not valid UTF-8".into(),
            })?
            .to_string();
        if let Some(existing) = self
            .conn
            .query_row(
                "SELECT slug FROM source WHERE workspace_id=?1 AND root_path=?2",
                params![ws.id, root_str],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            return Err(RegistryError::DuplicateRoot {
                root: root_str,
                existing,
            });
        }
        if self.resolve_source(&ws.id, slug).is_ok() {
            return Err(RegistryError::Duplicate {
                what: "source",
                value: slug.into(),
            });
        }
        let id = new_uuid()?;
        self.conn.execute(
            "INSERT INTO source (source_id, workspace_id, project_id, slug, root_path, kind) \
             VALUES (?1,?2,?3,?4,?5,?6)",
            params![id, ws.id, project_id, slug, root_str, kind.as_str()],
        )?;
        self.record_audit("source.add", &id)?;
        self.resolve_source(&ws.id, &id)
    }

    /// Resolve a source by UUID or alias *within* the given workspace.
    pub fn resolve_source(&self, ws: &str, selector: &str) -> RegistryResult<Source> {
        let ws = self.resolve_workspace(ws)?;
        self.conn
            .query_row(
                &format!(
                    "SELECT {SOURCE_COLS} FROM source WHERE workspace_id=?1 \
                     AND (source_id=?2 OR slug=?2) ORDER BY source_id=?2 DESC LIMIT 1"
                ),
                params![ws.id, selector],
                row_source,
            )
            .optional()?
            .ok_or_else(|| RegistryError::NotFound {
                what: "source",
                selector: selector.into(),
            })
    }

    /// With `project = Some(p)`: that project's sources plus shared sources are
    /// *not* merged here — only sources owned by `p`. `None` lists every source
    /// of the workspace (project-owned and shared).
    pub fn list_sources(&self, ws: &str, project: Option<&str>) -> RegistryResult<Vec<Source>> {
        let ws = self.resolve_workspace(ws)?;
        let mut out = Vec::new();
        match project {
            Some(p) => {
                let p = self.resolve_project(&ws.id, p)?;
                let mut st = self.conn.prepare(&format!(
                    "SELECT {SOURCE_COLS} FROM source WHERE workspace_id=?1 AND project_id=?2 ORDER BY slug"
                ))?;
                for r in st.query_map(params![ws.id, p.id], row_source)? {
                    out.push(r?);
                }
            }
            None => {
                let mut st = self.conn.prepare(&format!(
                    "SELECT {SOURCE_COLS} FROM source WHERE workspace_id=?1 ORDER BY slug"
                ))?;
                for r in st.query_map(params![ws.id], row_source)? {
                    out.push(r?);
                }
            }
        }
        Ok(out)
    }

    /// Project scope includes shared sources. Returns one extra row so callers
    /// can fail closed or report truncation without an unbounded allocation.
    pub fn list_sources_bounded(
        &self,
        ws: &str,
        project: Option<&str>,
    ) -> RegistryResult<Vec<Source>> {
        let ws = self.resolve_workspace(ws)?;
        let project = project
            .map(|p| self.resolve_project(&ws.id, p))
            .transpose()?;
        let mut st = self.conn.prepare(&format!("SELECT {SOURCE_COLS} FROM source WHERE workspace_id=?1 AND (?2 IS NULL OR project_id=?2 OR project_id IS NULL) ORDER BY slug LIMIT 1001"))?;
        let rows = st
            .query_map(params![ws.id, project.map(|p| p.id)], row_source)?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    pub fn rename_source(
        &mut self,
        ws: &str,
        selector: &str,
        new_slug: &str,
    ) -> RegistryResult<Source> {
        validate_slug("source slug", new_slug)?;
        let s = self.resolve_source(ws, selector)?;
        let taken: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM source WHERE workspace_id=?1 AND slug=?2 AND source_id<>?3)",
            params![s.workspace_id, new_slug, s.id],
            |r| r.get(0),
        )?;
        if taken {
            return Err(RegistryError::Duplicate {
                what: "source",
                value: new_slug.into(),
            });
        }
        self.conn.execute(
            "UPDATE source SET slug=?1 WHERE source_id=?2",
            params![new_slug, s.id],
        )?;
        self.record_audit("source.rename", &s.id)?;
        self.resolve_source(&s.workspace_id, &s.id)
    }

    pub fn set_source_enabled(
        &mut self,
        ws: &str,
        selector: &str,
        enabled: bool,
    ) -> RegistryResult<Source> {
        let s = self.resolve_source(ws, selector)?;
        self.conn.execute(
            "UPDATE source SET enabled=?1 WHERE source_id=?2",
            params![i64::from(enabled), s.id],
        )?;
        self.record_audit("source.set_enabled", &s.id)?;
        self.resolve_source(&s.workspace_id, &s.id)
    }

    /// Unregister a source (registry metadata only; never touches the files).
    /// Destructive for the index, so it requires `confirm`.
    pub fn unregister_source(
        &mut self,
        ws: &str,
        selector: &str,
        confirm: bool,
    ) -> RegistryResult<()> {
        if !confirm {
            return Err(RegistryError::ConfirmationRequired("unregister_source"));
        }
        let s = self.resolve_source(ws, selector)?;
        if self.has_view_table()? {
            let views: i64 = self.conn.query_row(
                "SELECT COUNT(*) FROM source_view WHERE base_source_id=?1",
                params![s.id],
                |r| r.get(0),
            )?;
            if views > 0 {
                return Err(RegistryError::Invalid {
                    what: "source",
                    value: s.slug,
                    reason: format!("{views} revision view(s) depend on it; remove them first"),
                });
            }
        }
        self.conn
            .execute("DELETE FROM source WHERE source_id=?1", params![s.id])?;
        self.record_audit("source.remove", &s.id)?;
        Ok(())
    }

    fn has_view_table(&self) -> RegistryResult<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='source_view')",
            [],
            |r| r.get(0),
        )?)
    }

    /// T3.03 — append an operations audit event. Targets are identifiers
    /// (ids/slugs/bundle paths), never source content. Failing to record the
    /// event fails the operation: an unauditable mutation must not happen.
    pub fn record_audit(&mut self, action: &str, target: &str) -> RegistryResult<()> {
        self.conn.execute(
            "INSERT INTO audit_event (action, target, outcome) VALUES (?1, ?2, 'ok')",
            params![action, target],
        )?;
        Ok(())
    }

    /// Most recent audit events, newest first.
    pub fn list_audit(&self, limit: usize) -> RegistryResult<Vec<AuditEvent>> {
        let limit = limit.clamp(1, 500);
        let mut stmt = self.conn.prepare(
            "SELECT seq, ts, actor, action, target, outcome
             FROM audit_event ORDER BY seq DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(
                params![i64::try_from(limit).map_err(|_| RegistryError::Invalid {
                    what: "limit",
                    value: limit.to_string(),
                    reason: "exceeds i64".into(),
                })?],
                |r| {
                    Ok(AuditEvent {
                        seq: r.get(0)?,
                        ts: r.get(1)?,
                        actor: r.get(2)?,
                        action: r.get(3)?,
                        target: r.get(4)?,
                        outcome: r.get(5)?,
                    })
                },
            )?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }

    /// Register `root` as a revision view of `base` (T2.03): a Git linked
    /// worktree of the base repository (verified from the filesystem, never by
    /// running Git) or another separate checkout. The view is a distinct source
    /// with its own immutable id, inherits the base's project and kind, and is
    /// excluded from default queries. Views of views are rejected.
    pub fn add_view(
        &mut self,
        ws: &str,
        base: &str,
        slug: &str,
        root: &Path,
        label: &str,
    ) -> RegistryResult<(Source, SourceView)> {
        validate_view_label(label)?;
        let base = self.resolve_source(ws, base)?;
        if self.view_of(&base.id)?.is_some() {
            return Err(RegistryError::Invalid {
                what: "base source",
                value: base.slug,
                reason: "is itself a revision view".into(),
            });
        }
        let canonical = std::fs::canonicalize(root).map_err(|source| RegistryError::Io {
            path: root.display().to_string(),
            source,
        })?;
        let kind = classify_checkout(&base.root_path, &canonical)?;
        self.conn.execute_batch("SAVEPOINT add_view")?;
        let res = (|| {
            let project = match &base.project_id {
                Some(p) => Some(self.resolve_project(&base.workspace_id, p)?.slug),
                None => None,
            };
            let src = self.add_source(
                &base.workspace_id,
                project.as_deref(),
                slug,
                &canonical,
                base.kind,
            )?;
            self.conn.execute(
                "INSERT INTO source_view (source_id, base_source_id, label, kind) VALUES (?1,?2,?3,?4)",
                params![src.id, base.id, label, kind.as_str()],
            )?;
            let v = self
                .view_of(&src.id)?
                .ok_or_else(|| RegistryError::NotFound {
                    what: "view",
                    selector: src.id.clone(),
                })?;
            Ok((src, v))
        })();
        match res {
            Ok(v) => {
                self.conn.execute_batch("RELEASE add_view")?;
                Ok(v)
            }
            Err(e) => {
                self.conn
                    .execute_batch("ROLLBACK TO add_view; RELEASE add_view")?;
                Err(e)
            }
        }
    }

    /// View metadata of a source id, `None` for ordinary sources.
    pub fn view_of(&self, source_id: &str) -> RegistryResult<Option<SourceView>> {
        if !self.has_view_table()? {
            return Ok(None);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT source_id, base_source_id, label, kind FROM source_view WHERE source_id=?1",
                params![source_id],
                row_view,
            )
            .optional()?)
    }

    /// Views of a workspace, optionally only those of one base source.
    pub fn list_views(
        &self,
        ws: &str,
        base: Option<&str>,
    ) -> RegistryResult<Vec<(Source, SourceView)>> {
        let ws = self.resolve_workspace(ws)?;
        let base = base.map(|b| self.resolve_source(&ws.id, b)).transpose()?;
        if !self.has_view_table()? {
            return Ok(Vec::new());
        }
        let mut st = self.conn.prepare(
            "SELECT v.source_id, v.base_source_id, v.label, v.kind FROM source_view v \
             JOIN source s ON s.source_id=v.source_id WHERE s.workspace_id=?1 \
             AND (?2 IS NULL OR v.base_source_id=?2) ORDER BY s.slug LIMIT 1001",
        )?;
        let views: Vec<SourceView> = st
            .query_map(params![ws.id, base.map(|b| b.id)], row_view)?
            .collect::<Result<_, _>>()?;
        views
            .into_iter()
            .map(|v| Ok((self.resolve_source(&ws.id, &v.source_id)?, v)))
            .collect()
    }

    /// Ids of every revision view in the workspace (for default-scope exclusion).
    pub fn view_source_ids(&self, ws: &str) -> RegistryResult<std::collections::HashSet<String>> {
        Ok(self
            .list_views(ws, None)?
            .into_iter()
            .map(|(s, _)| s.id)
            .collect())
    }

    /// Switch a view to another branch/revision label. The caller re-ingests the
    /// view; the incremental pipeline then reconciles adds/changes/deletes.
    pub fn relabel_view(
        &mut self,
        ws: &str,
        view: &str,
        label: &str,
    ) -> RegistryResult<SourceView> {
        validate_view_label(label)?;
        let s = self.resolve_source(ws, view)?;
        let n = self.conn.execute(
            "UPDATE source_view SET label=?2 WHERE source_id=?1",
            params![s.id, label],
        )?;
        if n == 0 {
            return Err(RegistryError::NotFound {
                what: "view",
                selector: view.into(),
            });
        }
        self.view_of(&s.id)?.ok_or_else(|| RegistryError::NotFound {
            what: "view",
            selector: view.into(),
        })
    }

    /// Unregister a revision view (registry metadata only; never touches files).
    /// The caller removes the view's graph contributions. Requires `confirm`.
    pub fn remove_view(&mut self, ws: &str, view: &str, confirm: bool) -> RegistryResult<Source> {
        if !confirm {
            return Err(RegistryError::ConfirmationRequired("remove_view"));
        }
        let s = self.resolve_source(ws, view)?;
        if self.view_of(&s.id)?.is_none() {
            return Err(RegistryError::Invalid {
                what: "source",
                value: s.slug,
                reason: "is not a revision view".into(),
            });
        }
        self.conn
            .execute("DELETE FROM source WHERE source_id=?1", params![s.id])?;
        Ok(s)
    }

    /// Roots of other sources in the same workspace nested inside `selector`
    /// (e.g. submodules): the parent scan must exclude them.
    pub fn nested_roots(&self, ws: &str, selector: &str) -> RegistryResult<Vec<PathBuf>> {
        let parent = self.resolve_source(ws, selector)?;
        let mut out: Vec<PathBuf> = self
            .list_sources(&parent.workspace_id, None)?
            .into_iter()
            .filter(|s| s.id != parent.id && s.root_path.starts_with(&parent.root_path))
            .map(|s| s.root_path)
            .collect();
        out.sort();
        Ok(out)
    }
}

/// Resolve `relative` inside `source`, rejecting `..`, absolute paths and
/// symlinks that leave the registered root. The target need not exist.
pub fn resolve_in_source(source: &Source, relative: &str) -> RegistryResult<PathBuf> {
    use std::path::Component;
    let escape = || RegistryError::PathEscape {
        path: relative.to_string(),
        root: source.root_path.display().to_string(),
    };
    let rel = Path::new(relative);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(escape());
    }
    let joined = source.root_path.join(rel);
    // Canonicalise the deepest existing ancestor so symlinks are resolved even
    // when the final component does not exist yet.
    let mut existing = joined.as_path();
    while !existing.exists() {
        existing = existing.parent().ok_or_else(escape)?;
    }
    let canon = std::fs::canonicalize(existing).map_err(|source| RegistryError::Io {
        path: existing.display().to_string(),
        source,
    })?;
    if !canon.starts_with(&source.root_path) {
        return Err(escape());
    }
    if existing == joined.as_path() {
        Ok(canon)
    } else {
        Ok(joined)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn checked_workspace_path_rejects_symlink_escape() {
        use std::os::unix::fs::symlink;
        let home = tempfile::tempdir().unwrap();
        let foreign = tempfile::tempdir().unwrap();
        let mut registry = super::Registry::open(home.path().join("registry.sqlite")).unwrap();
        let ws = registry.create_workspace("one", "One").unwrap();
        std::fs::create_dir(home.path().join("workspaces")).unwrap();
        symlink(foreign.path(), home.path().join("workspaces").join(&ws.id)).unwrap();
        assert!(registry.workspace_db_path_checked(&ws).is_err());
    }
    #[test]
    fn read_only_registry_does_not_create_or_mutate() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.sqlite");
        assert!(super::Registry::open_read_only(&missing).is_err());
        assert!(!missing.exists());
        let path = dir.path().join("registry.sqlite");
        let mut writer = super::Registry::open(&path).unwrap();
        writer.create_workspace("one", "One").unwrap();
        drop(writer);
        let mut reader = super::Registry::open_read_only(&path).unwrap();
        assert!(reader.conn.is_readonly("main").unwrap());
        assert_eq!(reader.list_workspaces().unwrap().len(), 1);
        assert!(reader.create_workspace("two", "Two").is_err());
        drop(reader);
        let writer = super::Registry::open(&path).unwrap();
        writer
            .conn
            .execute(
                "INSERT INTO schema_version(version) VALUES(?1)",
                [i64::try_from(REGISTRY_MIGRATIONS.len() + 1).unwrap()],
            )
            .unwrap();
        drop(writer);
        assert!(super::Registry::open_read_only(&path).is_err());
    }
    use super::*;
    use std::fs;

    struct Fx {
        _dir: tempfile::TempDir,
        reg: Registry,
        root: PathBuf,
    }

    fn fx() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let reg = Registry::open(root.join("home").join("registry.sqlite")).unwrap();
        Fx {
            _dir: dir,
            reg,
            root,
        }
    }

    fn mkdir(fx: &Fx, rel: &str) -> PathBuf {
        let p = fx.root.join(rel);
        fs::create_dir_all(&p).unwrap();
        p.canonicalize().unwrap()
    }

    #[test]
    fn two_workspaces_are_isolated_and_same_slugs_do_not_collide() {
        let mut f = fx();
        let a = f.reg.create_workspace("health-is", "Health IS").unwrap();
        let b = f.reg.create_workspace("other", "Other").unwrap();
        assert_ne!(a.id, b.id);
        f.reg.add_project("health-is", "rgb", "RGB").unwrap();
        f.reg.add_project("other", "rgb", "RGB too").unwrap(); // same slug, other workspace
        let src = mkdir(&f, "repo");
        f.reg
            .add_source("health-is", Some("rgb"), "backend", &src, SourceKind::Code)
            .unwrap();
        // the other workspace sees nothing of it, and may register the same root.
        assert!(f.reg.list_sources("other", None).unwrap().is_empty());
        f.reg
            .add_source("other", Some("rgb"), "backend", &src, SourceKind::Code)
            .unwrap();
        assert_eq!(f.reg.list_sources("health-is", None).unwrap().len(), 1);
        // a project of workspace A cannot be used from workspace B (fail closed)
        let s = mkdir(&f, "x");
        let err = f
            .reg
            .add_source("other", Some("nope"), "x", &s, SourceKind::Code)
            .unwrap_err();
        assert!(matches!(err, RegistryError::NotFound { .. }), "{err:?}");
        // foreign source selector by id does not resolve across workspaces
        let sa = f.reg.resolve_source("health-is", "backend").unwrap();
        assert!(f.reg.resolve_source("other", &sa.id).is_err());
    }

    #[test]
    fn rename_preserves_ids_and_selectors_accept_uuid_or_alias() {
        let mut f = fx();
        let ws = f.reg.create_workspace("old", "Old").unwrap();
        let renamed = f.reg.rename_workspace("old", "new").unwrap();
        assert_eq!(ws.id, renamed.id);
        assert!(f.reg.resolve_workspace("old").is_err());
        assert_eq!(f.reg.resolve_workspace("new").unwrap().id, ws.id);
        assert_eq!(f.reg.resolve_workspace(&ws.id).unwrap().slug, "new");
        let p = f.reg.add_project("new", "p1", "P").unwrap();
        assert_eq!(f.reg.rename_project("new", "p1", "p2").unwrap().id, p.id);
        let src = mkdir(&f, "r");
        let s = f
            .reg
            .add_source("new", Some("p2"), "s1", &src, SourceKind::Code)
            .unwrap();
        assert_eq!(f.reg.rename_source("new", "s1", "s2").unwrap().id, s.id);
        assert!(f.reg.rename_workspace("new", "Bad Slug!").is_err());
    }

    #[test]
    fn uuid_shaped_aliases_are_rejected_so_they_cannot_shadow_ids() {
        let mut f = fx();
        let w1 = f.reg.create_workspace("w1", "W1").unwrap();
        f.reg.create_workspace("w2", "W2").unwrap();
        // rename must not let an alias impersonate another workspace's id
        assert!(f.reg.rename_workspace("w2", &w1.id).is_err());
        assert_eq!(f.reg.resolve_workspace("w1").unwrap().id, w1.id);
        f.reg.add_project("w1", "p", "P").unwrap();
        let p = f.reg.resolve_project("w1", "p").unwrap();
        assert!(f.reg.add_project("w1", &p.id, "X").is_err());
        let dir = mkdir(&f, "r");
        assert!(f
            .reg
            .add_source("w1", None, &w1.id, &dir, SourceKind::Code)
            .is_err());
    }

    #[test]
    fn ids_are_uuid_v4_and_persist_across_reopen() {
        let mut f = fx();
        let ws = f.reg.create_workspace("w", "W").unwrap();
        let b = ws.id.as_bytes();
        assert_eq!(ws.id.len(), 36);
        assert_eq!((b[8], b[13], b[18], b[23]), (b'-', b'-', b'-', b'-'));
        assert_eq!(b[14], b'4');
        assert!(matches!(b[19], b'8' | b'9' | b'a' | b'b'));
        let path = f.reg.path().to_path_buf();
        drop(f.reg);
        let reg2 = Registry::open(&path).unwrap();
        assert_eq!(reg2.resolve_workspace("w").unwrap().id, ws.id);
        assert!(reg2
            .workspace_db_path(&ws)
            .ends_with(format!("workspaces/{}/graph.sqlite", ws.id)));
    }

    #[test]
    fn external_and_shared_roots_are_registered_with_canonical_paths() {
        let mut f = fx();
        f.reg.create_workspace("w", "W").unwrap();
        f.reg.add_project("w", "rgb", "RGB").unwrap();
        let docs = mkdir(&f, "specs/rgb"); // outside any project repo
        let link = f.root.join("specs-link");
        std::os::unix::fs::symlink(&docs, &link).unwrap();
        let s = f
            .reg
            .add_source("w", None, "specs", &link, SourceKind::Documentation)
            .unwrap();
        assert_eq!(s.project_id, None);
        assert_eq!(s.root_path, docs); // symlink resolved to canonical path
        assert_eq!(f.reg.list_sources("w", Some("rgb")).unwrap().len(), 0);
        assert_eq!(f.reg.list_sources("w", None).unwrap().len(), 1);
    }

    #[test]
    fn duplicate_root_and_bad_inputs_are_rejected() {
        let mut f = fx();
        f.reg.create_workspace("w", "W").unwrap();
        let r = mkdir(&f, "r");
        f.reg
            .add_source("w", None, "a", &r, SourceKind::Code)
            .unwrap();
        assert!(matches!(
            f.reg
                .add_source("w", None, "b", &r, SourceKind::Code)
                .unwrap_err(),
            RegistryError::DuplicateRoot { .. }
        ));
        assert!(matches!(
            f.reg
                .add_source("w", None, "a", &mkdir(&f, "r2"), SourceKind::Code)
                .unwrap_err(),
            RegistryError::Duplicate { .. }
        ));
        let missing = f.root.join("missing");
        assert!(f
            .reg
            .add_source("w", None, "c", &missing, SourceKind::Code)
            .is_err());
        let file = f.root.join("file.txt");
        fs::write(&file, "x").unwrap();
        assert!(f
            .reg
            .add_source("w", None, "d", &file, SourceKind::Code)
            .is_err());
        assert!(f.reg.create_workspace("w", "again").is_err());
        assert!(f.reg.create_workspace("", "x").is_err());
        assert!(f.reg.create_workspace("UPPER", "x").is_err());
        assert!(f.reg.resolve_workspace("does-not-exist").is_err());
    }

    #[test]
    fn nested_roots_are_distinct_sources_and_reported_for_parent_exclusion() {
        let mut f = fx();
        f.reg.create_workspace("w", "W").unwrap();
        let parent = mkdir(&f, "mpdn");
        let sub = mkdir(&f, "mpdn/libs/sub");
        f.reg
            .add_source("w", None, "mpdn", &parent, SourceKind::Code)
            .unwrap();
        f.reg
            .add_source("w", None, "sub", &sub, SourceKind::Code)
            .unwrap();
        assert_eq!(f.reg.nested_roots("w", "mpdn").unwrap(), vec![sub]);
        assert!(f.reg.nested_roots("w", "sub").unwrap().is_empty());
    }

    #[test]
    fn resolve_in_source_blocks_traversal_and_symlink_escape() {
        let mut f = fx();
        f.reg.create_workspace("w", "W").unwrap();
        let root = mkdir(&f, "repo");
        fs::write(root.join("a.txt"), "a").unwrap();
        let outside = mkdir(&f, "secret");
        fs::write(outside.join("s.txt"), "s").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();
        let s = f
            .reg
            .add_source("w", None, "r", &root, SourceKind::Code)
            .unwrap();
        assert_eq!(resolve_in_source(&s, "a.txt").unwrap(), root.join("a.txt"));
        for bad in [
            "../secret/s.txt",
            "/etc/passwd",
            "escape/s.txt",
            "a/../../x",
        ] {
            assert!(
                matches!(
                    resolve_in_source(&s, bad),
                    Err(RegistryError::PathEscape { .. })
                ),
                "{bad} must be rejected"
            );
        }
    }

    #[test]
    fn destructive_ops_need_confirmation_and_respect_dependents() {
        let mut f = fx();
        f.reg.create_workspace("w", "W").unwrap();
        f.reg.add_project("w", "p", "P").unwrap();
        let r = mkdir(&f, "r");
        f.reg
            .add_source("w", Some("p"), "s", &r, SourceKind::Code)
            .unwrap();
        assert!(matches!(
            f.reg.remove_project("w", "p", true),
            Err(RegistryError::InUse(_))
        ));
        assert!(matches!(
            f.reg.unregister_source("w", "s", false),
            Err(RegistryError::ConfirmationRequired(_))
        ));
        assert_eq!(f.reg.list_sources("w", None).unwrap().len(), 1);
        let disabled = f.reg.set_source_enabled("w", "s", false).unwrap();
        assert!(!disabled.enabled);
        f.reg.unregister_source("w", "s", true).unwrap();
        assert!(f.reg.list_sources("w", None).unwrap().is_empty());
        assert!(matches!(
            f.reg.remove_project("w", "p", false),
            Err(RegistryError::ConfirmationRequired(_))
        ));
        f.reg.remove_project("w", "p", true).unwrap();
        assert!(f.reg.list_projects("w").unwrap().is_empty());
    }
}
