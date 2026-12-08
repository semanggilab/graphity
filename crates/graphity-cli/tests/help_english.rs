//! The CLI help surfaces must be English-only (#user request 2026-12-08): the
//! upstream GroundGraph heritage left Chinese command/argument descriptions in
//! the clap doc comments. This walks the top-level `--help`, every discovered
//! subcommand's `--help`, and asserts none of them contain Han characters.
//! Runtime report text (reports, goldens) is a separate slice.

use std::process::Command;

fn han_chares(s: &str) -> Vec<char> {
    s.chars()
        .filter(|&c| {
            let c = c as u32;
            (0x4E00..=0x9FFF).contains(&c) || (0x3400..=0x4DBF).contains(&c)
        })
        .collect()
}

fn help_for(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_graphity"))
        .args(args)
        .output()
        .expect("graphity binary must run");
    assert!(
        out.status.success(),
        "`graphity {} --help` must succeed: code={:?} stderr={} stdout={}",
        args.join(" "),
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout),
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn assert_no_han(help: &str, surface: &str) {
    let offenders = han_chares(help);
    assert!(
        offenders.is_empty(),
        "help surface `{surface}` still contains non-English (Han) characters: {offenders:?}"
    );
}

/// Subcommand names from a "Commands:" section of a help text, so the check
/// stays correct when commands are added without touching this test.
fn commands_in(help: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut in_commands = false;
    for line in help.lines() {
        if line.starts_with("Commands:") {
            in_commands = true;
            continue;
        }
        if in_commands {
            if line.trim().is_empty() {
                break;
            }
            // Lines look like "  init            Init a repo ..."; the first
            // whitespace-separated token is the command name. Flag lines
            // ("-h, --help ...") are options, not subcommands.
            if let Some(name) = line.split_whitespace().next() {
                if !name.starts_with('-') {
                    names.push(name.to_string());
                }
            }
        }
    }
    names
}

#[test]
fn top_level_help_is_english() {
    let help = help_for(&["--help"]);
    assert_no_han(&help, "graphity --help");
}

/// Walk the command tree breadth-first: every listed subcommand's `--help`
/// must be English, and nested "Commands:" sections are probed recursively.
#[test]
fn every_subcommand_help_is_english() {
    let mut queue: Vec<(Vec<String>, String)> = commands_in(&help_for(&["--help"]))
        .into_iter()
        .map(|name| (vec![name.clone()], name))
        .collect();
    let mut seen = 0usize;
    while let Some((path, label)) = queue.pop() {
        // clap's built-in `help` subcommand rejects a trailing `--help` ("help
        // --help" treats it as a topic name); its own output is clap-generated
        // and English by construction, so there is nothing to check.
        if path.as_slice() == ["help"] {
            continue;
        }
        let mut refs: Vec<&str> = path.iter().map(String::as_str).collect();
        refs.push("--help"); // the walker must ask for help, never execute the command
        let help = help_for(&refs);
        assert_no_han(&help, &format!("graphity {} --help", path.join(" ")));
        seen += 1;
        for sub in commands_in(&help) {
            if sub.starts_with('-') || sub == "help" {
                continue; // flag lines and clap's built-in help plumbing
            }
            let mut child = path.clone();
            child.push(sub.clone());
            queue.push((child, format!("{label} {sub}")));
        }
    }
    assert!(
        seen >= 40,
        "expected to walk the full command tree, only saw {seen} surfaces"
    );
}

#[test]
fn known_deep_help_surfaces_are_english() {
    for args in [
        vec!["candidate", "review", "--help"],
        vec!["candidate", "list", "--help"],
        vec!["search", "--help"],
        vec!["propose", "--help"],
        vec!["features", "--help"],
        vec!["select-tests", "--help"],
        vec!["trace", "--help"],
        vec!["stats", "--help"],
    ] {
        let help = help_for(&args);
        assert_no_han(&help, &format!("graphity {}", args.join(" ")));
    }
}

#[test]
fn repro_doctor() {
    let out = Command::new(env!("CARGO_BIN_EXE_graphity"))
        .args(["doctor", "--help"])
        .output()
        .unwrap();
    eprintln!(
        "REPRO code={:?} stdout_first80={:?} stderr_first80={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout)
            .chars()
            .take(80)
            .collect::<String>(),
        String::from_utf8_lossy(&out.stderr)
            .chars()
            .take(80)
            .collect::<String>()
    );
}
