//! T3.10.A / V28 — API contract tests: every path documented in the OpenAPI
//! document must be actually served by the dispatcher (never a 500), and
//! documented negative behaviours must hold. This keeps the OpenAPI document
//! from drifting away from `routes.rs`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{ChildStderr, Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use tempfile::TempDir;

struct Fixture {
    _home: TempDir,
    _repo: TempDir,
    port: u16,
}

static FIXTURE: OnceLock<Fixture> = OnceLock::new();

fn fixture() -> &'static Fixture {
    FIXTURE.get_or_init(|| {
        let home = TempDir::new().expect("temp home");
        let repo = TempDir::new().expect("temp repo");
        let home_path = home.path().to_path_buf();
        let repo_path = repo.path().to_path_buf();

        std::fs::write(
            repo_path.join("alpha.md"),
            "# Alpha\n\nAlpha stores invoices and receipts for customers.\n",
        )
        .unwrap();

        let mut registry =
            graphity_store::registry::Registry::open(home_path.join("registry.sqlite"))
                .expect("registry");
        let ws = registry
            .create_workspace("wsdemo", "Demo")
            .expect("workspace");
        let proj = registry
            .add_project(&ws.id, "demo", "Demo")
            .expect("project");
        let src = registry
            .add_source(
                &ws.id,
                Some(&proj.id),
                "srcdemo",
                &repo_path,
                graphity_store::registry::SourceKind::Mixed,
            )
            .expect("source");
        let ws_db = registry.workspace_db_path(&ws);
        let mut store = graphity_store::Store::open(&ws_db).expect("workspace graph db");
        store.migrate().expect("migrations");
        let opts = graphity_engine::ingest::IngestOptions::default();
        graphity_engine::ingest::ingest_structural(&mut store, &src.id, &repo_path, &opts)
            .expect("docs ingest");

        let tokens = home_path.join("api-tokens.json");
        std::fs::write(
            &tokens,
            r#"{"tokens":[{"token":"t-all","workspaces":["*"]}]}"#,
        )
        .unwrap();

        let mut child = Command::new(env!("CARGO_BIN_EXE_graphity-api"))
            .arg("--listen")
            .arg("127.0.0.1:0")
            .arg("--registry")
            .arg(home_path.join("registry.sqlite"))
            .arg("--auth-tokens")
            .arg(&tokens)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("graphity-api binary must start");
        let stderr = child.stderr.take().expect("piped stderr");
        let port = wait_for_port(BufReader::new(stderr));
        std::mem::forget(child);
        Fixture {
            _home: home,
            _repo: repo,
            port,
        }
    })
}

fn wait_for_port(stderr: BufReader<ChildStderr>) -> u16 {
    for line in stderr.lines() {
        let line = line.expect("read server stderr");
        if let Some(rest) = line.strip_prefix("graphity-api listening on ") {
            return rest
                .trim()
                .rsplit(':')
                .next()
                .unwrap()
                .parse()
                .expect("port");
        }
    }
    panic!("server never reported its listening port");
}

fn http(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n");
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    let body_bytes = body.unwrap_or("").as_bytes();
    if !body_bytes.is_empty() {
        request.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body_bytes.len()
        ));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    if !body_bytes.is_empty() {
        stream.write_all(body_bytes).unwrap();
    }
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let status: u16 = response
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    (status, body)
}

/// Extract `paths` keys from the served OpenAPI document.
fn documented_paths(port: u16) -> Vec<String> {
    let (_, body) = http(port, "GET", "/api/v1/openapi.json", None, None);
    let doc: serde_json::Value = serde_json::from_str(&body).expect("openapi must parse");
    doc.get("paths")
        .and_then(|p| p.as_object())
        .map(|map| map.keys().cloned().collect())
        .expect("paths object")
}

/// Fill one `{placeholder}` with a value that exists in the fixture.
fn concrete_path(template: &str) -> String {
    template
        .replace("{workspace}", "wsdemo")
        .replace("{job_id}", "job-unknown")
        .replace("{project}", "demo")
        .replace("{source}", "srcdemo")
}

#[test]
fn every_documented_path_is_served_without_500() {
    let port = fixture().port;
    let paths = documented_paths(port);
    assert!(
        paths.len() >= 6,
        "the OpenAPI document must list the full surface: {paths:?}"
    );
    for template in &paths {
        let concrete = concrete_path(template);
        // GET probes each documented path; POST bodies are minimal. Any 5xx
        // means the document and the dispatcher disagree.
        let (status, body) = http(port, "GET", &concrete, Some("t-all"), None);
        assert_ne!(status, 500, "GET {concrete} hit an internal error: {body}");
        let (status, body) = http(port, "POST", &concrete, Some("t-all"), Some("{}"));
        assert_ne!(status, 500, "POST {concrete} hit an internal error: {body}");
    }
}

#[test]
fn documented_error_behaviour_holds() {
    let port = fixture().port;
    // Health is open; everything under /api/v1 requires a token.
    let (status, body) = http(port, "GET", "/healthz", None, None);
    assert_eq!(status, 200, "{body}");
    let (status, body) = http(port, "GET", "/api/v1/workspaces", None, None);
    assert_eq!(status, 401, "{body}");
    assert!(body.contains("unauthorized"), "{body}");

    // Bad bodies are 400s with the stable envelope.
    let (status, body) = http(
        port,
        "POST",
        "/api/v1/workspaces/wsdemo/query",
        Some("t-all"),
        Some("not json"),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("invalid_request"), "{body}");
}
