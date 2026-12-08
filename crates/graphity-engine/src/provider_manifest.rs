//! T3.01.A — public provider manifests and the provider registry (R19).
//!
//! An external provider is any program declared by a versioned manifest file.
//! The manifest is the trust boundary: Graphity only ever executes the exact
//! absolute `program` listed in a *validated* manifest, with the environment
//! cleared, and every declared permission (`external`, `network`, `filesystem`)
//! is enforced or denied by the layers above (`provider_protocol`,
//! `semantic_adapter::Policy`). Unknown manifest fields, unknown capabilities,
//! wrong protocol/manifest versions and relative programs all fail closed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Supported manifest schema version. A manifest written for another schema is
/// rejected, never interpreted loosely.
pub const MANIFEST_VERSION: u32 = 1;
/// Supported wire protocol version (see [`crate::provider_protocol`]).
pub const PROTOCOL_VERSION: u32 = 1;
/// Capabilities Graphity knows how to negotiate. A manifest listing anything
/// else is invalid: an unknown capability cannot be permission-checked.
pub const KNOWN_CAPABILITIES: [&str; 1] = ["semantic-extraction"];
/// The capability required for semantic extraction work.
pub const CAP_SEMANTIC_EXTRACTION: &str = "semantic-extraction";

/// Upper bounds that keep a manifest from claiming unbounded resources.
const MAX_OUTPUT_BYTES_LIMIT: usize = 8 * 1024 * 1024;
const MAX_TIMEOUT_SECS: u64 = 3600;
/// Manifest files are small; anything larger is hostile input.
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;

/// Declared permissions of a provider. Declaration is not authorisation: the
/// host still enforces every one of these through its own layers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderPermissions {
    /// Content may leave the machine. Denied unless the workspace policy
    /// explicitly allows external providers (`Policy::allow_external`).
    pub external: bool,
    /// Provider may open network connections. Recorded and surfaced; the host
    /// never grants ambient network access itself.
    pub network: bool,
    /// Filesystem scope: `none`, `workspace-read` or `workspace-write`.
    pub filesystem: String,
}

impl Default for ProviderPermissions {
    fn default() -> Self {
        Self {
            external: false,
            network: false,
            filesystem: "none".into(),
        }
    }
}

/// A validated provider manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderManifest {
    pub manifest_version: u32,
    /// Stable identifier: lowercase letters, digits and hyphens.
    pub id: String,
    /// Human-readable display name.
    pub name: String,
    /// Provider version (free-form, recorded in provenance).
    pub version: String,
    pub protocol_version: u32,
    /// Absolute path of the provider program. PATH lookup is forbidden.
    pub program: PathBuf,
    /// Fixed arguments passed to the program on every launch.
    #[serde(default)]
    pub args: Vec<String>,
    /// Capabilities the provider declares. Must be known and non-empty.
    pub capabilities: Vec<String>,
    pub permissions: ProviderPermissions,
    /// Model label used in cache keys (defaults to `default`).
    #[serde(default = "default_model")]
    pub model: String,
    /// Host-enforced cap on a single provider reply, in bytes.
    pub max_output_bytes: usize,
    /// Host-enforced default session timeout, in seconds.
    pub timeout_secs: u64,
}

fn default_model() -> String {
    "default".into()
}

/// Everything that can go wrong while loading a manifest, with the offending
/// path and field where applicable so failures are actionable, never silent.
#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("cannot read manifest {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("manifest {path} is not valid JSON: {source}")]
    Parse {
        path: PathBuf,
        source: serde_json::Error,
    },
    #[error("manifest {path} field `{field}`: {reason}")]
    Invalid {
        path: PathBuf,
        field: &'static str,
        reason: String,
    },
    #[error("duplicate provider id `{0}`")]
    DuplicateId(String),
}

fn invalid(path: &Path, field: &'static str, reason: impl Into<String>) -> ManifestError {
    ManifestError::Invalid {
        path: path.to_path_buf(),
        field,
        reason: reason.into(),
    }
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Parse and validate a manifest from raw JSON text.
pub fn parse_manifest(path: &Path, text: &str) -> Result<ProviderManifest, ManifestError> {
    let m: ProviderManifest =
        serde_json::from_str(text).map_err(|source| ManifestError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
    validate_manifest(path, m)
}

/// Load, parse and validate a manifest file.
pub fn load_manifest(path: &Path) -> Result<ProviderManifest, ManifestError> {
    let meta = std::fs::metadata(path).map_err(|source| ManifestError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if meta.len() > MAX_MANIFEST_BYTES {
        return Err(invalid(path, "file", "manifest file exceeds 64 KiB"));
    }
    let text = std::fs::read_to_string(path).map_err(|source| ManifestError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    parse_manifest(path, &text)
}

/// Validate a parsed manifest. Every check fails closed with a field name.
pub fn validate_manifest(
    path: &Path,
    m: ProviderManifest,
) -> Result<ProviderManifest, ManifestError> {
    if m.manifest_version != MANIFEST_VERSION {
        return Err(invalid(
            path,
            "manifest_version",
            format!(
                "unsupported version {} (supported: {MANIFEST_VERSION})",
                m.manifest_version
            ),
        ));
    }
    if m.protocol_version != PROTOCOL_VERSION {
        return Err(invalid(
            path,
            "protocol_version",
            format!(
                "unsupported version {} (supported: {PROTOCOL_VERSION})",
                m.protocol_version
            ),
        ));
    }
    if !is_valid_id(&m.id) {
        return Err(invalid(path, "id", "must be 1-64 chars of [a-z0-9-]"));
    }
    if m.name.trim().is_empty() || m.name.len() > 100 {
        return Err(invalid(path, "name", "must be 1-100 chars"));
    }
    if m.version.trim().is_empty() || m.version.len() > 64 {
        return Err(invalid(path, "version", "must be 1-64 chars"));
    }
    if !m.program.is_absolute() {
        return Err(invalid(
            path,
            "program",
            "must be an absolute path (no PATH lookup)",
        ));
    }
    if m.capabilities.is_empty() {
        return Err(invalid(
            path,
            "capabilities",
            "must declare at least one capability",
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for cap in &m.capabilities {
        if !KNOWN_CAPABILITIES.contains(&cap.as_str()) {
            return Err(invalid(
                path,
                "capabilities",
                format!("unknown capability `{cap}`"),
            ));
        }
        if !seen.insert(cap.as_str()) {
            return Err(invalid(
                path,
                "capabilities",
                format!("duplicate capability `{cap}`"),
            ));
        }
    }
    match m.permissions.filesystem.as_str() {
        "none" | "workspace-read" | "workspace-write" => {}
        other => {
            return Err(invalid(
                path,
                "permissions.filesystem",
                format!("unknown scope `{other}` (allowed: none, workspace-read, workspace-write)"),
            ));
        }
    }
    if m.max_output_bytes == 0 || m.max_output_bytes > MAX_OUTPUT_BYTES_LIMIT {
        return Err(invalid(
            path,
            "max_output_bytes",
            format!("must be 1..={MAX_OUTPUT_BYTES_LIMIT}"),
        ));
    }
    if m.timeout_secs == 0 || m.timeout_secs > MAX_TIMEOUT_SECS {
        return Err(invalid(
            path,
            "timeout_secs",
            format!("must be 1..={MAX_TIMEOUT_SECS}"),
        ));
    }
    Ok(m)
}

/// A manifest together with the file it was loaded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedProvider {
    pub manifest: ProviderManifest,
    pub source: PathBuf,
}

/// The set of providers Graphity may use, keyed by id. Construction validates
/// every manifest; duplicate ids are rejected instead of shadowed.
#[derive(Debug, Clone, Default)]
pub struct ProviderRegistry {
    providers: BTreeMap<String, LoadedProvider>,
}

impl ProviderRegistry {
    /// Build from explicit manifest files (order-independent; ids are keys).
    pub fn from_files<I, P>(paths: I) -> Result<Self, ManifestError>
    where
        I: IntoIterator<Item = P>,
        P: AsRef<Path>,
    {
        let mut providers = BTreeMap::new();
        for path in paths {
            let path = path.as_ref();
            let manifest = load_manifest(path)?;
            if providers.contains_key(&manifest.id) {
                return Err(ManifestError::DuplicateId(manifest.id));
            }
            let id = manifest.id.clone();
            providers.insert(
                id,
                LoadedProvider {
                    manifest,
                    source: path.to_path_buf(),
                },
            );
        }
        Ok(Self { providers })
    }

    /// Scan a directory for `*.json` manifests. Files that fail validation make
    /// the whole scan fail: a half-registered provider is worse than none.
    pub fn scan_dir(dir: &Path) -> Result<Self, ManifestError> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .map_err(|source| ManifestError::Io {
                path: dir.to_path_buf(),
                source,
            })?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "json"))
            .collect();
        paths.sort();
        Self::from_files(paths.iter().map(|p| p.as_path()))
    }

    pub fn get(&self, id: &str) -> Option<&LoadedProvider> {
        self.providers.get(id)
    }

    /// Sorted provider ids (stable output for CLI/MCP listing).
    pub fn ids(&self) -> Vec<&str> {
        self.providers.keys().map(String::as_str).collect()
    }

    pub fn len(&self) -> usize {
        self.providers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_text(program: &str) -> String {
        format!(
            r#"{{"manifest_version":1,"id":"demo","name":"Demo","version":"1.0.0",
                "protocol_version":1,"program":"{program}",
                "capabilities":["semantic-extraction"],
                "permissions":{{"external":false,"network":false,"filesystem":"none"}},
                "max_output_bytes":65536,"timeout_secs":10}}"#
        )
    }

    #[test]
    fn valid_manifest_parses_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("demo.json");
        std::fs::write(&p, manifest_text("/bin/sh")).unwrap();
        let m = load_manifest(&p).unwrap();
        assert_eq!(m.id, "demo");
        assert_eq!(m.model, "default");
        assert!(m.args.is_empty());
        assert_eq!(m.permissions.filesystem, "none");
    }

    #[test]
    fn id_charset_is_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("bad.json");
        let text = manifest_text("/bin/sh").replace("\"id\":\"demo\"", "\"id\":\"Bad ID!\"");
        std::fs::write(&p, text).unwrap();
        let err = load_manifest(&p).unwrap_err();
        assert!(
            matches!(err, ManifestError::Invalid { field: "id", .. }),
            "{err}"
        );
    }

    #[test]
    fn oversized_manifest_files_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big.json");
        std::fs::write(&p, " ".repeat(65 * 1024)).unwrap();
        let err = load_manifest(&p).unwrap_err();
        assert!(err.to_string().contains("64 KiB"), "{err}");
    }

    #[test]
    fn duplicate_capability_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("dup.json");
        let text = manifest_text("/bin/sh").replace(
            "\"capabilities\":[\"semantic-extraction\"]",
            "\"capabilities\":[\"semantic-extraction\",\"semantic-extraction\"]",
        );
        std::fs::write(&p, text).unwrap();
        let err = load_manifest(&p).unwrap_err();
        assert!(
            matches!(
                err,
                ManifestError::Invalid {
                    field: "capabilities",
                    ..
                }
            ),
            "{err}"
        );
    }
}
