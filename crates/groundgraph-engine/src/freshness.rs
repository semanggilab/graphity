//! Bounded, opt-in comparison of indexed file hashes with observed source files.
use groundgraph_store::registry::Source;
use rusqlite::Transaction;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use walkdir::WalkDir;

#[derive(Debug, Serialize)]
pub struct Coverage {
    pub state: &'static str,
    pub checked_files: usize,
}
impl Coverage {
    pub fn unknown() -> Self {
        Self {
            state: "unknown",
            checked_files: 0,
        }
    }
}

pub fn verify(tx: &Transaction<'_>, sources: &[Source]) -> anyhow::Result<Coverage> {
    let mut result = Coverage::unknown();
    if sources.is_empty() || sources.len() > 8 {
        return Ok(result);
    }
    let mut total_bytes = 0u64;
    let mut total_entries = 0usize;
    for source in sources {
        let mut stmt = tx.prepare("SELECT relative_path,content_hash FROM manifest WHERE source_id=?1 ORDER BY relative_path LIMIT 1001")?;
        let rows = stmt.query_map([&source.id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut manifest = rows.collect::<Result<BTreeMap<_, _>, _>>()?;
        if manifest.is_empty() || manifest.len() > 1000 {
            return Ok(result);
        }
        let incomplete: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM nodes WHERE source_id=?1 AND kind='file' AND (metadata_json IS NULL OR NOT json_valid(metadata_json) OR COALESCE(json_extract(metadata_json,'$.truncated'),1) != 0))", [&source.id], |r| r.get(0))?;
        let missing: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM manifest m WHERE m.source_id=?1 AND NOT EXISTS(SELECT 1 FROM nodes n WHERE n.source_id=m.source_id AND n.kind='file' AND n.path=m.relative_path))", [&source.id], |r| r.get(0))?;
        if incomplete || missing {
            return Ok(result);
        }
        let Ok(root) = source.root_path.canonicalize() else {
            return Ok(result);
        };
        if root != source.root_path {
            return Ok(result);
        }
        let mut directories = Vec::new();
        let walker = WalkDir::new(&root)
            .follow_links(false)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|e| {
                !(e.file_type().is_dir()
                    && e.file_name()
                        .to_str()
                        .is_some_and(|n| crate::source_scan::SKIP_DIRS.contains(&n)))
            });
        for entry in walker {
            total_entries += 1;
            if total_entries > 10_000 {
                return Ok(result);
            }
            let Ok(entry) = entry else { return Ok(result) };
            let kind = entry.file_type();
            if kind.is_symlink() {
                return Ok(result);
            }
            if kind.is_dir() {
                let Ok(meta) = entry.metadata() else {
                    return Ok(result);
                };
                let Ok(modified) = meta.modified() else {
                    return Ok(result);
                };
                directories.push((entry.path().to_path_buf(), modified));
                continue;
            }
            if !kind.is_file() {
                return Ok(result);
            }
            if entry
                .file_name()
                .to_str()
                .is_some_and(crate::source_scan::sensitive_filename)
            {
                continue;
            }
            let Ok(relative) = entry.path().strip_prefix(&root) else {
                return Ok(result);
            };
            let Some(relative) = relative.to_str() else {
                return Ok(result);
            };
            if crate::structured_extract::detect_format(relative).is_none()
                && !crate::code_extract::supports(relative)
            {
                return Ok(result);
            }
            if result.checked_files >= 1000 {
                return Ok(result);
            }
            let Ok(mut file) = std::fs::File::open(entry.path()) else {
                return Ok(result);
            };
            #[cfg(unix)]
            {
                use std::os::fd::AsRawFd;
                let Ok(actual) = std::fs::canonicalize(format!("/dev/fd/{}", file.as_raw_fd()))
                else {
                    return Ok(result);
                };
                if actual != entry.path() || !actual.starts_with(&root) {
                    return Ok(result);
                }
            }
            #[cfg(not(unix))]
            return Ok(result);
            let Ok(before) = file.metadata() else {
                return Ok(result);
            };
            if !before.is_file() || before.len() > 2 * 1024 * 1024 {
                return Ok(result);
            }
            total_bytes = total_bytes.saturating_add(before.len());
            if total_bytes > 16 * 1024 * 1024 {
                return Ok(result);
            }
            let Ok(before_time) = before.modified() else {
                return Ok(result);
            };
            let mut hasher = Sha256::new();
            let mut buf = [0u8; 8192];
            let mut read_total = 0u64;
            loop {
                let Ok(n) = file.read(&mut buf) else {
                    return Ok(result);
                };
                if n == 0 {
                    break;
                }
                read_total += n as u64;
                if read_total > before.len() {
                    return Ok(result);
                }
                hasher.update(&buf[..n]);
            }
            let Ok(after) = file.metadata() else {
                return Ok(result);
            };
            let Ok(path_meta) = std::fs::symlink_metadata(entry.path()) else {
                return Ok(result);
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                if before.ino() != path_meta.ino() || before.dev() != path_meta.dev() {
                    return Ok(result);
                }
            }
            if path_meta.file_type().is_symlink()
                || before.len() != after.len()
                || read_total != before.len()
                || after.modified().ok() != Some(before_time)
            {
                return Ok(result);
            }
            result.checked_files += 1;
            if manifest.remove(relative).as_deref()
                != Some(format!("{:x}", hasher.finalize()).as_str())
            {
                result.state = "stale";
                return Ok(result);
            }
        }
        if !manifest.is_empty() {
            result.state = "stale";
            return Ok(result);
        }
        for (path, modified) in directories {
            if std::fs::symlink_metadata(path).ok().and_then(|m| {
                if m.is_dir() && !m.file_type().is_symlink() {
                    m.modified().ok()
                } else {
                    None
                }
            }) != Some(modified)
            {
                return Ok(result);
            }
        }
    }
    result.state = "verified";
    Ok(result)
}
