//! Route dispatch for the versioned REST surface (T3.07/T3.08).
//!
//! Everything under `/api/v1` (except `openapi.json`) requires a bearer
//! token, and the token's workspace scopes are checked against the resolved
//! workspace before any handler runs — an out-of-scope workspace is a 403,
//! never a silent empty result.

use std::path::{Path, PathBuf};

use graphity_engine::workspace_query::{query_workspace, QueryRequest};
use graphity_store::registry::Registry;
use graphity_store::Store;

use crate::auth::{token_allows_workspace, AuthError};
use crate::http::{error_response, json_response, Request, Response};
use crate::jobs::JobRegistry;
use crate::openapi::OPENAPI_JSON;

pub struct AppState {
    pub registry_path: PathBuf,
    pub auth: crate::auth::AuthConfig,
    pub rate: Arc<crate::auth::RateLimiter>,
    pub jobs: Arc<JobRegistry>,
}

use std::sync::Arc;

/// Dispatch one request to its handler.
pub fn route(state: &AppState, req: &Request) -> Response {
    // Per-token rate limit on everything under /api/v1 except the OpenAPI
    // document; healthz stays open for liveness probes.
    if req.path.starts_with("/api/v1") && req.path != "/api/v1/openapi.json" {
        if let Ok(token) = state.auth.authenticate(req.bearer_token()) {
            if !state.rate.allow(&token.token) {
                return error_response(
                    429,
                    "too_many_requests",
                    "rate limit exceeded; retry in the next 60-second window",
                );
            }
        }
    }
    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/healthz") => json_response(200, serde_json::json!({"status": "ok"})),
        ("GET", "/api/v1/openapi.json") => Response {
            status: 200,
            content_type: "application/json",
            body: OPENAPI_JSON.to_string(),
        },
        ("GET", "/api/v1/workspaces") => {
            let response = || -> Result<Response, ApiError> {
                let token = state.auth.authenticate(req.bearer_token())?;
                let registry = open_registry(&state.registry_path)?;
                let workspaces = registry
                    .list_workspaces_bounded()
                    .map_err(|e| ApiError::internal(e.to_string().as_str()))?;
                let visible: Vec<_> = workspaces
                    .iter()
                    .filter(|ws| token_allows_workspace(token, &[ws.id.as_str(), ws.slug.as_str()]))
                    .map(|ws| serde_json::json!({"id": ws.id, "slug": ws.slug, "name": ws.name}))
                    .collect();
                Ok(json_response(
                    200,
                    serde_json::json!({ "workspaces": visible }),
                ))
            };
            unwrap_api(response())
        }
        ("GET", path) if path.starts_with("/api/v1/workspaces/") => {
            let rest = &path["/api/v1/workspaces/".len()..];
            let (workspace, tail) = match rest.split_once('/') {
                Some((ws, tail)) => (ws, Some(tail)),
                None => (rest, None),
            };
            match tail {
                Some("projects") => unwrap_api(list_projects(state, req, workspace)),
                Some("query") => unwrap_api(query_handler(state, req, workspace)),
                Some("stats") => unwrap_api(stats_handler(state, req, workspace)),
                Some("build") => unwrap_api(build_handler(state, req, workspace)),
                Some(_) => error_response(404, "not_found", "unknown resource"),
                None => error_response(
                    405,
                    "method_not_allowed",
                    "workspace requires a subresource or POST /query",
                ),
            }
        }
        ("GET", path) if path.starts_with("/api/v1/jobs/") => {
            let job_id = &path["/api/v1/jobs/".len()..];
            unwrap_api(job_handler(state, req, job_id))
        }
        ("POST", path) if path.starts_with("/api/v1/workspaces/") => {
            let rest = &path["/api/v1/workspaces/".len()..];
            match rest.split_once('/') {
                Some((_, "query")) => {
                    unwrap_api(query_handler(state, req, rest.split_once('/').unwrap().0))
                }
                Some((_, "build")) => {
                    unwrap_api(build_handler(state, req, rest.split_once('/').unwrap().0))
                }
                _ => error_response(404, "not_found", "unknown resource"),
            }
        }
        // Known paths with the wrong method → 405, everything else → 404.
        (_, path)
            if path.starts_with("/api/v1/workspaces/")
                || path.starts_with("/api/v1/jobs/")
                || path == "/api/v1/openapi.json"
                || path == "/healthz" =>
        {
            error_response(
                405,
                "method_not_allowed",
                "method not allowed for this resource",
            )
        }
        _ => error_response(404, "not_found", "unknown resource"),
    }
}

fn unwrap_api(result: Result<Response, ApiError>) -> Response {
    match result {
        Ok(response) => response,
        Err(e) => e.into_response(),
    }
}

/// Internal handler error carrying a prepared response.
pub struct ApiError {
    response: Response,
}

impl ApiError {
    pub fn invalid_request(message: &str) -> Self {
        Self::with(400, "invalid_request", message)
    }
    pub fn unauthorized(message: &str) -> Self {
        Self::with(401, "unauthorized", message)
    }
    pub fn forbidden(message: &str) -> Self {
        Self::with(403, "forbidden", message)
    }
    pub fn not_found(message: &str) -> Self {
        Self::with(404, "not_found", message)
    }
    pub fn internal(message: &str) -> Self {
        Self::with(500, "internal", message)
    }
    fn with(status: u16, code: &str, message: &str) -> Self {
        Self {
            response: error_response(status, code, message),
        }
    }
    fn into_response(self) -> Response {
        self.response
    }
}

impl From<AuthError> for ApiError {
    fn from(err: AuthError) -> Self {
        match err {
            AuthError::Forbidden => Self::forbidden(&err.to_string()),
            other => Self::unauthorized(&other.to_string()),
        }
    }
}

fn open_registry(path: &Path) -> Result<Registry, ApiError> {
    Registry::open_read_only(path)
        .map_err(|e| ApiError::internal(format!("registry unavailable: {e}").as_str()))
}

/// Resolve the workspace selector and enforce the token scope. Returns the
/// resolved workspace id and slug (both accepted as token scopes).
fn authorize_workspace<'r>(
    state: &AppState,
    req: &Request,
    registry: &'r Registry,
    selector: &str,
) -> Result<(graphity_store::registry::Workspace, &'r Registry), ApiError> {
    let token = state.auth.authenticate(req.bearer_token())?;
    let ws = registry
        .resolve_workspace(selector)
        .map_err(|_| ApiError::not_found("workspace does not exist"))?;
    if !token_allows_workspace(token, &[ws.id.as_str(), ws.slug.as_str()]) {
        return Err(ApiError::forbidden("token is not scoped to this workspace"));
    }
    Ok((ws, registry))
}

fn list_projects(state: &AppState, req: &Request, workspace: &str) -> Result<Response, ApiError> {
    let registry = open_registry(&state.registry_path)?;
    let (ws, registry) = authorize_workspace(state, req, &registry, workspace)?;
    let projects = registry
        .list_projects_bounded(&ws.id)
        .map_err(|e| ApiError::internal(e.to_string().as_str()))?;
    let list: Vec<_> = projects
        .iter()
        .map(|p| serde_json::json!({"id": p.id, "slug": p.slug, "name": p.name}))
        .collect();
    Ok(json_response(200, serde_json::json!({ "projects": list })))
}

fn query_handler(state: &AppState, req: &Request, workspace: &str) -> Result<Response, ApiError> {
    if req.method != "POST" {
        return Err(ApiError::with(
            405,
            "method_not_allowed",
            "method not allowed for this resource",
        ));
    }
    let payload: serde_json::Value = serde_json::from_slice(&req.body)
        .map_err(|e| ApiError::invalid_request(&format!("malformed JSON body: {e}")))?;
    let query = payload
        .get("query")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::invalid_request("body must contain a non-empty \"query\" string"))?
        .to_string();
    let registry = open_registry(&state.registry_path)?;
    let (ws, registry) = authorize_workspace(state, req, &registry, workspace)?;
    let request = QueryRequest {
        workspace: ws.id.clone(),
        query,
        project: string_field(&payload, "project"),
        source: string_field(&payload, "source"),
        limit: usize::try_from(payload.get("limit").and_then(|v| v.as_u64()).unwrap_or(30))
            .unwrap_or(30),
        max_depth: usize::try_from(
            payload
                .get("max_depth")
                .and_then(|v| v.as_u64())
                .unwrap_or(3),
        )
        .unwrap_or(3),
        cursor: string_field(&payload, "cursor"),
        verify_freshness: payload
            .get("verify_freshness")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
    };
    let response = query_workspace(registry, &request).map_err(|e| {
        // The engine already validates scope, bounds and cursors; its user
        // errors are 400s so clients can tell bad input from server trouble.
        ApiError::invalid_request(&e.to_string())
    })?;
    Ok(json_response(200, response))
}

fn build_handler(state: &AppState, req: &Request, workspace: &str) -> Result<Response, ApiError> {
    if req.method != "POST" {
        return Err(ApiError::with(
            405,
            "method_not_allowed",
            "method not allowed for this resource",
        ));
    }
    let payload: serde_json::Value = serde_json::from_slice(&req.body)
        .map_err(|e| ApiError::invalid_request(&format!("malformed JSON body: {e}")))?;
    let source = payload
        .get("source")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::invalid_request("body must contain a \"source\" selector"))?
        .to_string();
    let docs_only = payload
        .get("docs_only")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    // Idempotency-Key: a running job for the same key returns the same id.
    if let Some(key) = req.header("idempotency-key") {
        if let Some(job_id) = state.jobs.job_for_key(key) {
            return Ok(json_response(
                202,
                serde_json::json!({"job_id": job_id, "state": "running"}),
            ));
        }
    }

    let registry = open_registry(&state.registry_path)?;
    let (ws, registry) = authorize_workspace(state, req, &registry, workspace)?;
    let src = registry
        .resolve_source(&ws.id, &source)
        .map_err(|_| ApiError::not_found("source does not exist in this workspace"))?;

    let job_id = state
        .jobs
        .spawn_index(&src.slug, src.root_path.clone(), docs_only);
    if let Some(key) = req.header("idempotency-key") {
        state.jobs.remember_key(key, &job_id);
    }
    Ok(json_response(
        202,
        serde_json::json!({"job_id": job_id, "state": "running"}),
    ))
}

fn job_handler(state: &AppState, req: &Request, job_id: &str) -> Result<Response, ApiError> {
    let _ = state.auth.authenticate(req.bearer_token())?;
    state
        .jobs
        .status(job_id)
        .map(|status| json_response(200, status))
        .ok_or_else(|| ApiError::not_found("job does not exist"))
}

fn stats_handler(state: &AppState, req: &Request, workspace: &str) -> Result<Response, ApiError> {
    let registry = open_registry(&state.registry_path)?;
    let (ws, registry) = authorize_workspace(state, req, &registry, workspace)?;
    let db_path = registry
        .workspace_db_path_checked(&ws)
        .map_err(|e| ApiError::internal(e.to_string().as_str()))?;
    let store = Store::open_read_only(&db_path)
        .map_err(|e| ApiError::internal(format!("workspace graph unavailable: {e}").as_str()))?;
    let nodes = store
        .list_all_nodes()
        .map_err(|e| ApiError::internal(e.to_string().as_str()))?
        .len();
    let edges = store
        .list_all_edges()
        .map_err(|e| ApiError::internal(e.to_string().as_str()))?
        .len();
    Ok(json_response(
        200,
        serde_json::json!({"workspace": ws.slug, "nodes": nodes, "edges": edges}),
    ))
}

fn string_field(payload: &serde_json::Value, key: &str) -> Option<String> {
    payload
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::to_string)
}
