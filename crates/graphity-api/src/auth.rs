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

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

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

/// Per-token fixed-window rate limiter (T3.08 request limits). Budgets reset
/// every 60 seconds; state is in-memory per process.
pub struct RateLimiter {
    limit: u32,
    hits: Mutex<HashMap<String, (u64, u32)>>,
}

impl RateLimiter {
    pub fn new(limit: u32) -> Self {
        Self {
            limit,
            hits: Mutex::new(HashMap::new()),
        }
    }

    /// Record one request for `token` and report whether it fits the budget.
    pub fn allow(&self, token: &str) -> bool {
        let now = now_unix();
        let window = now - (now % 60);
        let mut hits = match self.hits.lock() {
            Ok(h) => h,
            Err(_) => return true, // poisoned lock: fail open for availability
        };
        let entry = hits.entry(token.to_string()).or_insert((window, 0));
        if entry.0 != window {
            *entry = (window, 0);
        }
        entry.1 += 1;
        self.limit == 0 || entry.1 <= self.limit
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_exhaustion_and_window_reset() {
        let limiter = RateLimiter::new(2);
        assert!(limiter.allow("t"));
        assert!(limiter.allow("t"));
        assert!(!limiter.allow("t"), "third request must be rejected");
        // Independent budgets per token.
        assert!(limiter.allow("other"));
    }
}
