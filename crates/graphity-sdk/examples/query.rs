//! Runnable example (T3.10): query the workspace graph through the official
//! SDK. Configure via environment variables:
//!
//! ```console
//! GRAPHITY_API_ADDR=127.0.0.1:8181 \
//! GRAPHITY_API_TOKEN=ops-readonly \
//! GRAPHITY_WORKSPACE=health-is \
//! GRAPHITY_QUERY="retry policy" \
//! cargo run -p graphity-sdk --example query
//! ```

use graphity_sdk::{GraphityClient, QueryParams, SdkError};

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn main() {
    let addr = env_or("GRAPHITY_API_ADDR", "127.0.0.1:8181");
    let token = env_or("GRAPHITY_API_TOKEN", "");
    let workspace = env_or("GRAPHITY_WORKSPACE", "");
    let query = env_or("GRAPHITY_QUERY", "");

    let (host, port) = match addr.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse().expect("port in GRAPHITY_API_ADDR")),
        None => (addr.clone(), 8181),
    };
    if token.is_empty() || workspace.is_empty() || query.is_empty() {
        eprintln!(
            "set GRAPHITY_API_TOKEN, GRAPHITY_WORKSPACE and GRAPHITY_QUERY (see the example header)"
        );
        std::process::exit(2);
    }

    let client = GraphityClient::connect(&host, port, &token).expect("client");
    match client.query(&workspace, QueryParams::new(query)) {
        Ok(page) => {
            println!(
                "freshness={} partial={} results={} next_cursor={:?}",
                page.freshness,
                page.partial,
                page.results.len(),
                page.next_cursor
            );
            for result in &page.results {
                println!("{}", serde_json::to_string(result).unwrap_or_default());
            }
            if page.partial {
                std::process::exit(4); // partial/stale, mirrors the CLI contract
            }
        }
        Err(SdkError::Api {
            status,
            code,
            message,
        }) => {
            eprintln!("api error {status} {code}: {message}");
            std::process::exit(if status == 401 || status == 403 { 3 } else { 2 });
        }
        Err(e) => {
            eprintln!("connection error: {e}");
            std::process::exit(70);
        }
    }
}
