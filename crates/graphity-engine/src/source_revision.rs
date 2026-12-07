//! Bounded, read-only Git identity observation for ordinary repositories.
//! Unsupported layouts (including external gitdir files) remain unknown.
use std::io::Read;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SourceRevision {
    pub(crate) head: String,
    branch: Option<String>,
}

fn read_confined(root: &Path, relative: &Path, max: u64) -> Option<String> {
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        current.push(name);
        if std::fs::symlink_metadata(&current)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
    }
    let canonical = current.canonicalize().ok()?;
    if !canonical.starts_with(root) {
        return None;
    }
    let file = std::fs::File::open(&canonical).ok()?;
    // Check the opened object as well as the path: a source may be changed
    // between canonicalization and open. If the platform cannot resolve the
    // descriptor, freshness remains unknown rather than reading it.
    // Linux resolves /dev/fd/N to the real path; macOS (fdescfs) does not, so
    // there the opened file's device/inode must match the confined path's.
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let actual = std::fs::canonicalize(format!("/dev/fd/{}", file.as_raw_fd())).ok()?;
        if !actual.starts_with(root) {
            return None;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata().ok()?;
        let on_path = std::fs::symlink_metadata(&canonical).ok()?;
        if on_path.file_type().is_symlink()
            || opened.ino() != on_path.ino()
            || opened.dev() != on_path.dev()
        {
            return None;
        }
    }
    #[cfg(not(unix))]
    return None;
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes).ok()?;
    if u64::try_from(bytes.len()).ok()? > max {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn valid_hash(hash: &str) -> bool {
    matches!(hash.len(), 40 | 64) && hash.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Resolve a HEAD file's text to a revision; refs are read (confined) from
/// `refs_root`, the repository's common git directory.
fn revision_from(head: &str, refs_root: &Path) -> Option<SourceRevision> {
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref: ") {
        if !reference.starts_with("refs/heads/") || reference.len() > 1024 {
            return None;
        }
        let rel = Path::new(reference);
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        let hash = match read_confined(refs_root, rel, 256) {
            Some(value) => value.trim().to_owned(),
            None => {
                if std::fs::symlink_metadata(refs_root.join(rel)).is_ok() {
                    return None;
                }
                let packed = read_confined(refs_root, Path::new("packed-refs"), 1024 * 1024)?;
                packed
                    .lines()
                    .filter_map(|line| line.split_once(' '))
                    .find_map(|(hash, name)| (name == reference).then(|| hash.to_owned()))?
            }
        };
        if !valid_hash(&hash) {
            return None;
        }
        Some(SourceRevision {
            head: hash.to_ascii_lowercase(),
            branch: Some(reference.to_owned()),
        })
    } else if valid_hash(head) {
        Some(SourceRevision {
            head: head.to_ascii_lowercase(),
            branch: None,
        })
    } else {
        None
    }
}

/// A linked worktree: `.git` is a file `gitdir: <common>/.git/worktrees/<name>`
/// whose admin directory links back to `<root>/.git`. Anything else is unknown.
fn observe_linked_worktree(root: &Path, git_file: &Path) -> Option<SourceRevision> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(git_file)
        .ok()?
        .take(4097)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() > 4096 {
        return None;
    }
    let target = text.lines().next()?.strip_prefix("gitdir: ")?.trim();
    let admin = root.join(target).canonicalize().ok()?;
    let worktrees = admin.parent()?;
    if worktrees.file_name()? != "worktrees" {
        return None;
    }
    let common = worktrees.parent()?.to_path_buf();
    if !std::fs::symlink_metadata(&common)
        .ok()?
        .file_type()
        .is_dir()
    {
        return None;
    }
    let back = std::fs::read_to_string(admin.join("gitdir")).ok()?;
    if back.len() > 4096 || Path::new(back.trim()).canonicalize().ok()? != root.join(".git") {
        return None;
    }
    let head = read_confined(&admin, Path::new("HEAD"), 1024)?;
    revision_from(&head, &common.canonicalize().ok()?)
}

pub(crate) fn observe(root: &Path) -> Option<SourceRevision> {
    let canonical = root.canonicalize().ok()?;
    if canonical != root {
        return None;
    }
    let root = canonical;
    let git = root.join(".git");
    let meta = std::fs::symlink_metadata(&git).ok()?;
    if meta.file_type().is_file() {
        return observe_linked_worktree(&root, &git);
    }
    if !meta.file_type().is_dir() {
        return None;
    }
    let git_dir = git.canonicalize().ok()?;
    let head = read_confined(&git_dir, Path::new("HEAD"), 1024)?;
    revision_from(&head, &git_dir)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn ignores_git_head_symlinks_that_escape_the_registered_root() {
        let source = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(source.path().join(".git")).unwrap();
        std::fs::write(outside.path().join("secret"), "a".repeat(40)).unwrap();
        symlink(
            outside.path().join("secret"),
            source.path().join(".git/HEAD"),
        )
        .unwrap();
        assert!(observe(source.path()).is_none());
    }
}
