//! T2.02 / R14: media analysis through the CLI needs an explicit worker, explicit
//! consent and a non-structural mode, and is bounded by a per-run call budget.

use assert_cmd::Command;

fn png() -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend(13u32.to_be_bytes());
    b.extend(b"IHDR");
    b.extend(64u32.to_be_bytes());
    b.extend(64u32.to_be_bytes());
    b.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn setup(images: usize) -> (tempfile::TempDir, std::path::PathBuf) {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let src = root.path().join("media");
    std::fs::create_dir(&src).unwrap();
    for i in 0..images {
        // distinct bytes so each file has its own content hash
        let mut b = png();
        b.push(u8::try_from(i).unwrap());
        std::fs::write(src.join(format!("diagram{i}.png")), b).unwrap();
    }
    let run = |args: &[&str]| {
        Command::cargo_bin("groundgraph")
            .unwrap()
            .env("GRAPHITY_HOME", &home)
            .args(args)
            .assert()
            .success();
    };
    run(&["workspace", "create", "w"]);
    run(&["project", "add", "--workspace", "w", "p"]);
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", &home)
        .args([
            "source",
            "add",
            "--workspace",
            "w",
            "--project",
            "p",
            "--name",
            "media",
            "--path",
        ])
        .arg(&src)
        .assert()
        .success();
    (root, home)
}

const WORKER: &str = "cat >/dev/null; echo '{\"regions\":[{\"bbox\":[1,2,30,20],\"kind\":\"diagram_node\",\"label\":\"gateway quasar\"}]}'";

fn ingest(home: &std::path::Path, extra: &[&str]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(["ingest", "--workspace", "w", "--source", "media", "--json"])
        .args(extra)
        .assert()
}

fn worker_args(consent: bool) -> Vec<String> {
    let mut a = vec![
        "--media-worker".to_string(),
        "/bin/sh".into(),
        "--media-worker-arg=-c".into(),
        format!("--media-worker-arg={WORKER}"),
    ];
    if consent {
        a.push("--media-consent".into());
    }
    a
}

fn q(home: &std::path::Path, term: &str) -> String {
    let out = Command::cargo_bin("groundgraph")
        .unwrap()
        .env("GRAPHITY_HOME", home)
        .args(["query", "--workspace", "w", term])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
#[cfg(unix)]
fn media_analysis_is_off_by_default_and_requires_consent_and_non_structural_mode() {
    let (_r, home) = setup(1);
    // default: header facts only, no worker, nothing about content is searchable
    ingest(&home, &["--mode", "structural"]).success();
    assert!(!q(&home, "quasar").contains("diagram0.png"));

    fn to_refs(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }
    // worker without consent: refused up front
    let no_consent = worker_args(false);
    ingest(
        &home,
        &[&["--mode", "adaptive"][..], &to_refs(&no_consent)].concat(),
    )
    .failure()
    .stderr(predicates::str::contains("--media-consent"));
    // consent but structural mode: refused (structural never calls a model)
    let with = worker_args(true);
    ingest(
        &home,
        &[&["--mode", "structural"][..], &to_refs(&with)].concat(),
    )
    .failure()
    .stderr(predicates::str::contains("structural"));
    // external worker needs workspace-policy consent
    ingest(
        &home,
        &[
            &["--mode", "adaptive", "--media-external"][..],
            &to_refs(&with),
        ]
        .concat(),
    )
    .failure()
    .stderr(predicates::str::contains("--allow-external"));
    assert!(
        !q(&home, "quasar").contains("diagram0.png"),
        "refused runs must not index anything"
    );

    // consented run indexes the region as a searchable candidate
    ingest(
        &home,
        &[&["--mode", "adaptive"][..], &to_refs(&with)].concat(),
    )
    .success();
    let hit = q(&home, "quasar");
    assert!(
        hit.contains("diagram0.png") && hit.contains("Region 1 (1,2 30x20)"),
        "{hit}"
    );
}

#[test]
#[cfg(unix)]
fn media_call_budget_leaves_the_rest_stale_and_visible() {
    let (_r, home) = setup(3);
    let with = worker_args(true);
    let mut args: Vec<&str> = vec!["--mode", "adaptive", "--max-media-calls", "1"];
    args.extend(with.iter().map(String::as_str));
    let out = ingest(&home, &args).failure().get_output().stdout.clone();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["media_calls"], 1);
    assert_eq!(v["failed"].as_array().unwrap().len(), 2, "{v}");
    assert!(v["failed"].to_string().contains("budget"), "{v}");
    // the next run does the remaining work
    ingest(&home, &args).failure();
    ingest(&home, &args).success();
}
