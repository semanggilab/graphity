//! Config-driven semantic worker for `graphity ingest` (no `--semantic-worker`).
//!
//! Opt-in only: `semantic.enabled: true` in `$GRAPHITY_HOME/config.yaml`
//! (default `~/.graphity`), overridden field-by-field by `./.graphity.yaml`.
//! The config of the *indexed* repository is never read (#187: a target repo
//! must not choose what runs on the host). Without the opt-in nothing changes:
//! ingest stays deterministic and makes zero model calls.
//!
//! The worker is the skill's `.agents/skills/graphity/scripts/semantic-worker.sh`,
//! looked up in the current directory first, then `$HOME`. It runs under the
//! normal worker sandbox with network allowed (it must reach a model) and is
//! declared external; the opt-in is the workspace-policy consent.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use serde::Deserialize;

const WORKER_REL: &str = ".agents/skills/graphity/scripts/semantic-worker.sh";

#[derive(Debug, Default, Deserialize)]
struct FileConfig {
    #[serde(default)]
    semantic: SemanticCfg,
}

#[derive(Debug, Default, Clone, Deserialize)]
struct SemanticCfg {
    enabled: Option<bool>,
    model: Option<String>,
    backend: Option<String>,
    write_roots: Option<Vec<PathBuf>>,
}

impl SemanticCfg {
    /// `self` wins field by field over `base`.
    fn over(self, base: SemanticCfg) -> SemanticCfg {
        SemanticCfg {
            enabled: self.enabled.or(base.enabled),
            model: self.model.or(base.model),
            backend: self.backend.or(base.backend),
            write_roots: self.write_roots.or(base.write_roots),
        }
    }
}

/// How to launch the resolved worker.
#[derive(Debug, PartialEq, Eq)]
pub struct AutoWorker {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Model label for provenance/cache keys (`None`: keep the CLI value).
    pub model: Option<String>,
    pub write_roots: Vec<PathBuf>,
}

fn load(path: &Path) -> Result<SemanticCfg> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(SemanticCfg::default());
    };
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return Err(anyhow!("{} is not a regular config file under 256 KiB", path.display()));
    }
    let text = std::fs::read_to_string(path)?;
    let cfg: FileConfig = serde_norway::from_str(&text)
        .map_err(|e| anyhow!("invalid {}: {e}", path.display()))?;
    Ok(cfg.semantic)
}

/// `Ok(None)` unless the config opts in. `graphity_home`: config dir;
/// `cwd`: project dir; `user_home`: for the global skill lookup; `path_env`
/// is handed to the worker (its environment is otherwise cleared).
pub fn resolve(
    graphity_home: &Path,
    cwd: &Path,
    user_home: Option<&Path>,
    path_env: &str,
) -> Result<Option<AutoWorker>> {
    let cfg = load(&cwd.join(".graphity.yaml"))?.over(load(&graphity_home.join("config.yaml"))?);
    if cfg.enabled != Some(true) {
        return Ok(None);
    }
    let script = [Some(cwd), user_home]
        .into_iter()
        .flatten()
        .map(|d| d.join(WORKER_REL))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            anyhow!(
                "semantic.enabled is true but {WORKER_REL} was not found in the current directory or $HOME; run `graphity install-skill`"
            )
        })?
        .canonicalize()?;
    let mut args = vec![
        format!("PATH={path_env}"),
        format!("HOME={}", user_home.map_or(String::new(), |h| h.display().to_string())),
    ];
    if let Some(m) = &cfg.model {
        args.push(format!("GRAPHITY_SEMANTIC_MODEL={m}"));
    }
    args.push(script.display().to_string());
    args.extend(cfg.backend.clone()); // optional first arg of the script
    Ok(Some(AutoWorker {
        program: PathBuf::from("/usr/bin/env"),
        args,
        model: cfg.model,
        write_roots: cfg.write_roots.unwrap_or_default(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(cfg: &str, worker: bool) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".graphity.yaml"), cfg).unwrap();
        if worker {
            let p = d.path().join(WORKER_REL);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "#!/bin/sh\n").unwrap();
        }
        d
    }

    #[test]
    fn disabled_or_absent_is_none() {
        let h = tempfile::tempdir().unwrap();
        for c in ["{}", "semantic: {enabled: false}", "languages: [rust]"] {
            let cwd = tree(c, true);
            assert!(resolve(h.path(), cwd.path(), None, "/bin").unwrap().is_none(), "{c}");
        }
    }

    #[test]
    fn enabled_resolves_worker_model_backend_and_env() {
        let h = tempfile::tempdir().unwrap();
        let cwd = tree("semantic: {enabled: true, model: m1, backend: claude}", true);
        let w = resolve(h.path(), cwd.path(), Some(cwd.path()), "/bin:/usr/bin").unwrap().unwrap();
        assert_eq!(w.program, PathBuf::from("/usr/bin/env"));
        assert_eq!(w.model.as_deref(), Some("m1"));
        assert!(w.args.contains(&"GRAPHITY_SEMANTIC_MODEL=m1".to_string()));
        assert!(w.args.contains(&"PATH=/bin:/usr/bin".to_string()));
        assert_eq!(w.args.last().unwrap(), "claude");
        assert!(w.args.iter().any(|a| a.ends_with("semantic-worker.sh")));
    }

    #[test]
    fn enabled_without_script_is_an_error_and_malformed_yaml_too() {
        let h = tempfile::tempdir().unwrap();
        let cwd = tree("semantic: {enabled: true}", false);
        assert!(resolve(h.path(), cwd.path(), None, "").is_err());
        let bad = tree("semantic: [", true);
        assert!(resolve(h.path(), bad.path(), None, "").is_err());
    }

    #[test]
    fn cwd_overrides_global_per_field_and_skill_falls_back_to_home() {
        let h = tempfile::tempdir().unwrap();
        std::fs::write(
            h.path().join("config.yaml"),
            "semantic: {enabled: true, model: g}",
        )
        .unwrap();
        let user = tree("{}", true); // worker only under the user home
        let cwd = tree("semantic: {model: local}", false);
        let w = resolve(h.path(), cwd.path(), Some(user.path()), "").unwrap().unwrap();
        assert_eq!(w.model.as_deref(), Some("local"));
    }
}
