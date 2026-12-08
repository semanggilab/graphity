//! Minimal HTTP/1.1 server plumbing for the Graphity REST API (T3.07).
//!
//! Deliberately dependency-free: the workspace keeps its dependency set small
//! (axum/tokio remain a pending ADR), and the API surface is a small, fixed
//! set of JSON endpoints served loopback-first. One thread per connection with
//! a hard concurrency cap, `Connection: close` semantics (no keep-alive
//! state), strict request-size caps and a stable JSON error envelope.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

/// Maximum accepted header block (request line + headers).
pub const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Maximum accepted request body (`Content-Length`).
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
pub struct Request {
    pub method: String,
    /// Path without the query string.
    pub path: String,
    pub query: Option<String>,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    /// `Authorization: Bearer <token>` token part, if present.
    pub fn bearer_token(&self) -> Option<&str> {
        let value = self.header("authorization")?;
        value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))
            .map(str::trim)
            .filter(|t| !t.is_empty())
    }

    /// Parsed `key=value` pairs from the request query string.
    pub fn query_params(&self) -> Vec<(String, String)> {
        let raw = match &self.query {
            Some(q) if !q.is_empty() => q,
            _ => return Vec::new(),
        };
        raw.split('&')
            .filter_map(|pair| {
                let (k, v) = match pair.split_once('=') {
                    Some((k, v)) => (k, v),
                    None => (pair, ""),
                };
                if k.is_empty() {
                    None
                } else {
                    Some((k.to_string(), v.to_string()))
                }
            })
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

/// Stable JSON error envelope: `{"error":{"code":"...","message":"..."}}`.
pub fn error_response(status: u16, code: &str, message: &str) -> Response {
    let body = serde_json::json!({
        "error": { "code": code, "message": message }
    });
    Response {
        status,
        content_type: "application/json",
        body: body.to_string(),
    }
}

pub fn json_response(status: u16, body: impl serde::Serialize) -> Response {
    Response {
        status,
        content_type: "application/json",
        body: serde_json::to_string(&body).unwrap_or_else(|e| {
            serde_json::json!({"error": {"code": "internal", "message": e.to_string()}}).to_string()
        }),
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

#[derive(Debug)]
pub enum ReadError {
    /// Peer closed before sending anything — close silently.
    Closed,
    /// Malformed request line / headers.
    Malformed(&'static str),
    /// Body larger than [`MAX_BODY_BYTES`].
    PayloadTooLarge,
    /// Header block larger than [`MAX_HEADER_BYTES`].
    HeaderTooLarge,
    /// Socket I/O failure mid-read.
    Io(std::io::Error),
}

/// Read one HTTP/1.1 request. Supports GET / POST with `Content-Length`
/// bodies; `Connection: close` is assumed for the response.
pub fn read_request(stream: &mut TcpStream) -> Result<Request, ReadError> {
    let mut reader = BufReader::new(stream.try_clone().map_err(ReadError::Io)?);
    let mut request_line = String::new();
    match reader.read_line(&mut request_line) {
        Ok(0) => return Err(ReadError::Closed),
        Ok(_) => {}
        Err(e) => return Err(ReadError::Io(e)),
    }
    if request_line.len() > MAX_HEADER_BYTES {
        return Err(ReadError::HeaderTooLarge);
    }
    let mut parts = request_line.split_whitespace();
    let method = parts
        .next()
        .ok_or(ReadError::Malformed("missing method"))?
        .to_string();
    let target = parts
        .next()
        .ok_or(ReadError::Malformed("missing path"))?
        .to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), Some(q.to_string())),
        None => (target, None),
    };

    let mut headers = HashMap::new();
    let mut header_bytes = request_line.len();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).map_err(ReadError::Io)?;
        if n == 0 {
            return Err(ReadError::Closed);
        }
        header_bytes += n;
        if header_bytes > MAX_HEADER_BYTES {
            return Err(ReadError::HeaderTooLarge);
        }
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }

    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if content_length > MAX_BODY_BYTES {
        return Err(ReadError::PayloadTooLarge);
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).map_err(ReadError::Io)?;
    }

    Ok(Request {
        method,
        path,
        query,
        headers,
        body,
    })
}

/// Write one response and flush; the connection is closed by the caller
/// dropping the stream (`Connection: close`).
pub fn write_response(stream: &mut TcpStream, response: &Response) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response.status,
        reason(response.status),
        response.content_type,
        response.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(response.body.as_bytes())?;
    stream.flush()
}
