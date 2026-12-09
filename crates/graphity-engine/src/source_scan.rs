//! T1.04.A gap closure: a confined source scanner feeding `index_incremental`.
//!
//! * Never follows symlinks (they are reported as skipped), never leaves the
//!   registered root, skips VCS/runtime dirs, enforces per-file and file-count
//!   limits, and only returns files with a supported document or code format.
//! * Reuses the manifest's content hash when `(size, mtime)` match **and** the
//!   mtime is older than the previous scan by a safety margin (racy-timestamp
//!   guard), so unchanged files are not re-read. Git is never invoked and its
//!   state is never touched; this replaces the earlier "git-diff hint" idea.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use graphity_store::{FileStat, ScannedFile, StatHint};
use walkdir::WalkDir;

use crate::structured_extract::{content_hash, detect_format};

pub(crate) const SKIP_DIRS: &[&str] = &[
    ".git",
    ".graphity",
    ".graphity",
    "node_modules",
    "target",
    "build",
    "dist",
    "vendor",
    ".venv",
    "venv",
    "__pycache__",
    ".dart_tool",
    ".next",
    "coverage",
];

pub(crate) fn sensitive_filename(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == ".env"
        || name.starts_with(".env.")
        || matches!(
            name.as_str(),
            "secrets.json" | "credentials.json" | ".npmrc" | ".pypirc" | ".netrc"
        )
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub max_file_bytes: u64,
    /// Larger cap for PDF/Office containers (binary formats are bigger than text).
    pub max_office_bytes: u64,
    /// Cap for image/audio/video files.
    pub max_media_bytes: u64,
    pub max_files: usize,
    /// A stat match is trusted only if `mtime + margin <= previous scan time`.
    pub racy_margin_ns: i64,
    /// Root-relative directories owned by other registered sources (submodules,
    /// nested checkouts, revision views); never scanned by this source.
    pub exclude_dirs: Vec<String>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            max_file_bytes: 2 * 1024 * 1024,
            max_office_bytes: 32 * 1024 * 1024,
            max_media_bytes: 64 * 1024 * 1024,
            max_files: 50_000,
            racy_margin_ns: 2_000_000_000,
            exclude_dirs: Vec::new(),
        }
    }
}

impl ScanOptions {
    /// Byte cap for one file: Office/PDF containers get the larger cap.
    pub fn limit_for(&self, relative_path: &str) -> u64 {
        if crate::office_extract::supports(relative_path) {
            self.max_office_bytes.max(self.max_file_bytes)
        } else if crate::media_extract::supports(relative_path) {
            self.max_media_bytes.max(self.max_file_bytes)
        } else {
            self.max_file_bytes
        }
    }
}

#[derive(Debug, Default)]
pub struct ScanResult {
    pub files: Vec<ScannedFile>,
    /// `(relative path, reason)` for entries that were refused.
    pub skipped: Vec<(String, String)>,
    pub hashed: usize,
    pub reused: usize,
}

fn ns(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_nanos()).ok())
        .unwrap_or(0)
}

pub fn scan_source(
    root: &Path,
    fingerprint: &str,
    hints: &BTreeMap<String, StatHint>,
    opts: &ScanOptions,
) -> std::io::Result<ScanResult> {
    let root = root.canonicalize()?;
    let scanned_at = ns(SystemTime::now());
    let mut out = ScanResult::default();
    let mut pending: Vec<(usize, std::path::PathBuf, u64, FileStat)> = Vec::new();
    let walker = WalkDir::new(&root)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            if !e.file_type().is_dir() {
                return true;
            }
            if e.file_name()
                .to_str()
                .is_some_and(|n| SKIP_DIRS.contains(&n))
            {
                return false;
            }
            e.path().strip_prefix(&root).map_or(true, |rel| {
                !opts
                    .exclude_dirs
                    .iter()
                    .any(|x| std::path::Path::new(x) == rel)
            })
        });
    for entry in walker {
        let Ok(entry) = entry else { continue };
        let Ok(rel) = entry.path().strip_prefix(&root) else {
            continue;
        };
        let ft = entry.file_type();
        if ft.is_dir() {
            continue;
        }
        let rel_str = rel
            .components()
            .map(|c| c.as_os_str().to_str())
            .collect::<Option<Vec<_>>>()
            .map(|v| v.join("/"));
        let Some(rel_str) = rel_str else {
            out.skipped
                .push((rel.to_string_lossy().into_owned(), "non-UTF-8 path".into()));
            continue;
        };
        if ft.is_symlink() {
            out.skipped.push((rel_str, "symlink not followed".into()));
            continue;
        }
        if ft.is_file() && entry.file_name().to_str().is_some_and(sensitive_filename) {
            continue;
        }
        if !ft.is_file()
            || (detect_format(&rel_str).is_none()
                && !crate::code_extract::supports(&rel_str)
                && !crate::office_extract::supports(&rel_str)
                && !crate::media_extract::supports(&rel_str))
        {
            continue;
        }
        if out.files.len() >= opts.max_files {
            out.skipped.push((rel_str, "file limit reached".into()));
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            out.skipped.push((rel_str, "cannot stat".into()));
            continue;
        };
        let limit = opts.limit_for(&rel_str);
        if meta.len() > limit {
            out.skipped.push((rel_str, "file too large".into()));
            continue;
        }
        let mtime = meta.modified().map(ns).unwrap_or(0);
        let trusted = hints.get(&rel_str).filter(|h| {
            h.fingerprint == fingerprint
                && h.stat.size == meta.len()
                && h.stat.mtime_ns == mtime
                && mtime.saturating_add(opts.racy_margin_ns) <= h.stat.scanned_at_ns
        });
        if let Some(h) = trusted {
            out.reused += 1;
            out.files.push(ScannedFile {
                relative_path: rel_str,
                content_hash: h.content_hash.clone(),
                stat: Some(h.stat),
            });
            continue;
        }
        // Hashing is IO + CPU bound: defer it and hash the whole batch in
        // parallel after the (cheap, ordered) walk.
        pending.push((
            out.files.len(),
            entry.path().to_path_buf(),
            limit,
            FileStat {
                size: meta.len(),
                mtime_ns: mtime,
                scanned_at_ns: scanned_at,
            },
        ));
        out.files.push(ScannedFile {
            relative_path: rel_str,
            content_hash: String::new(),
            stat: None,
        });
    }
    {
        use rayon::prelude::*;
        let hashed: Vec<Option<String>> = pending
            .par_iter()
            .map(|(_, path, limit, _)| {
                let mut buf = Vec::new();
                std::fs::File::open(path)
                    .and_then(|f| f.take(limit + 1).read_to_end(&mut buf))
                    .ok()
                    .map(|_| content_hash(&buf))
            })
            .collect();
        let mut unreadable = std::collections::BTreeSet::new();
        for ((idx, _, _, stat), hash) in pending.iter().zip(hashed) {
            match hash {
                Some(h) => {
                    out.hashed += 1;
                    out.files[*idx].content_hash = h;
                    out.files[*idx].stat = Some(*stat);
                }
                None => {
                    unreadable.insert(*idx);
                }
            }
        }
        if !unreadable.is_empty() {
            let mut files = Vec::with_capacity(out.files.len());
            for (i, f) in std::mem::take(&mut out.files).into_iter().enumerate() {
                if unreadable.contains(&i) {
                    out.skipped.push((f.relative_path, "cannot read".into()));
                } else {
                    files.push(f);
                }
            }
            out.files = files;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    fn names(r: &ScanResult) -> Vec<&str> {
        r.files.iter().map(|f| f.relative_path.as_str()).collect()
    }

    #[test]
    fn sensitive_filenames_are_recognised_case_insensitively() {
        for s in [
            ".env",
            ".ENV",
            ".env.local",
            "secrets.json",
            ".npmrc",
            ".netrc",
        ] {
            assert!(sensitive_filename(s), "{s}");
        }
        for s in ["env.md", "environment", "secrets.md", "readme.md"] {
            assert!(!sensitive_filename(s), "{s}");
        }
    }

    #[test]
    fn binary_containers_get_larger_caps_than_text() {
        let o = ScanOptions::default();
        assert_eq!(o.limit_for("a.md"), o.max_file_bytes);
        assert_eq!(o.limit_for("a.pdf"), o.max_office_bytes);
        assert_eq!(o.limit_for("a.png"), o.max_media_bytes);
        let tiny = ScanOptions {
            max_file_bytes: 1 << 40,
            ..ScanOptions::default()
        };
        assert_eq!(tiny.limit_for("a.pdf"), 1 << 40, "never below the text cap");
    }

    #[test]
    fn scan_skips_runtime_dirs_secrets_unsupported_files_and_excluded_roots() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        for rel in [
            "a.md",
            "docs/b.md",
            "node_modules/c.md",
            ".git/d.md",
            ".env",
            "notes.bin",
            "own/e.md",
        ] {
            write(r, rel, "x");
        }
        let opts = ScanOptions {
            exclude_dirs: vec!["own".into()],
            ..ScanOptions::default()
        };
        let res = scan_source(r, "fp", &BTreeMap::new(), &opts).unwrap();
        assert_eq!(names(&res), vec!["a.md", "docs/b.md"]);
        assert_eq!(res.hashed, 2);
        assert_eq!(res.reused, 0);
    }

    #[test]
    fn oversize_files_and_the_file_limit_are_reported_not_silently_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        write(r, "a.md", "x");
        write(r, "b.md", "y");
        write(r, "big.md", &"z".repeat(100));
        let opts = ScanOptions {
            max_file_bytes: 10,
            ..ScanOptions::default()
        };
        let res = scan_source(r, "fp", &BTreeMap::new(), &opts).unwrap();
        assert!(res
            .skipped
            .contains(&("big.md".to_string(), "file too large".to_string())));

        let opts = ScanOptions {
            max_files: 1,
            ..ScanOptions::default()
        };
        let res = scan_source(r, "fp", &BTreeMap::new(), &opts).unwrap();
        assert_eq!(res.files.len(), 1);
        assert!(res
            .skipped
            .iter()
            .any(|(_, why)| why == "file limit reached"));
    }

    #[test]
    fn unchanged_files_reuse_their_hash_only_for_the_same_fingerprint() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), "a.md", "hello");
        let opts = ScanOptions {
            racy_margin_ns: 0,
            ..ScanOptions::default()
        };
        let first = scan_source(dir.path(), "fp", &BTreeMap::new(), &opts).unwrap();
        let f = &first.files[0];
        let mut hints = BTreeMap::new();
        hints.insert(
            f.relative_path.clone(),
            StatHint {
                content_hash: f.content_hash.clone(),
                fingerprint: "fp".into(),
                stat: f.stat.unwrap(),
            },
        );
        let again = scan_source(dir.path(), "fp", &hints, &opts).unwrap();
        assert_eq!((again.reused, again.hashed), (1, 0));
        assert_eq!(again.files[0].content_hash, f.content_hash);

        let other = scan_source(dir.path(), "other-fp", &hints, &opts).unwrap();
        assert_eq!((other.reused, other.hashed), (0, 1), "fingerprint mismatch");
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_reported_and_never_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "secret.md", "outside");
        write(dir.path(), "a.md", "x");
        std::os::unix::fs::symlink(outside.path().join("secret.md"), dir.path().join("link.md"))
            .unwrap();
        let res = scan_source(dir.path(), "fp", &BTreeMap::new(), &ScanOptions::default()).unwrap();
        assert_eq!(names(&res), vec!["a.md"]);
        assert!(res
            .skipped
            .contains(&("link.md".to_string(), "symlink not followed".to_string())));
    }
}
