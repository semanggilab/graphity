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
    let file = std::fs::File::open(canonical).ok()?;
    // Check the opened object as well as the path: a source may be changed
    // between canonicalization and open. If the platform cannot resolve the
    // descriptor, freshness remains unknown rather than reading it.
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let actual = std::fs::canonicalize(format!("/dev/fd/{}", file.as_raw_fd())).ok()?;
        if !actual.starts_with(root) {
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

pub(crate) fn observe(root: &Path) -> Option<SourceRevision> {
    let canonical = root.canonicalize().ok()?;
    if canonical != root {
        return None;
    }
    let root = canonical;
    let git = root.join(".git");
    if !std::fs::symlink_metadata(&git).ok()?.file_type().is_dir() {
        return None;
    }
    let head = read_confined(&root, Path::new(".git/HEAD"), 1024)?;
    let head = head.trim();
    if let Some(reference) = head.strip_prefix("ref: ") {
        if !reference.starts_with("refs/heads/") || reference.len() > 1024 {
            return None;
        }
        let rel = Path::new(reference);
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return None;
        }
        let loose_path = Path::new(".git").join(rel);
        let loose = read_confined(&root, &loose_path, 256);
        let hash = match loose {
            Some(value) => value.trim().to_owned(),
            None => {
                if std::fs::symlink_metadata(root.join(&loose_path)).is_ok() {
                    return None;
                }
                let packed = read_confined(&root, Path::new(".git/packed-refs"), 1024 * 1024)?;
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
