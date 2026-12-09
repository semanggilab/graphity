//! `graphity select-tests` — P19 test selection.
//!
//! Given a git diff (`--base` / `--head`), emit the subset of
//! TestCase / TestGroup nodes that *should* run, each with a
//! list of human-readable reasons and a `high` / `medium` /
//! `low` confidence label.
//!
//! ```text
//! graphity select-tests --base main
//! graphity select-tests --base main --head HEAD --include-deps
//! graphity select-tests --base main --format json
//! ```

use std::path::PathBuf;

use anyhow::{Context, Result};
use graphity_engine::test_selection::{
    select_tests, SelectedTest, TestSelection, TestSelectionOptions,
};

use super::output::TextJsonFormat;

#[derive(Debug, Clone)]
pub struct SelectTestsRunArgs {
    pub repo_root: PathBuf,
    pub base_ref: String,
    pub head_ref: String,
    pub include_dependent: bool,
    pub max_propagation_depth: usize,
    pub format: TextJsonFormat,
}

pub fn run(args: SelectTestsRunArgs) -> Result<()> {
    let report = select_tests(TestSelectionOptions {
        repo_root: args.repo_root,
        base_ref: args.base_ref,
        head_ref: args.head_ref,
        include_dependent: args.include_dependent,
        max_propagation_depth: args.max_propagation_depth,
    })
    .context("computing test selection")?;
    match args.format {
        TextJsonFormat::Json => {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).context("serialising test selection")?
            );
        }
        TextJsonFormat::Text => print_text(&report),
    }
    Ok(())
}

fn print_text(report: &TestSelection) {
    println!("Graphity select-tests · {} → {}", report.base, report.head);
    println!(
        "changed files {} · changed symbols {} · suggested tests {}",
        report.stats.changed_files, report.stats.changed_symbols, report.stats.tests_selected,
    );
    println!();
    if report.tests.is_empty() {
        println!("(no tests need to run - the changes may not touch any graph-covered symbols)");
        println!(
            "note: this does not mean zero risk. Check the business-side impact with `graphity impact --base {base}` first, then decide whether to run e2e tests manually.",
            base = report.base
        );
        return;
    }
    let mut last_confidence: Option<&str> = None;
    for test in &report.tests {
        if Some(test.confidence.as_str()) != last_confidence {
            println!();
            println!("== confidence: {} ==", confidence_label(&test.confidence));
            last_confidence = Some(test.confidence.as_str());
        }
        print_test(test);
    }
    println!();
    println!(
        "note: this report never executes tests - pass the list above to your test runner (pytest/dart test/go test etc.)."
    );
}

fn print_test(test: &SelectedTest) {
    let range = test
        .line_range
        .map(|(s, e)| format!(":{s}-{e}"))
        .unwrap_or_default();
    println!(
        "  - {label}  ({kind})",
        label = test.label,
        kind = test.kind
    );
    println!("      id:   {}", test.id);
    println!("      path: {}{range}", test.path);
    println!("      reasons:");
    for r in &test.reasons {
        println!("        - {r}");
    }
}

fn confidence_label(c: &str) -> &'static str {
    match c {
        "high" => "high — strongly related, must run",
        "medium" => "medium — indirectly related, recommended",
        _ => "low — weakly related, appears only in --include-deps mode",
    }
}

#[cfg(test)]
mod tests {
    use graphity_engine::test_selection::{
        SelectedTest, TestSelection, TestSelectionStats, TEST_SELECTION_SCHEMA_VERSION,
    };

    #[test]
    fn json_output_includes_schema_and_confidence() {
        let report = TestSelection {
            schema_version: TEST_SELECTION_SCHEMA_VERSION,
            base: "main".into(),
            head: "HEAD".into(),
            stats: TestSelectionStats {
                changed_files: 1,
                changed_symbols: 1,
                tests_selected: 1,
                empty: false,
            },
            tests: vec![SelectedTest {
                id: "test::backend/tests/test_foo.py::test_login".into(),
                kind: "test_case".into(),
                label: "test_login".into(),
                path: "backend/tests/test_foo.py".into(),
                line_range: Some((10, 25)),
                reasons: vec!["test_file_directly_changed".into()],
                confidence: "high".into(),
            }],
        };
        let json = serde_json::to_string(&report).unwrap();
        assert!(json.contains("\"schema_version\":1"));
        assert!(json.contains("\"confidence\":\"high\""));
        assert!(json.contains("\"test_file_directly_changed\""));
    }
}
