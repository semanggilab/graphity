//! `graphity-api` binary entry point (T3.07).
//!
//! Loopback-first by default; terminate TLS at a reverse proxy for remote
//! access (see docs/api.md). The server refuses to start without an auth
//! token file — fail closed beats silent openness.

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

fn main() -> ExitCode {
    let mut listen = String::from("127.0.0.1:8181");
    let mut registry: Option<PathBuf> = None;
    let mut auth_tokens: Option<PathBuf> = None;
    let mut rate_limit: u32 = 600;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--listen" => {
                listen = args.next().unwrap_or_else(|| missing("--listen"));
            }
            "--registry" => {
                registry = Some(PathBuf::from(
                    args.next().unwrap_or_else(|| missing("--registry")),
                ));
            }
            "--auth-tokens" => {
                auth_tokens = Some(PathBuf::from(
                    args.next().unwrap_or_else(|| missing("--auth-tokens")),
                ));
            }
            "--rate-limit" => {
                rate_limit = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| missing("--rate-limit"));
            }
            other => {
                eprintln!(
                    "unknown argument {other}; usage: graphity-api --listen ADDR --registry PATH --auth-tokens PATH [--rate-limit N]"
                );
                return ExitCode::from(2);
            }
        }
    }
    let registry = match registry {
        Some(p) => p,
        None => match std::env::var("GRAPHITY_HOME") {
            Ok(home) => PathBuf::from(home).join("registry.sqlite"),
            Err(_) => {
                eprintln!(
                    "no registry: pass --registry PATH or set GRAPHITY_HOME (default ~/.graphity/registry.sqlite)"
                );
                return ExitCode::from(2);
            }
        },
    };
    let auth_tokens = match auth_tokens {
        Some(p) => p,
        None => {
            eprintln!(
                "no auth tokens: pass --auth-tokens PATH (a JSON tokens array file); the server refuses to start unauthenticated"
            );
            return ExitCode::from(2);
        }
    };

    let auth = match graphity_api::auth::AuthConfig::load(&auth_tokens) {
        Ok(auth) => auth,
        Err(e) => {
            eprintln!("graphity-api: {e}");
            return ExitCode::from(2);
        }
    };
    if !registry.is_file() {
        eprintln!(
            "graphity-api: registry {} does not exist; run `graphity workspace create` first",
            registry.display()
        );
        return ExitCode::from(2);
    }

    let state = Arc::new(graphity_api::routes::AppState {
        registry_path: registry,
        auth,
        rate: Arc::new(graphity_api::auth::RateLimiter::new(rate_limit)),
        jobs: Arc::new(graphity_api::jobs::JobRegistry::new()),
    });
    match graphity_api::serve(state, &listen) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("graphity-api: {e}");
            ExitCode::from(70)
        }
    }
}

fn missing(flag: &str) -> ! {
    eprintln!("missing value for {flag}");
    std::process::exit(2);
}
