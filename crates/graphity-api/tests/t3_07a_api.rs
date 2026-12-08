//! T3.07.A / V25 — the versioned REST API serves query and job semantics
//! from the same core as the CLI: a real workspace fixture is ingested via
//! the `graphity` binary, the `graphity-api` server is started against the
//! resulting registry, and the HTTP surface is exercised over raw sockets
//! (the API is deliberately dependency-free, so the test client is too).
//!
//! Also covers the T3.08 auth surface on the API side: missing/unknown token
//! (401) and an out-of-scope workspace token (403).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

struct Fixture {
    _home: tempfile::TempDir,
    _repo: tempfile::TempDir,
    port: u16,
}

static FIXTURE: OnceLock<Fixture> = OnceLock::new();

fn fixture() -> &'static Fixture {
    FIXTURE.get_or_init(|| {
        let home = tempfile::TempDir::new().expect("temp home");
        let repo = tempfile::TempDir::new().expect("temp repo");
        let home_path = home.path().to_path_buf();
        let repo_path = repo.path().to_path_buf();

        std::fs::write(
            repo_path.join("alpha.md"),
            "# Alpha\n\nAlpha stores invoices and receipts for customers.\n",
        )
        .unwrap();
        std::fs::write(
            repo_path.join("beta.md"),
            "# Beta\n\nBeta handles refunds and credit notes.\n",
        )
        .unwrap();

        // The indexing core requires the Graphity workspace marker; `init`
        // creates `.groundgraph.yaml`, `.groundgraph/graph.db` and friends.
        graphity_engine::init_repository(graphity_engine::InitOptions::new(repo_path.clone()))
            .expect("init fixture repo");

        // Build the workspace registry + graph through the same store/engine
        // APIs the CLI drives — no subprocess needed.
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
            r#"{"tokens":[
                {"token":"t-all","workspaces":["*"]},
                {"token":"t-other","workspaces":["nosuch-ws"]}
            ]}"#,
        )
        .unwrap();

        // Start the API server against the fixture registry; discover the
        // bound port from its stdout ("graphity-api listening on ADDR").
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
        // Leak the child: the server must stay up for the whole test process.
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
            let addr = rest.trim();
            let port = addr.rsplit(':').next().unwrap().parse::<u16>();
            match port {
                Ok(p) => return p,
                Err(e) => panic!("cannot parse listen address {addr}: {e}"),
            }
        }
    }
    panic!("server never reported its listening port");
}

use std::process::ChildStderr;

fn http(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> (u16, String) {
    http_with_key(port, method, path, token, body, None)
}

fn http_with_key(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
    idempotency_key: Option<&str>,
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
    if let Some(key) = idempotency_key {
        request.push_str(&format!("Idempotency-Key: {key}\r\n"));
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
    // The error envelope is what the assertions care about; return the whole
    // body after the blank line.
    let body = response
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_default();
    (status, body)
}

fn port() -> u16 {
    fixture().port
}

// ---------------------------------------------------------------------------
// liveness + discovery (no auth)
// ---------------------------------------------------------------------------

#[test]
fn healthz_and_openapi_need_no_auth() {
    let (status, body) = http(port(), "GET", "/healthz", None, None);
    assert_eq!(status, 200);
    assert!(body.contains("\"ok\""), "{body}");

    let (status, body) = http(port(), "GET", "/api/v1/openapi.json", None, None);
    assert_eq!(status, 200);
    assert!(body.contains("/api/v1/workspaces"), "{body}");
    assert!(body.contains("openapi"), "{body}");
}

// ---------------------------------------------------------------------------
// auth failures fail closed (T3.08 surface on the API)
// ---------------------------------------------------------------------------

#[test]
fn query_without_or_with_unknown_token_is_unauthorized() {
    let (status, body) = http(
        port(),
        "POST",
        "/api/v1/workspaces/wsdemo/query",
        None,
        Some(r#"{"query":"invoices"}"#),
    );
    assert_eq!(status, 401, "{body}");
    assert!(body.contains("unauthorized"), "{body}");

    let (status, body) = http(
        port(),
        "POST",
        "/api/v1/workspaces/wsdemo/query",
        Some("t-unknown"),
        Some(r#"{"query":"invoices"}"#),
    );
    assert_eq!(status, 401, "{body}");
    assert!(body.contains("unauthorized"), "{body}");
}

#[test]
fn token_scoped_to_another_workspace_is_forbidden() {
    let (status, body) = http(
        port(),
        "POST",
        "/api/v1/workspaces/wsdemo/query",
        Some("t-other"),
        Some(r#"{"query":"invoices"}"#),
    );
    assert_eq!(status, 403, "{body}");
    assert!(body.contains("forbidden"), "{body}");

    // The scoped token also sees an empty workspace list.
    let (status, body) = http(port(), "GET", "/api/v1/workspaces", Some("t-other"), None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"workspaces\":[]"), "{body}");
}

// ---------------------------------------------------------------------------
// query semantics from the shared core (V25)
// ---------------------------------------------------------------------------

#[test]
fn query_matches_workspace_content_and_reports_freshness() {
    let (status, body) = http(
        port(),
        "POST",
        "/api/v1/workspaces/wsdemo/query",
        Some("t-all"),
        Some(r#"{"query":"invoices","limit":10}"#),
    );
    assert_eq!(status, 200, "{body}");
    for key in [
        "workspace_id",
        "generation",
        "freshness",
        "partial",
        "results",
        "next_cursor",
        "warnings",
    ] {
        assert!(body.contains(key), "response must contain {key}: {body}");
    }
    assert!(
        body.contains("alpha.md"),
        "the indexed doc must be hit: {body}"
    );
}

#[test]
fn invalid_query_is_a_400_envelope() {
    let (status, body) = http(
        port(),
        "POST",
        "/api/v1/workspaces/wsdemo/query",
        Some("t-all"),
        Some(r#"{"query":"   ","limit":500}"#),
    );
    assert_eq!(status, 400, "{body}");
    assert!(body.contains("invalid_request"), "{body}");
}

#[test]
fn unknown_workspace_is_404_and_unknown_route_is_404() {
    let (status, body) = http(
        port(),
        "POST",
        "/api/v1/workspaces/ghost/query",
        Some("t-all"),
        Some(r#"{"query":"x"}"#),
    );
    assert_eq!(status, 404, "{body}");
    assert!(body.contains("not_found"), "{body}");

    let (status, body) = http(
        port(),
        "GET",
        "/api/v1/definitely-not-a-thing",
        Some("t-all"),
        None,
    );
    assert_eq!(status, 404, "{body}");
    assert!(body.contains("not_found"), "{body}");

    let (status, body) = http(
        port(),
        "GET",
        "/api/v1/workspaces/wsdemo/query",
        Some("t-all"),
        None,
    );
    assert_eq!(status, 405, "{body}");
    assert!(body.contains("method_not_allowed"), "{body}");
}

// ---------------------------------------------------------------------------
// build -> 202 -> job polling (V25 job semantics)
// ---------------------------------------------------------------------------

#[test]
fn build_runs_async_job_and_is_idempotent_by_key() {
    let (status, body) = http_with_key(
        port(),
        "POST",
        "/api/v1/workspaces/wsdemo/build",
        Some("t-all"),
        Some(r#"{"source":"srcdemo","docs_only":true}"#),
        Some("build-k1"),
    );
    assert_eq!(status, 202, "{body}");
    assert!(body.contains("job_id"), "{body}");
    let job_id = body
        .split('"')
        .skip_while(|chunk| *chunk != "job_id")
        .nth(2)
        .expect("job id present")
        .to_string();
    assert!(job_id.starts_with("job-"), "{body}");

    // Idempotency-Key: the same key returns the same job.
    let (status2, body2) = http_with_key(
        port(),
        "POST",
        "/api/v1/workspaces/wsdemo/build",
        Some("t-all"),
        Some(r#"{"source":"srcdemo","docs_only":true}"#),
        Some("build-k1"),
    );
    assert_eq!(status2, 202, "{body2}");
    assert!(
        body2.contains(&job_id),
        "same key must return the same job: {body2}"
    );

    // Poll until the background indexing job settles.
    let mut job_body = String::new();
    for _ in 0..120 {
        let (status, body) = http(
            port(),
            "GET",
            &format!("/api/v1/jobs/{job_id}"),
            Some("t-all"),
            None,
        );
        assert_eq!(status, 200, "{body}");
        job_body = body;
        if job_body.contains("succeeded") || job_body.contains("failed") {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    assert!(
        job_body.contains("succeeded"),
        "indexing job must succeed: {job_body}"
    );

    // Unknown job ids are 404s.
    let (status, body) = http(port(), "GET", "/api/v1/jobs/job-nope", Some("t-all"), None);
    assert_eq!(status, 404, "{body}");
    assert!(body.contains("not_found"), "{body}");
}

// ---------------------------------------------------------------------------
// workspace discovery + stats (V25)
// ---------------------------------------------------------------------------

#[test]
fn workspace_list_projects_and_stats_are_scoped() {
    let (status, body) = http(port(), "GET", "/api/v1/workspaces", Some("t-all"), None);
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("wsdemo"), "{body}");

    let (status, body) = http(
        port(),
        "GET",
        "/api/v1/workspaces/wsdemo/projects",
        Some("t-all"),
        None,
    );
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("demo"), "{body}");

    let (status, body) = http(
        port(),
        "GET",
        "/api/v1/workspaces/wsdemo/stats",
        Some("t-all"),
        None,
    );
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("\"nodes\":"), "{body}");
}
