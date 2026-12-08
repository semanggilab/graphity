//! Bearer-token auth for the REST API (T3.08).
//!
//! Tokens are loaded from a JSON file at startup:
//!
//! ```json
//! {"tokens":[{"token":"secret","workspaces":["*"]}]}
//! ```
//!
//! `workspaces` lists workspace ids/slugs the token may touch; `["*"]` is a
//! wildcard. A token that is absent or does not cover the requested workspace
//! fails closed with a stable error envelope. Tokens are compared with a
//! constant-time-ish two-phase check (length then content) to avoid leaking
//! prefix matches through timing.

use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct AuthConfig {
    tokens: Vec<ApiToken>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiToken {
    pub token: String,
    /// Workspace ids or slugs the token may access; `["*"]` = all.
    pub workspaces: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// No `Authorization: Bearer` header (401).
    #[error("missing bearer token")]
    MissingToken,
    /// Token not in the configured set (401).
    #[error("unknown bearer token")]
    UnknownToken,
    /// Token known but the workspace is out of scope (403).
    #[error("token is not scoped to this workspace")]
    Forbidden,
    /// The token file itself could not be loaded (server refuses to start).
    #[error("{0}")]
    Config(String),
}

impl AuthConfig {
    /// Load and validate the token file. Fails closed: an empty or malformed
    /// file is an error, not an "allow everyone".
    pub fn load(path: &Path) -> Result<Self, AuthError> {
        let raw = std::fs::read_to_string(path).map_err(|e| {
            AuthError::Config(format!("cannot read token file {}: {e}", path.display()))
        })?;
        #[derive(Deserialize)]
        struct File {
            tokens: Vec<ApiToken>,
        }
        let file: File = serde_json::from_str(&raw)
            .map_err(|e| AuthError::Config(format!("malformed token file: {e}")))?;
        if file.tokens.is_empty() {
            return Err(AuthError::Config(
                "token file defines no tokens; refusing to start".into(),
            ));
        }
        for token in &file.tokens {
            if token.token.is_empty() {
                return Err(AuthError::Config(
                    "token file contains an empty token".into(),
                ));
            }
        }
        Ok(Self {
            tokens: file.tokens,
        })
    }

    fn lookup(&self, header: Option<&str>) -> Result<&ApiToken, AuthError> {
        let presented = header.ok_or(AuthError::MissingToken)?;
        let mut candidates = self
            .tokens
            .iter()
            .filter(|t| t.token.len() == presented.len())
            .filter(|t| {
                // Length pre-filter keeps this cheap; the full comparison is
                // still constant-time per candidate pair.
                t.token
                    .bytes()
                    .zip(presented.bytes())
                    .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                    == 0
            });
        candidates.next_back().ok_or(AuthError::UnknownToken)
    }

    /// Authenticate the request; returns the matched token's scopes.
    pub fn authenticate(&self, header: Option<&str>) -> Result<&ApiToken, AuthError> {
        self.lookup(header)
    }
}

/// Scope check: does the authenticated token cover this workspace (by id or
/// slug)? `["*"]` covers everything.
pub fn token_allows_workspace(token: &ApiToken, candidates: &[&str]) -> bool {
    token.workspaces.iter().any(|scope| {
        scope == "*"
            || candidates
                .iter()
                .any(|cand| cand.eq_ignore_ascii_case(scope))
    })
}
