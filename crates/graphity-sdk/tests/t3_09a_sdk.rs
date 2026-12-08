//! T3.09.A / V27 — the official Rust SDK against a live in-process API
//! server: query hits the ingested fixture, build submits an indexing job,
//! `wait_job` polls to completion, and typed errors carry the stable
//! envelope code (forbidden for an out-of-scope token).

use std::sync::Arc;
use std::time::Duration;

use graphity_sdk::{GraphityClient, QueryParams, SdkError};
use tempfile::TempDir;

struct Fixture {
    _home: TempDir,
    _repo: TempDir,
    port: u16,
}

static FIXTURE: OnceLock<Fixture> = OnceLock::new();

use std::sync::OnceLock;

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
        graphity_engine::init_repository(graphity_engine::InitOptions::new(repo_path.clone()))
            .expect("init fixture repo");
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
                {"token":"t-scoped","workspaces":["another-ws"]}
            ]}"#,
        )
        .unwrap();

        let state = Arc::new(graphity_api::routes::AppState {
            registry_path: home_path.join("registry.sqlite"),
            auth: graphity_api::auth::AuthConfig::load(&tokens).expect("tokens"),
            rate: Arc::new(graphity_api::auth::RateLimiter::new(0)),
            jobs: Arc::new(graphity_api::jobs::JobRegistry::new()),
        });
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || graphity_api::serve_listener(listener, state));
        Fixture {
            _home: home,
            _repo: repo,
            port,
        }
    })
}

fn client_with(token: &str) -> GraphityClient {
    GraphityClient::connect("127.0.0.1", fixture().port, token)
        .unwrap()
        .with_timeout(Duration::from_secs(10))
}

#[test]
fn sdk_queries_the_workspace_graph() {
    let client = client_with("t-all");
    assert!(client.health().expect("health"));
    let workspaces = client.workspaces().expect("workspaces");
    assert!(
        workspaces.iter().any(|w| w.slug == "wsdemo"),
        "{workspaces:?}"
    );

    let mut params = QueryParams::new("invoices");
    params.verify_freshness = true;
    let page = client.query("wsdemo", params).expect("query must succeed");
    assert_eq!(
        page.freshness, "current",
        "verified freshness must be current"
    );
    assert!(!page.partial);
    assert!(
        page.results
            .iter()
            .any(|r| r.to_string().contains("alpha.md")),
        "the indexed doc must be hit: {:?}",
        page.results
    );

    let stats = client.stats("wsdemo").expect("stats");
    assert!(stats.nodes >= 1, "{stats:?}");
}

#[test]
fn sdk_errors_are_typed_with_envelope_codes() {
    let client = client_with("t-scoped");
    let err = client
        .query("wsdemo", QueryParams::new("invoices"))
        .expect_err("out-of-scope token must fail");
    match err {
        SdkError::Api {
            status,
            code,
            message,
        } => {
            assert_eq!(status, 403);
            assert_eq!(code, "forbidden");
            assert!(!message.is_empty());
        }
        other => panic!("expected a typed Api error, got {other:?}"),
    }
}

#[test]
fn sdk_builds_and_polls_a_job_to_completion() {
    let client = client_with("t-all");
    let accepted = client
        .build("wsdemo", "srcdemo", true, Some("sdk-build-1"))
        .expect("build accepted");
    assert_eq!(accepted.state, "running");
    assert!(accepted.job_id.starts_with("job-"));

    // Idempotency: the same key returns the same job.
    let again = client
        .build("wsdemo", "srcdemo", true, Some("sdk-build-1"))
        .expect("idempotent build");
    assert_eq!(again.job_id, accepted.job_id);

    let final_status = client
        .wait_job(&accepted.job_id, Duration::from_secs(30))
        .expect("polling must not fail");
    assert_eq!(final_status.state, "succeeded", "{final_status:?}");
    assert!(final_status.settled());
    assert_eq!(final_status.job_id, accepted.job_id);
}
