//! T1.14.A / V30: binaries and Rust library names follow the Graphity brand.

use assert_cmd::Command;
use predicates::str::contains;
use std::path::Path;

fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
}

#[test]
fn graphity_binary_is_the_primary_cli_name() {
    Command::cargo_bin("graphity")
        .expect("locate graphity binary")
        .arg("--help")
        .assert()
        .success()
        .stdout(contains("graphity"));
}

#[test]
fn graphity_binary_reports_its_own_name_in_version() {
    Command::cargo_bin("graphity")
        .expect("locate graphity binary")
        .arg("--version")
        .assert()
        .success()
        .stdout(contains("graphity"));
}

#[test]
fn manifests_use_graphity_binary_and_library_names() {
    for (krate, bin, lib) in [
        ("graphity-cli", Some("graphity"), None),
        ("graphity-mcp", Some("graphity-mcp"), Some("graphity_mcp")),
        ("graphity-core", None, Some("graphity_core")),
        ("graphity-store", None, Some("graphity_store")),
        ("graphity-engine", None, Some("graphity_engine")),
        ("graphity-lang-dart", None, Some("graphity_lang_dart")),
    ] {
        let manifest = std::fs::read_to_string(
            workspace_root()
                .join("crates")
                .join(krate)
                .join("Cargo.toml"),
        )
        .unwrap_or_else(|e| panic!("read {krate} manifest: {e}"));
        if let Some(bin) = bin {
            assert!(
                manifest.contains(&format!("[[bin]]\nname = \"{bin}\"")),
                "{krate} should declare binary {bin}"
            );
        }
        if let Some(lib) = lib {
            assert!(
                manifest.contains(&format!("[lib]\nname = \"{lib}\"")),
                "{krate} should declare library {lib}"
            );
        }
        assert!(
            !manifest.contains("groundgraph"),
            "{krate} manifest must not keep legacy groundgraph names"
        );
    }
}

#[test]
fn legacy_binary_names_are_rejected() {
    for krate in ["graphity-cli", "graphity-mcp"] {
        let manifest = std::fs::read_to_string(
            workspace_root()
                .join("crates")
                .join(krate)
                .join("Cargo.toml"),
        )
        .unwrap_or_else(|e| panic!("read {krate} manifest: {e}"));
        assert!(
            !manifest.contains("name = \"groundgraph"),
            "{krate} must not declare a legacy groundgraph binary"
        );
    }
    for legacy in [
        "src/bin/groundgraph.rs",
        "../graphity-mcp/src/bin/groundgraph-mcp.rs",
    ] {
        assert!(
            !Path::new(env!("CARGO_MANIFEST_DIR")).join(legacy).exists(),
            "legacy entrypoint {legacy} must not exist"
        );
    }
}
