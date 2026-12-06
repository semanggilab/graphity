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

use groundgraph_store::{FileStat, ScannedFile, StatHint};
use walkdir::WalkDir;

use crate::structured_extract::{content_hash, detect_format};

pub(crate) const SKIP_DIRS: &[&str] = &[
    ".git",
    ".graphity",
    ".groundgraph",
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
        let mut buf = Vec::new();
        let read =
            std::fs::File::open(entry.path()).and_then(|f| f.take(limit + 1).read_to_end(&mut buf));
        if read.is_err() {
            out.skipped.push((rel_str, "cannot read".into()));
            continue;
        }
        out.hashed += 1;
        out.files.push(ScannedFile {
            relative_path: rel_str,
            content_hash: content_hash(&buf),
            stat: Some(FileStat {
                size: meta.len(),
                mtime_ns: mtime,
                scanned_at_ns: scanned_at,
            }),
        });
    }
    Ok(out)
}
