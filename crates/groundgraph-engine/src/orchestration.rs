//! Lean Engineering / Semanggi integration (T2.06, R18): orchestrator status
//! events, a verification controller and brownfield onboarding plans.
//!
//! Everything here is read-only and poll-based (no daemon, no network). The
//! controller *selects and gates* checks; it never runs tests and never marks a
//! task verified. Agents consume freshness and evidence through CLI/MCP.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::Result;
use groundgraph_store::registry::{Registry, SourceKind};
use rusqlite::{params, Connection, OpenFlags};
use serde::Serialize;

use crate::intelligence::{analyze, IntelReport, IntelRequest, Rules};
use crate::workspace_query::{index_state, state_warnings, InvalidQuery};

// ------------------------------------------------------------ status event

#[derive(Debug, Serialize)]
pub struct SourceStatus {
    pub source_id: String,
    pub slug: String,
    pub enabled: bool,
    pub project_id: Option<String>,
    /// Present for branch/worktree views (T2.03).
    pub view: Option<ViewStatus>,
    pub indexed_files: i64,
    pub stale_files: i64,
    pub latest_snapshot: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ViewStatus {
    pub base_source_id: String,
    pub label: String,
    pub kind: &'static str,
}

#[derive(Debug, Serialize)]
pub struct StatusEvent {
    /// Versioned event name for orchestrators.
    pub event: &'static str,
    pub workspace_id: String,
    pub generation: i64,
    /// `true` when `since_generation` was supplied and differs from `generation`.
    pub changed: Option<bool>,
    /// `unknown` until a file-hash freshness check is requested explicitly.
    pub freshness: &'static str,
    pub stale: bool,
    pub branch_changed: bool,
    pub warnings: Vec<String>,
    pub sources: Vec<SourceStatus>,
}

pub fn status_event(
    registry: &Registry,
    workspace: &str,
    since_generation: Option<i64>,
) -> Result<StatusEvent> {
    let ws = registry.resolve_workspace(workspace)?;
    let path = registry.workspace_db_path_checked(&ws)?;
    let sources = registry.list_sources_bounded(&ws.id, None)?;
    if sources.len() > 1000 {
        return Err(InvalidQuery("too many sources").into());
    }
    let views: BTreeMap<_, _> = registry
        .list_views(&ws.id, None)?
        .into_iter()
        .map(|(s, v)| (s.id, v))
        .collect();
    if !path.is_file() {
        return Ok(StatusEvent {
            event: "graphity.status.v1",
            workspace_id: ws.id,
            generation: 0,
            changed: since_generation.map(|g| g != 0),
            freshness: "unknown",
            stale: false,
            branch_changed: false,
            warnings: vec!["workspace graph does not exist; index a source first".into()],
            sources: sources
                .into_iter()
                .map(|s| SourceStatus {
                    view: views.get(&s.id).map(|v| ViewStatus {
                        base_source_id: v.base_source_id.clone(),
                        label: v.label.clone(),
                        kind: v.kind.as_str(),
                    }),
                    source_id: s.id,
                    slug: s.slug,
                    enabled: s.enabled,
                    project_id: s.project_id,
                    indexed_files: 0,
                    stale_files: 0,
                    latest_snapshot: None,
                })
                .collect(),
        });
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = conn.unchecked_transaction()?;
    let enabled: Vec<_> = sources.iter().filter(|s| s.enabled).cloned().collect();
    let scope = serde_json::to_string(&enabled.iter().map(|s| s.id.as_str()).collect::<Vec<_>>())?;
    let state = index_state(&tx, &scope, &enabled)?;
    let mut out = Vec::new();
    for s in sources {
        let files: i64 = tx.query_row(
            "SELECT COUNT(*) FROM manifest WHERE source_id=?1",
            params![s.id],
            |r| r.get(0),
        )?;
        let stale: i64 = tx.query_row(
            "SELECT COUNT(*) FROM dirty_journal WHERE source_id=?1",
            params![s.id],
            |r| r.get(0),
        )?;
        let snap: Option<String> = tx
            .query_row(
                "SELECT label FROM snapshot WHERE source_id=?1 ORDER BY seq DESC LIMIT 1",
                params![s.id],
                |r| r.get(0),
            )
            .ok();
        out.push(SourceStatus {
            view: views.get(&s.id).map(|v| ViewStatus {
                base_source_id: v.base_source_id.clone(),
                label: v.label.clone(),
                kind: v.kind.as_str(),
            }),
            source_id: s.id,
            slug: s.slug,
            enabled: s.enabled,
            project_id: s.project_id,
            indexed_files: files,
            stale_files: stale,
            latest_snapshot: snap,
        });
    }
    let warnings = state_warnings(&state);
    let (generation, stale, branch_changed) = (state.generation, state.stale, state.branch_stale);
    tx.commit()?;
    Ok(StatusEvent {
        event: "graphity.status.v1",
        workspace_id: ws.id,
        generation,
        changed: since_generation.map(|g| g != generation),
        freshness: "unknown",
        stale,
        branch_changed,
        warnings,
        sources: out,
    })
}

// ------------------------------------------------- verification controller

#[derive(Debug, Clone, Default)]
pub struct VerificationRequest {
    pub workspace: String,
    pub project: Option<String>,
    pub source: Option<String>,
    /// Requirement ids (`R1`, `REQ-12`) the task claims to satisfy.
    pub requirement_ids: Vec<String>,
    pub changed_paths: Vec<String>,
    pub baseline: Option<String>,
    pub rules: Rules,
}

#[derive(Debug, Serialize)]
pub struct VerificationPlan {
    /// Always `not_verified`: the controller never runs tests or verifies tasks.
    pub verification_status: &'static str,
    /// No blockers found: a human/automated verifier may proceed to review.
    pub ready_for_review: bool,
    pub blockers: Vec<String>,
    pub tests_to_run: Vec<String>,
    pub run_full_suite: bool,
    pub requirements: Vec<crate::intelligence::TraceFinding>,
    pub evidence_edge_ids: Vec<String>,
    pub report: IntelReport,
}

fn id_matches(name: &str, id: &str) -> bool {
    let first = name
        .split(|c: char| c.is_whitespace() || c == ':')
        .next()
        .unwrap_or("");
    first.eq_ignore_ascii_case(id)
}

pub fn verification_plan(
    registry: &Registry,
    req: &VerificationRequest,
) -> Result<VerificationPlan> {
    if req.requirement_ids.len() > 100
        || req
            .requirement_ids
            .iter()
            .any(|r| r.is_empty() || r.len() > 64)
    {
        return Err(InvalidQuery("requirement ids must be 1-64 chars, at most 100").into());
    }
    let report = analyze(
        registry,
        &IntelRequest {
            workspace: req.workspace.clone(),
            project: req.project.clone(),
            source: req.source.clone(),
            rules: req.rules.clone(),
            changed_paths: req.changed_paths.clone(),
            drift_baseline: req.baseline.clone(),
        },
    )?;
    let mut blockers = Vec::new();
    let mut requirements = Vec::new();
    for id in &req.requirement_ids {
        let found: Vec<_> = report
            .traceability
            .findings
            .iter()
            .filter(|f| f.name.as_deref().is_some_and(|n| id_matches(n, id)))
            .cloned()
            .collect();
        if found.is_empty() {
            blockers.push(format!("requirement `{id}` was not found in scope"));
        }
        for f in found {
            if f.status != "traced" {
                blockers.push(format!(
                    "requirement `{id}` is {} (missing: {})",
                    f.status,
                    f.missing.join(", ")
                ));
            }
            requirements.push(f);
        }
    }
    if let Some(drift) = &report.drift {
        for d in drift {
            if requirements
                .iter()
                .any(|r| r.requirement_id == d.requirement_id)
            {
                blockers.push(format!("drift on `{}`: {}", d.requirement_id, d.detail));
            }
        }
    }
    if report
        .warnings
        .iter()
        .any(|w| w.contains("stale") || w.contains("changed since indexing"))
    {
        blockers.push(
            "index is stale or the source revision changed; re-ingest before verifying".into(),
        );
    }
    let (tests, full) = match &report.test_selection {
        Some(ts) => (
            ts.candidates
                .iter()
                .map(|c| c.test_node_id.clone())
                .collect(),
            ts.fallback_full_suite,
        ),
        None => (Vec::new(), req.changed_paths.is_empty()),
    };
    if full {
        blockers.push("test coverage of the change is not established; run the full suite".into());
    }
    let mut evidence: Vec<String> = requirements
        .iter()
        .flat_map(|r| r.edge_ids.clone())
        .collect();
    if let Some(ts) = &report.test_selection {
        evidence.extend(ts.candidates.iter().flat_map(|c| c.edge_ids.clone()));
    }
    evidence.sort();
    evidence.dedup();
    evidence.truncate(500);
    Ok(VerificationPlan {
        verification_status: "not_verified",
        ready_for_review: blockers.is_empty(),
        blockers,
        tests_to_run: tests,
        run_full_suite: full,
        requirements,
        evidence_edge_ids: evidence,
        report,
    })
}

// ------------------------------------------------------ brownfield onboarding

const MAX_ENTRIES: usize = 50_000;
const MAX_DEPTH: usize = 8;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "build",
    ".dart_tool",
    ".gradle",
    "dist",
    "__pycache__",
    ".venv",
    "vendor",
];
const CODE_EXT: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "py", "go", "java", "kt", "swift", "c", "h", "cpp", "cs", "rb",
    "php", "dart",
];
const DOC_EXT: &[&str] = &["md", "rst", "txt", "adoc", "pdf", "docx", "pptx", "xlsx"];

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct SuggestedSource {
    pub slug: String,
    pub path: PathBuf,
    pub kind: &'static str,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct OnboardPlan {
    pub root: PathBuf,
    pub is_git_repo: bool,
    /// `.git` is a file: a linked worktree or a submodule checkout.
    pub linked_checkout: bool,
    pub code_files: usize,
    pub doc_files: usize,
    pub languages: BTreeMap<String, usize>,
    pub submodules: Vec<String>,
    pub suggested_sources: Vec<SuggestedSource>,
    pub truncated: bool,
    pub warnings: Vec<String>,
}

fn slugify(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    out = out.trim_matches('-').to_string();
    if out.is_empty() || !out.as_bytes()[0].is_ascii_alphanumeric() {
        out = format!("src-{out}");
    }
    out.truncate(63);
    out.trim_end_matches('-').to_string()
}

fn submodule_paths(root: &Path) -> Vec<String> {
    use std::io::Read;
    let gm = root.join(".gitmodules");
    if !std::fs::symlink_metadata(&gm).is_ok_and(|m| m.file_type().is_file()) {
        return Vec::new();
    }
    let mut text = String::new();
    if std::fs::File::open(&gm)
        .and_then(|f| f.take(64 * 1024 + 1).read_to_string(&mut text))
        .is_err()
        || text.len() > 64 * 1024
    {
        return Vec::new();
    }
    let mut out: Vec<String> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix("path"))
        .filter_map(|l| l.trim_start().strip_prefix('='))
        .map(|p| p.trim().to_string())
        .filter(|p| {
            !p.is_empty()
                && !p.starts_with('/')
                && Path::new(p)
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
        })
        .collect();
    out.sort();
    out.dedup();
    out.truncate(100);
    out
}

/// Inspect an existing repository read-only and propose source registrations.
/// Nothing is written and nothing is indexed; symlinks are never followed.
pub fn onboard_plan(root: &Path, slug: &str) -> Result<OnboardPlan> {
    let root = std::fs::canonicalize(root)?;
    if !root.is_dir() {
        return Err(InvalidQuery("onboarding root must be a directory").into());
    }
    let git = std::fs::symlink_metadata(root.join(".git")).ok();
    let submodules: Vec<String> = submodule_paths(&root)
        .into_iter()
        // symlink_metadata: a submodule path that is a symlink must not be followed
        .filter(|p| std::fs::symlink_metadata(root.join(p)).is_ok_and(|m| m.file_type().is_dir()))
        .collect();
    let mut languages: BTreeMap<String, usize> = BTreeMap::new();
    let (mut code, mut docs, mut entries) = (0usize, 0usize, 0usize);
    let mut truncated = false;
    let mut stack = vec![(root.clone(), 0usize)];
    'walk: while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<_> = rd.flatten().collect();
        children.sort_by_key(std::fs::DirEntry::file_name);
        for ent in children {
            entries += 1;
            if entries > MAX_ENTRIES {
                truncated = true;
                break 'walk;
            }
            let Ok(ft) = ent.file_type() else { continue };
            let name = ent.file_name().to_string_lossy().into_owned();
            let path = ent.path();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                let rel = path
                    .strip_prefix(&root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .into_owned();
                if SKIP_DIRS.contains(&name.as_str()) || submodules.contains(&rel) {
                    continue;
                }
                if depth + 1 > MAX_DEPTH {
                    truncated = true;
                    continue;
                }
                stack.push((path, depth + 1));
            } else if ft.is_file() {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if CODE_EXT.contains(&ext.as_str()) {
                    code += 1;
                    *languages.entry(ext).or_default() += 1;
                } else if DOC_EXT.contains(&ext.as_str()) {
                    docs += 1;
                }
            }
        }
    }
    let kind = if code == 0 {
        SourceKind::Documentation
    } else if docs * 4 < code {
        SourceKind::Code
    } else {
        SourceKind::Mixed
    };
    let mut suggested = vec![SuggestedSource {
        slug: slugify(slug),
        path: root.clone(),
        kind: kind.as_str(),
        reason: format!("{code} code and {docs} document files (submodules excluded)"),
    }];
    for m in &submodules {
        suggested.push(SuggestedSource {
            slug: slugify(&format!("{slug}-{m}")),
            path: root.join(m),
            kind: SourceKind::Mixed.as_str(),
            reason: "git submodule: register as its own source; the parent excludes it".into(),
        });
    }
    let mut warnings = Vec::new();
    if git.is_none() {
        warnings.push("not a Git repository: revision/freshness identity will be unknown".into());
    }
    if git.as_ref().is_some_and(|m| m.is_file()) {
        warnings.push("`.git` is a file (linked worktree or submodule); register worktrees with `source add-view`".into());
    }
    if truncated {
        warnings.push("scan limits reached; counts are partial".into());
    }
    Ok(OnboardPlan {
        root,
        is_git_repo: git.is_some(),
        linked_checkout: git.is_some_and(|m| m.is_file()),
        code_files: code,
        doc_files: docs,
        languages,
        submodules,
        suggested_sources: suggested,
        truncated,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_matches_requires_the_whole_leading_token() {
        assert!(id_matches("R1: login works", "R1"));
        assert!(id_matches("r1 login", "R1"), "case-insensitive");
        assert!(!id_matches("R10: other", "R1"), "R10 must not match R1");
        assert!(!id_matches("", "R1"));
        assert!(
            !id_matches("login R1", "R1"),
            "only the leading token counts"
        );
    }

    #[test]
    fn slugify_produces_registry_safe_names() {
        assert_eq!(slugify("My Repo!"), "my-repo");
        assert_eq!(slugify("---"), "src");
        assert_eq!(slugify(""), "src");
        assert_eq!(slugify("9lives"), "9lives");
        assert_eq!(slugify("é"), "src");
        let long = slugify(&"a-".repeat(100));
        assert!(long.len() <= 63, "length bounded: {}", long.len());
        assert!(!long.ends_with('-') && !long.starts_with('-'));
    }

    #[test]
    fn submodule_paths_keeps_only_safe_relative_sorted_unique_paths() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".gitmodules"),
            "[submodule \"a\"]\n\tpath = docs\n[submodule \"b\"]\n\tpath = a/b\n\
             [submodule \"c\"]\n\tpath = ../evil\n[submodule \"d\"]\n\tpath = /abs\n\
             [submodule \"e\"]\n\tpath = docs\n[submodule \"f\"]\n\tpath =\n",
        )
        .unwrap();
        assert_eq!(submodule_paths(dir.path()), vec!["a/b", "docs"]);
    }

    #[test]
    fn submodule_paths_is_empty_without_a_regular_gitmodules_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(submodule_paths(dir.path()).is_empty(), "no file");

        let big = "x".repeat(70 * 1024);
        std::fs::write(
            dir.path().join(".gitmodules"),
            format!("path = ok\n# {big}\n"),
        )
        .unwrap();
        assert!(
            submodule_paths(dir.path()).is_empty(),
            "oversize is ignored"
        );
    }

    #[cfg(unix)]
    #[test]
    fn submodule_paths_does_not_follow_a_symlinked_gitmodules() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::write(&real, "path = leaked\n").unwrap();
        std::os::unix::fs::symlink(&real, dir.path().join(".gitmodules")).unwrap();
        assert!(submodule_paths(dir.path()).is_empty());
    }
}
