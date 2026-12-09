//! Owner-only filesystem helpers for indexed graph state (IP path
//! "cache/index/state"). Newly created directories get mode 0700 and database
//! / lock files 0600; pre-existing directories are never chmodded (they may be
//! user-owned, e.g. a repository root), but a pre-existing *file* we own is
//! tightened. On non-Unix targets these degrade to the plain std calls.

use std::fs::{self, OpenOptions};
use std::io;
use std::path::Path;

/// `create_dir_all` that creates any missing component with mode 0700.
pub(crate) fn create_dir_all_private(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

/// Ensure the file at `path` exists with mode 0600 and drop any group/other
/// access from an existing one. Content is never modified.
pub(crate) fn ensure_private_file(path: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    drop(options.open(path)?);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(())
}
