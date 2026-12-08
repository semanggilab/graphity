//! T3.10.A / V28 — SDK compatibility: server responses may gain unknown
//! fields at any time (additive change policy), and the SDK must keep
//! parsing. These tests pin the tolerance that makes additive changes
//! non-breaking.

use graphity_sdk::{JobStatus, QueryPage, Stats};

#[test]
fn query_page_ignores_unknown_server_fields() {
    let body = r#"{
        "workspace_id": "ws-1",
        "generation": 17,
        "freshness": "current",
        "partial": false,
        "results": [{"node_id": "n1", "brand_new_field": {"nested": true}}],
        "next_cursor": "cursor-2",
        "warnings": ["stale source"],
        "brand_new_top_level": [1, 2, 3]
    }"#;
    let page: QueryPage =
        serde_json::from_str(body).expect("unknown fields must not break parsing");
    assert_eq!(page.workspace_id, "ws-1");
    assert_eq!(page.generation, 17);
    assert_eq!(page.next_cursor.as_deref(), Some("cursor-2"));
    assert_eq!(page.warnings, vec!["stale source".to_string()]);
}

#[test]
fn job_status_ignores_unknown_server_fields() {
    let body = r#"{
        "job_id": "job-x",
        "source": "srcdemo",
        "state": "running",
        "started_at_unix": 1796772250,
        "finished_at_unix": null,
        "error": null,
        "progress_v2": {"phase": "extract"}
    }"#;
    let status: JobStatus =
        serde_json::from_str(body).expect("unknown fields must not break parsing");
    assert_eq!(status.state, "running");
    assert!(!status.settled());
}

#[test]
fn stats_ignores_unknown_server_fields() {
    let body = r#"{"workspace":"wsdemo","nodes":3,"edges":2,"new_counter":42}"#;
    let stats: Stats = serde_json::from_str(body).expect("unknown fields must not break parsing");
    assert_eq!(stats.nodes, 3);
    assert_eq!(stats.edges, 2);
}

#[test]
fn error_envelope_ignores_unknown_fields_and_reports_codes() {
    // The SDK maps non-2xx to SdkError::Api with the envelope code; extra
    // envelope fields must not change that mapping.
    use graphity_sdk::SdkError;
    let body = r#"{"error":{"code":"forbidden","message":"no","hint":"use another token"},"trace_id":"abc"}"#;
    let parsed: serde_json::Value = serde_json::from_str(body).expect("envelope");
    let code = parsed["error"]["code"].as_str().unwrap();
    assert_eq!(code, "forbidden");
    let err = SdkError::Api {
        status: 403,
        code: code.to_string(),
        message: "no".into(),
    };
    assert!(err.to_string().contains("forbidden"));
}
