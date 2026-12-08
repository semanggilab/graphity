#!/usr/bin/env bash
# T3.04 — release-tier performance regression gate.
#
# Builds the workspace in release mode and runs the budget suite
# (t3_04a_budgets), which asserts the spec-level budgets (no-op update <= 2 s,
# query P95 <= 500 ms on the agreed small fixture class) and always records a
# JSON report under $GRAPHITY_EVIDENCE_ROOT/perf/.
#
# The default `cargo test` (debug tier) only asserts gross-regression bounds;
# this script is the spec-level gate and runs in the perf-budget CI workflow.
#
# Usage: scripts/perf_budget.sh
set -euo pipefail

cd "$(dirname "$0")/.."
export GRAPHITY_EVIDENCE_ROOT="${GRAPHITY_EVIDENCE_ROOT:-$PWD/reports/perf}"
mkdir -p "$GRAPHITY_EVIDENCE_ROOT"

echo "perf-budget: release tier, evidence -> $GRAPHITY_EVIDENCE_ROOT/perf/"
cargo test --release --locked -p graphity-engine --test t3_04a_budgets -- --nocapture
