//! Graphity REST API (T3.07): versioned `/api/v1` over the same core as the
//! CLI and MCP server. See `routes.rs` for the surface and `docs/api.md`
//! (T3.10) for the developer reference.

pub mod auth;
pub mod http;
pub mod jobs;
pub mod openapi;
pub mod routes;

pub use routes::AppState;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use http::{error_response, read_request, write_response, Response};

/// Hard cap on concurrently served connections; beyond it the API answers
/// 503 instead of growing unbounded (request-limits requirement, T3.08).
const MAX_CONCURRENT_CONNECTIONS: usize = 32;

/// Bind, print the bound address and serve until the listener errors.
pub fn serve(state: Arc<AppState>, listen: &str) -> std::io::Result<()> {
    let listener = std::net::TcpListener::bind(listen)?;
    // Print the ACTUAL bound address: with port 0 the OS picks a free port,
    // which tests and scripts discover from this line.
    let bound = listener.local_addr()?;
    eprintln!("graphity-api listening on {bound}");
    serve_listener(listener, state)
}

/// Serve on a pre-bound listener (tests and embedding hosts pick the port).
pub fn serve_listener(
    listener: std::net::TcpListener,
    state: Arc<AppState>,
) -> std::io::Result<()> {
    let in_flight = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let mut stream = match stream {
            Ok(s) => s,
            Err(_) => continue,
        };
        if in_flight.load(Ordering::SeqCst) >= MAX_CONCURRENT_CONNECTIONS {
            let _ = write_response(
                &mut stream,
                &error_response(503, "internal", "too many concurrent requests"),
            );
            continue;
        }
        in_flight.fetch_add(1, Ordering::SeqCst);
        let state = Arc::clone(&state);
        let in_flight = Arc::clone(&in_flight);
        std::thread::spawn(move || {
            match read_request(&mut stream) {
                Ok(request) => {
                    let response = routes::route(state.as_ref(), &request);
                    let _ = write_response(&mut stream, &response);
                }
                Err(http::ReadError::Closed) => {}
                Err(http::ReadError::PayloadTooLarge) => {
                    let _ = write_response(
                        &mut stream,
                        &error_response(413, "payload_too_large", "request body exceeds 1 MiB"),
                    );
                }
                Err(http::ReadError::HeaderTooLarge) => {
                    let _ = write_response(
                        &mut stream,
                        &error_response(400, "invalid_request", "header block exceeds 16 KiB"),
                    );
                }
                Err(http::ReadError::Malformed(msg)) => {
                    let _ =
                        write_response(&mut stream, &error_response(400, "invalid_request", msg));
                }
                Err(http::ReadError::Io(_)) => {}
            }
            in_flight.fetch_sub(1, Ordering::SeqCst);
        });
    }
    Ok(())
}

// Keep `Response` re-exported for the unit-test surface.
pub use http::Response as ApiResponse;
pub type ApiResponseAlias = Response;
