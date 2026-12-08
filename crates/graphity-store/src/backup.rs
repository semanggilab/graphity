//! Workspace-scoped SQLite snapshots and restore into a new, private home.
use crate::registry::Registry;
use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    workspace_id: String,
    registry_sha256: String,
    graph_sha256: String,
}

fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)?;
    Ok(())
}
fn private_file(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    Ok(options.open(path)?)
}
fn private_mode(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}
fn regular(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() > 4 * 1024 * 1024 * 1024 {
        bail!("invalid backup file");
    }
    Ok(())
}
fn no_sidecars(path: &Path) -> Result<()> {
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        match fs::symlink_metadata(PathBuf::from(name)) {
            Ok(_) => bail!("backup contains unexpected SQLite sidecar"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}
fn hash(path: &Path) -> Result<String> {
    regular(path)?;
    let mut file = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > 4 * 1024 * 1024 * 1024 {
            bail!("backup file exceeds size limit");
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}
fn integrity(path: &Path) -> Result<()> {
    regular(path)?;
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if check != "ok" {
        bail!("SQLite integrity check failed");
    }
    let violations: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",
        [],
        |r| r.get(0),
    )?;
    if violations {
        bail!("SQLite foreign key check failed");
    }
    Ok(())
}
fn graph_schema(path: &Path) -> Result<()> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let supported = i64::try_from(crate::migrations::MIGRATIONS.len())?;
    let (count, first, version): (i64, i64, i64) = db.query_row(
        "SELECT COUNT(*), COALESCE(MIN(version),0), COALESCE(MAX(version),0) FROM schema_version",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if first != 1 || count != version || !(7..=supported).contains(&version) {
        bail!("unsupported or incomplete graph schema");
    }
    let mut required = vec![
        "nodes",
        "edge_assertions",
        "node_fts",
        "manifest",
        "graph_state",
    ];
    if version >= 10 {
        required.extend(["graph_claim", "claim_review"]);
    }
    if version >= 11 {
        required.push("source_revision");
    }
    if version >= 12 {
        required.extend(["snapshot", "snapshot_blob", "snapshot_entry"]);
    }
    for table in required {
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name=?1 AND type='table')",
            [table],
            |r| r.get(0),
        )?;
        if !exists {
            bail!("incomplete graph schema");
        }
    }
    let states: i64 = db.query_row("SELECT COUNT(*) FROM graph_state WHERE id=1", [], |r| {
        r.get(0)
    })?;
    if states != 1 {
        bail!("invalid graph state");
    }
    Ok(())
}
fn checked_parent(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().context("destination must have a name")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(parent.canonicalize()?.join(name))
}
fn create_private_destination(path: &Path) -> Result<PathBuf> {
    let path = checked_parent(path)?;
    private_dir(&path)?;
    Ok(path)
}
/// Create a new bundle while both the registry and workspace graph are writer-locked.
/// Source files and other workspaces are never copied.
pub fn backup_workspace(registry: &Registry, selector: &str, destination: &Path) -> Result<()> {
    let ws = registry.resolve_workspace(selector)?;
    let graph_path = registry.workspace_db_path_checked(&ws)?;
    if !graph_path.is_file() {
        bail!("workspace graph does not exist");
    }
    let registry_lock =
        Connection::open_with_flags(registry.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    registry_lock.busy_timeout(std::time::Duration::from_secs(5))?;
    registry_lock.execute_batch("BEGIN IMMEDIATE")?;
    let graph_lock = Connection::open_with_flags(&graph_path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    graph_lock.busy_timeout(std::time::Duration::from_secs(5))?;
    graph_lock.execute_batch("BEGIN IMMEDIATE")?;
    // Re-resolve after taking the registry lock so the selected identity cannot change.
    let (locked_id, locked_path): (String, String) = registry_lock.query_row(
        "SELECT workspace_id, db_path FROM workspace WHERE workspace_id=?1",
        [&ws.id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if locked_path != ws.db_path {
        bail!("workspace changed while acquiring backup lock");
    }
    let dest = create_private_destination(destination)?;
    let operation = (|| -> Result<()> {
        let registry_copy = dest.join("registry.sqlite");
        drop(Registry::open(&registry_copy)?);
        let copy = Connection::open(&registry_copy)?;
        copy.execute(
            "ATTACH DATABASE ?1 AS original",
            [registry.path().to_string_lossy().as_ref()],
        )?;
        copy.execute_batch("PRAGMA foreign_keys=ON; BEGIN")?;
        copy.execute(
            "INSERT INTO workspace SELECT * FROM original.workspace WHERE workspace_id=?1",
            [&locked_id],
        )?;
        copy.execute(
            "INSERT INTO project SELECT * FROM original.project WHERE workspace_id=?1",
            [&locked_id],
        )?;
        copy.execute(
            "INSERT INTO source SELECT * FROM original.source WHERE workspace_id=?1",
            [&locked_id],
        )?;
        copy.execute_batch("COMMIT; DETACH DATABASE original; PRAGMA wal_checkpoint(TRUNCATE)")?;
        copy.execute_batch("PRAGMA journal_mode=DELETE")?;
        drop(copy);
        private_mode(&registry_copy)?;
        // A separate read connection performs VACUUM INTO while the writer lock is held.
        let graph_read =
            Connection::open_with_flags(&graph_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let graph_copy = dest.join("graph.sqlite");
        graph_read.execute("VACUUM INTO ?1", [graph_copy.to_string_lossy().as_ref()])?;
        let snapshot = Connection::open(&graph_copy)?;
        snapshot.execute_batch("PRAGMA journal_mode=DELETE")?;
        drop(snapshot);
        private_mode(&graph_copy)?;
        integrity(&registry_copy)?;
        integrity(&graph_copy)?;
        graph_schema(&graph_copy)?;
        let saved_registry = Registry::open_read_only(&registry_copy)?;
        let saved_workspaces = saved_registry.list_workspaces()?;
        if saved_workspaces.len() != 1
            || saved_workspaces[0].id != locked_id
            || saved_workspaces[0].db_path != locked_path
        {
            bail!("registry changed while taking backup");
        }
        drop(saved_registry);
        let manifest = Manifest {
            version: 1,
            workspace_id: locked_id,
            registry_sha256: hash(&registry_copy)?,
            graph_sha256: hash(&graph_copy)?,
        };
        let mut output = private_file(&dest.join("manifest.json"))?;
        output.write_all(&serde_json::to_vec(&manifest)?)?;
        output.sync_all()?;
        // T3.03: the backup event joins the same locked transaction, so a
        // bundle cannot exist without its audit record (and vice versa).
        let audited: bool = registry_lock
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='audit_event')",
                [],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if audited {
            registry_lock.execute(
                "INSERT INTO audit_event (action, target, outcome) VALUES ('backup', ?1, 'ok')",
                [&locked_path],
            )?;
        }
        registry_lock.execute_batch("COMMIT")?;
        Ok(())
    })();
    if operation.is_err() {
        let _ = fs::remove_dir_all(&dest);
    }
    operation
}
/// Restore only into a newly created directory. Never overwrites an existing home.
pub fn restore_workspace_backup(bundle: &Path, destination: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(bundle)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        bail!("invalid backup directory");
    }
    let manifest_path = bundle.join("manifest.json");
    regular(&manifest_path)?;
    if fs::metadata(&manifest_path)?.len() > 4096 {
        bail!("invalid manifest");
    }
    let mut manifest_bytes = Vec::new();
    File::open(manifest_path)?
        .take(4097)
        .read_to_end(&mut manifest_bytes)?;
    if manifest_bytes.len() > 4096 {
        bail!("invalid manifest");
    }
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)?;
    if manifest.version != 1
        || manifest.workspace_id.len() != 36
        || !manifest
            .workspace_id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'-')
    {
        bail!("invalid backup manifest");
    }
    let registry = bundle.join("registry.sqlite");
    let graph = bundle.join("graph.sqlite");
    no_sidecars(&registry)?;
    no_sidecars(&graph)?;
    if hash(&registry)? != manifest.registry_sha256 || hash(&graph)? != manifest.graph_sha256 {
        bail!("backup checksum mismatch");
    }
    integrity(&registry)?;
    integrity(&graph)?;
    graph_schema(&graph)?;
    let source_registry = Registry::open_read_only(&registry)?;
    let workspaces = source_registry.list_workspaces()?;
    if workspaces.len() != 1
        || workspaces[0].id != manifest.workspace_id
        || workspaces[0].db_path != format!("workspaces/{}/graph.sqlite", manifest.workspace_id)
    {
        bail!("invalid workspace metadata");
    }
    drop(source_registry);
    no_sidecars(&registry)?;
    no_sidecars(&graph)?;
    let dest = create_private_destination(destination)?;
    let operation = (|| -> Result<()> {
        let workspace_root = dest.join("workspaces");
        private_dir(&workspace_root)?;
        let workspace_dir = workspace_root.join(&manifest.workspace_id);
        private_dir(&workspace_dir)?;
        for (source, target, expected) in [
            (
                &registry,
                dest.join("registry.sqlite"),
                &manifest.registry_sha256,
            ),
            (
                &graph,
                workspace_dir.join("graph.sqlite"),
                &manifest.graph_sha256,
            ),
        ] {
            let input = File::open(source)?;
            let mut output = private_file(&target)?;
            let copied = std::io::copy(&mut input.take(4 * 1024 * 1024 * 1024 + 1), &mut output)?;
            if copied > 4 * 1024 * 1024 * 1024 {
                bail!("backup file exceeds size limit");
            }
            output.sync_all()?;
            if hash(&target)? != *expected {
                bail!("backup changed during restore");
            }
        }
        Ok(())
    })();
    if operation.is_err() {
        let _ = fs::remove_dir_all(&dest);
    } else {
        // T3.03: the restored home carries its own restore audit record.
        // Legacy bundles (pre-013) have no audit table; the event is skipped
        // rather than failing an otherwise verified restore.
        if let Ok(conn) = Connection::open_with_flags(
            dest.join("registry.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_WRITE,
        ) {
            let audited: bool = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='audit_event')",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(false);
            if audited {
                let _ = conn.execute(
                    "INSERT INTO audit_event (action, target, outcome) VALUES ('restore', ?1, 'ok')",
                    [bundle.display().to_string()],
                );
            }
        }
    }
    operation
}

/// T3.03 retention: keep the `keep` newest backup bundles of one workspace in
/// `backup_root` and remove the older ones. Only directories carrying a valid
/// `manifest.json` for this exact workspace (plus both database files) are
/// ever removed; everything else — sources, foreign bundles, junk — is left
/// untouched. Returns the removed bundle paths (oldest first).
pub fn apply_backup_retention(
    backup_root: &Path,
    workspace_id: &str,
    keep: usize,
) -> Result<Vec<PathBuf>> {
    if keep == 0 {
        bail!("retention must keep at least one backup");
    }
    let mut candidates: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for entry in fs::read_dir(backup_root)? {
        let entry = entry?;
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            continue;
        }
        let manifest_path = path.join("manifest.json");
        let Ok(manifest_bytes) = fs::read(&manifest_path) else {
            continue;
        };
        if manifest_bytes.len() > 4096 {
            continue;
        }
        let Ok(manifest) = serde_json::from_slice::<Manifest>(&manifest_bytes) else {
            continue;
        };
        if manifest.version != 1 || manifest.workspace_id != workspace_id {
            continue;
        }
        // Only complete-looking bundles are retention candidates.
        if !path.join("registry.sqlite").is_file() || !path.join("graph.sqlite").is_file() {
            continue;
        }
        let mtime = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::UNIX_EPOCH);
        candidates.push((mtime, path));
    }
    candidates.sort_by_key(|(mtime, _)| std::cmp::Reverse(*mtime)); // newest first
    let mut removed = Vec::new();
    for (_, path) in candidates.into_iter().skip(keep) {
        fs::remove_dir_all(&path)?;
        removed.push(path);
    }
    Ok(removed)
}
