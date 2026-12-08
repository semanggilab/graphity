//! Official Rust client for the Graphity REST API (T3.09, R27).
//!
//! One SDK covers the two core operations agents need — **query** the
//! workspace graph and **poll indexing jobs** — with typed errors: every
//! non-2xx API response becomes [`SdkError::Api`] carrying the stable error
//! code and human message from the envelope, so callers can branch on
//! `code == "forbidden"` without string matching.
//!
//! Compatibility policy: the client parses responses with serde and ignores
//! unknown fields, so additive server changes (new response fields) are
//! non-breaking by construction. The HTTP layer is dependency-free
//! HTTP/1.1 over `TcpStream` — plain `http://` only; put a TLS-terminating
//! proxy in front of the server for remote access (see docs/api.md).
//!
//! ```no_run
//! use graphity_sdk::{GraphityClient, QueryParams};
//!
//! # fn main() -> Result<(), graphity_sdk::SdkError> {
//! let client = GraphityClient::connect("127.0.0.1", 8181, "my-token")?;
//! let page = client.query("health-is", QueryParams::new("retry policy"))?;
//! println!("{} hits, freshness {:?}", page.results.len(), page.freshness);
//! # Ok(())
//! # }
//! ```

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use serde::Deserialize;

/// A connected, authenticated client handle.
pub struct GraphityClient {
    host: String,
    port: u16,
    token: String,
    timeout: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum SdkError {
    /// The API answered with the stable error envelope; `status` is the HTTP
    /// status and `code`/`message` come from the envelope.
    #[error("api error {status} {code}: {message}")]
    Api {
        status: u16,
        code: String,
        message: String,
    },
    /// The connection failed or the response was truncated/malformed.
    #[error("connection error: {0}")]
    Connection(String),
    /// A 2xx response body could not be parsed as the expected shape.
    #[error("unexpected response shape: {0}")]
    UnexpectedResponse(String),
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub slug: String,
    pub name: String,
}

#[derive(Debug, Clone, Default)]
pub struct QueryParams {
    pub query: String,
    pub project: Option<String>,
    pub source: Option<String>,
    pub limit: Option<u32>,
    pub max_depth: Option<u32>,
    pub cursor: Option<String>,
    pub verify_freshness: bool,
}

impl QueryParams {
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            ..Self::default()
        }
    }

    fn to_body(&self) -> String {
        // serde_json::json! keeps unknown options explicit and ordered.
        serde_json::json!({
            "query": self.query,
            "project": self.project,
            "source": self.source,
            "limit": self.limit,
            "max_depth": self.max_depth,
            "cursor": self.cursor,
            "verify_freshness": self.verify_freshness,
        })
        .to_string()
    }
}

/// One result page: bounded hits, freshness state and the continuation
/// cursor. Unknown server fields are ignored (additive compatibility).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct QueryPage {
    #[serde(default)]
    pub workspace_id: String,
    #[serde(default)]
    pub generation: u64,
    #[serde(default)]
    pub freshness: String,
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub results: Vec<serde_json::Value>,
    #[serde(default)]
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct JobAccepted {
    pub job_id: String,
    #[serde(default)]
    pub state: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct JobStatus {
    pub job_id: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub started_at_unix: u64,
    #[serde(default)]
    pub finished_at_unix: Option<u64>,
    #[serde(default)]
    pub error: Option<String>,
}

impl JobStatus {
    /// `true` once the job reached a terminal state.
    pub fn settled(&self) -> bool {
        self.state == "succeeded" || self.state == "failed"
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Stats {
    #[serde(default)]
    pub workspace: String,
    #[serde(default)]
    pub nodes: u64,
    #[serde(default)]
    pub edges: u64,
}

impl GraphityClient {
    /// Connect to a Graphity API server. No network I/O happens here beyond
    /// nothing — connection setup is per request — so this cannot fail on an
    /// unreachable server; the first call surfaces connectivity problems.
    pub fn connect(host: &str, port: u16, token: &str) -> Result<Self, SdkError> {
        Ok(Self {
            host: host.to_string(),
            port,
            token: token.to_string(),
            timeout: Duration::from_secs(30),
        })
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// GET /healthz (no auth).
    pub fn health(&self) -> Result<bool, SdkError> {
        let (status, _body) = self.request("GET", "/healthz", None, None)?;
        Ok(status == 200)
    }

    /// GET /api/v1/workspaces — workspaces visible to this token.
    pub fn workspaces(&self) -> Result<Vec<Workspace>, SdkError> {
        let (_, body) = self.request("GET", "/api/v1/workspaces", None, None)?;
        #[derive(Deserialize)]
        struct Out {
            #[serde(default)]
            workspaces: Vec<Workspace>,
        }
        serde_json::from_str::<Out>(&body)
            .map(|out| out.workspaces)
            .map_err(|e| SdkError::UnexpectedResponse(e.to_string()))
    }

    /// POST /api/v1/workspaces/{workspace}/query.
    pub fn query(&self, workspace: &str, params: QueryParams) -> Result<QueryPage, SdkError> {
        let (_, body) = self.request(
            "POST",
            &format!("/api/v1/workspaces/{workspace}/query"),
            Some(params.to_body()),
            None,
        )?;
        serde_json::from_str(&body).map_err(|e| SdkError::UnexpectedResponse(e.to_string()))
    }

    /// POST /api/v1/workspaces/{workspace}/build — start an indexing job.
    /// `idempotency_key` makes retries safe: the same key returns the same
    /// running job.
    pub fn build(
        &self,
        workspace: &str,
        source: &str,
        docs_only: bool,
        idempotency_key: Option<&str>,
    ) -> Result<JobAccepted, SdkError> {
        let body = serde_json::json!({"source": source, "docs_only": docs_only}).to_string();
        let (_, body) = self.request(
            "POST",
            &format!("/api/v1/workspaces/{workspace}/build"),
            Some(body),
            idempotency_key,
        )?;
        serde_json::from_str(&body).map_err(|e| SdkError::UnexpectedResponse(e.to_string()))
    }

    /// GET /api/v1/jobs/{job_id}.
    pub fn job(&self, job_id: &str) -> Result<JobStatus, SdkError> {
        let (_, body) = self.request("GET", &format!("/api/v1/jobs/{job_id}"), None, None)?;
        serde_json::from_str(&body).map_err(|e| SdkError::UnexpectedResponse(e.to_string()))
    }

    /// Poll a job until it settles or the deadline passes. Returns the last
    /// observed status; a timed-out job keeps running server-side.
    pub fn wait_job(&self, job_id: &str, deadline: Duration) -> Result<JobStatus, SdkError> {
        let started = std::time::Instant::now();
        loop {
            let status = self.job(job_id)?;
            if status.settled() {
                return Ok(status);
            }
            if started.elapsed() >= deadline {
                return Ok(status);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    /// GET /api/v1/workspaces/{workspace}/stats.
    pub fn stats(&self, workspace: &str) -> Result<Stats, SdkError> {
        let (_, body) = self.request(
            "GET",
            &format!("/api/v1/workspaces/{workspace}/stats"),
            None,
            None,
        )?;
        serde_json::from_str(&body).map_err(|e| SdkError::UnexpectedResponse(e.to_string()))
    }

    /// One HTTP request/response cycle over a fresh `TcpStream`
    /// (`Connection: close`).
    fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<String>,
        idempotency_key: Option<&str>,
    ) -> Result<(u16, String), SdkError> {
        let mut stream = TcpStream::connect((self.host.as_str(), self.port))
            .map_err(|e| SdkError::Connection(e.to_string()))?;
        stream
            .set_read_timeout(Some(self.timeout))
            .map_err(|e| SdkError::Connection(e.to_string()))?;
        stream
            .set_write_timeout(Some(self.timeout))
            .map_err(|e| SdkError::Connection(e.to_string()))?;

        let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n", self.host, self.port, self.token);
        if let Some(key) = idempotency_key {
            request.push_str(&format!("Idempotency-Key: {key}\r\n"));
        }
        let body_bytes = body.unwrap_or_default();
        if !body_bytes.is_empty() {
            request.push_str("Content-Type: application/json\r\n");
            request.push_str(&format!("Content-Length: {}\r\n", body_bytes.len()));
        }
        request.push_str("\r\n");
        stream
            .write_all(request.as_bytes())
            .map_err(|e| SdkError::Connection(e.to_string()))?;
        if !body_bytes.is_empty() {
            stream
                .write_all(body_bytes.as_bytes())
                .map_err(|e| SdkError::Connection(e.to_string()))?;
        }

        let mut raw = String::new();
        stream
            .read_to_string(&mut raw)
            .map_err(|e| SdkError::Connection(e.to_string()))?;
        let (head, payload) = raw
            .split_once("\r\n\r\n")
            .ok_or_else(|| SdkError::UnexpectedResponse("no header/body separator".into()))?;
        let status: u16 = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .and_then(|code| code.parse().ok())
            .ok_or_else(|| SdkError::UnexpectedResponse("no status line".into()))?;
        if (200..300).contains(&status) {
            return Ok((status, payload.to_string()));
        }
        // Non-2xx: parse the stable envelope into a typed error.
        #[derive(Deserialize)]
        struct Envelope {
            error: EnvelopeError,
        }
        #[derive(Deserialize)]
        struct EnvelopeError {
            code: String,
            message: String,
        }
        match serde_json::from_str::<Envelope>(payload) {
            Ok(env) => Err(SdkError::Api {
                status,
                code: env.error.code,
                message: env.error.message,
            }),
            Err(_) => Err(SdkError::UnexpectedResponse(format!(
                "status {status} with unparseable body"
            ))),
        }
    }
}
