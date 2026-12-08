//! T3.01.A — bridge from a validated provider manifest to the existing
//! [`SemanticProvider`] seam (R19).
//!
//! [`ExternalSemanticProvider`] launches the manifest's program, negotiates the
//! protocol version and capabilities, runs one extract round-trip per call and
//! shuts the provider down cleanly. Permission enforcement stays where it
//! already lives: `is_external()` mirrors the manifest's `external` permission,
//! so `SemanticAdapter` + `Policy` deny external providers unless the workspace
//! policy opts in — identical to every other provider implementation.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crate::provider_manifest::{ProviderManifest, CAP_SEMANTIC_EXTRACTION};
use crate::provider_protocol::{ProtocolError, ProviderSession};
use crate::semantic_adapter::{ProviderError, SemanticProvider};

/// A provider driven through the public manifest + protocol stack.
pub struct ExternalSemanticProvider {
    manifest: ProviderManifest,
    request_counter: AtomicUsize,
}

impl ExternalSemanticProvider {
    pub fn new(manifest: ProviderManifest) -> Self {
        Self {
            manifest,
            request_counter: AtomicUsize::new(1),
        }
    }

    pub fn manifest(&self) -> &ProviderManifest {
        &self.manifest
    }
}

impl SemanticProvider for ExternalSemanticProvider {
    fn id(&self) -> &str {
        &self.manifest.id
    }

    fn model(&self) -> &str {
        &self.manifest.model
    }

    fn is_external(&self) -> bool {
        self.manifest.permissions.external
    }

    fn complete(&self, prompt: &str, timeout: Duration) -> Result<String, ProviderError> {
        let fail = |e: ProtocolError| ProviderError::Failed(e.to_string());
        let mut session =
            ProviderSession::open(&self.manifest, &[CAP_SEMANTIC_EXTRACTION], timeout, &[])
                .map_err(fail)?;
        let id = format!(
            "req-{}",
            self.request_counter.fetch_add(1, Ordering::Relaxed)
        );
        let output = session
            .extract(&id, prompt, self.manifest.max_output_bytes)
            .map_err(fail)?;
        // A result that cannot be followed by a clean shutdown is still a
        // failure: the provider answered but the lifecycle contract is broken.
        session.shutdown().map_err(fail)?;
        Ok(output)
    }
}

/// Keep the error type visible to callers mapping on protocol failure kinds.
pub type ProviderProtocolError = ProtocolError;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider_manifest::parse_manifest;
    use std::path::Path;

    fn manifest(external: bool) -> ProviderManifest {
        let text = format!(
            r#"{{"manifest_version":1,"id":"unit-sample","name":"Unit sample","version":"1.0.0","protocol_version":1,"program":"/bin/sh","args":[],"capabilities":["semantic-extraction"],"permissions":{{"external":{external},"network":false,"filesystem":"none"}},"model":"unit-model","max_output_bytes":1024,"timeout_secs":5}}"#
        );
        parse_manifest(Path::new("unit.json"), &text).expect("valid manifest")
    }

    #[test]
    fn identity_and_model_come_from_the_manifest() {
        let provider = ExternalSemanticProvider::new(manifest(false));
        assert_eq!(provider.id(), "unit-sample");
        assert_eq!(provider.model(), "unit-model");
        assert_eq!(provider.manifest().version, "1.0.0");
    }

    #[test]
    fn is_external_mirrors_the_external_permission() {
        assert!(ExternalSemanticProvider::new(manifest(true)).is_external());
        assert!(!ExternalSemanticProvider::new(manifest(false)).is_external());
    }
}
