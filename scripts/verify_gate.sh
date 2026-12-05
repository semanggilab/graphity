#!/usr/bin/env bash
# Automated independent verification gate (ADR-014; AGENTS.md section 5 step 7).
#
# Usage: scripts/verify_gate.sh <TASK_ID> [--commit <sha>] [--verifier <name>] [--update-status]
#
# Verifies the EXACT candidate commit (default HEAD) from a clean `git archive`
# export, so a dirty working tree can neither hide nor fake a result.
# Checks, in order (all must pass; any failure => exit 1, inconclusive => exit 2):
#   1. task exists in docs/planning/backlog.csv; ledger status is `review`
#      and ledger commit_sha matches the candidate commit
#   2. section 7 quality checks: fmt, check, clippy -D warnings, workspace tests
#   3. task-mapped tests: scripts/verify/<TASK_ID>.sh hook and/or integration
#      test targets named t<module>[ab]_*.rs (e.g. T1.07.B -> t1_07b_*.rs);
#      none found => INCONCLUSIVE (an unrun check is not a pass)
#   4. optional: cargo deny / cargo audit when installed (recorded, never hidden)
# Evidence (logs + manifest.json) goes OUTSIDE the repo:
#   ${GRAPHITY_EVIDENCE_ROOT:-$HOME/.graphity/evidence}/<TASK_ID>/<short-sha>-<utc>/
# Only with --update-status and a full pass is docs/tracking/status.csv set to
# `verified`. The gate never pushes, tags, deploys or marks `done`.
# The verifier must not be the implementing agent: run it as a separate agent
# or CI job and pass its identity via --verifier.
# Exit codes: 0 pass, 1 check failed, 2 inconclusive/precondition, 64 usage.
set -u -o pipefail

usage() { sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'; exit 64; }

TASK="" COMMIT="HEAD" VERIFIER="" UPDATE=0
while [ $# -gt 0 ]; do
  case "$1" in
    --commit) COMMIT="${2:-}"; shift 2 ;;
    --verifier) VERIFIER="${2:-}"; shift 2 ;;
    --update-status) UPDATE=1; shift ;;
    -h|--help) usage ;;
    -*) echo "unknown option: $1" >&2; usage ;;
    *) [ -z "$TASK" ] && TASK="$1" || usage; shift ;;
  esac
done
[ -n "$TASK" ] || usage
[[ "$TASK" =~ ^T[0-9]+\.[0-9]{2}\.[AB]$ ]] || { echo "bad task id: $TASK" >&2; exit 64; }
if [ "$UPDATE" = 1 ] && [ -z "$VERIFIER" ]; then
  echo "--update-status requires --verifier <name> (must differ from the implementer)" >&2; exit 64
fi

[ -d "$HOME/.cargo/bin" ] && case ":$PATH:" in *":$HOME/.cargo/bin:"*) ;; *) PATH="$HOME/.cargo/bin:$PATH" ;; esac
command -v cargo >/dev/null 2>&1 || { echo "cargo not found; cannot verify" >&2; exit 2; }
REPO="$(git rev-parse --show-toplevel 2>/dev/null)" || { echo "run inside graphity/" >&2; exit 2; }
SPEC="${GRAPHITY_SPEC_ROOT:-$(dirname "$REPO")/docs}"
for f in README.md traceability/requirements.csv planning/backlog.csv tracking/status.csv; do
  [ -f "$SPEC/$f" ] || { echo "spec root invalid, missing $SPEC/$f" >&2; exit 2; }
done
SHA="$(git -C "$REPO" rev-parse --verify "$COMMIT^{commit}" 2>/dev/null)" || { echo "unknown commit $COMMIT" >&2; exit 2; }
SHORT="${SHA:0:9}"
TS="$(date -u +%Y%m%dT%H%M%SZ)"
EVID="${GRAPHITY_EVIDENCE_ROOT:-$HOME/.graphity/evidence}/$TASK/$SHORT-$TS"
mkdir -p "$EVID" || exit 2
WORK="$(mktemp -d)"; trap 'rm -rf "$WORK"' EXIT
RESULTS="$EVID/results.tsv"; : > "$RESULTS"
FAIL=0; INCONCLUSIVE=0

# --- 1. task + ledger preconditions (python csv for correct quoting) ---------
META="$(python3 -I - "$SPEC" "$TASK" "$SHA" <<'PY'
import csv, sys
spec, task, sha = sys.argv[1:4]
def rows(p):
    with open(f"{spec}/{p}", newline="", encoding="utf-8-sig") as f:
        return list(csv.DictReader(f))
b = {r["id"]: r for r in rows("planning/backlog.csv")}
s = {r["task_id"]: r for r in rows("tracking/status.csv")}
if task not in b: print("ERR task not in backlog"); sys.exit(0)
t = b[task]; l = s.get(task)
if not l: print("ERR task not in status ledger"); sys.exit(0)
if l["status"] != "review": print(f"ERR ledger status is {l['status']!r}, expected 'review'"); sys.exit(0)
c = l["commit_sha"].strip()
if not c or not sha.startswith(c[:7]) or not sha.startswith(c): print(f"ERR ledger commit_sha {c!r} does not match candidate {sha[:9]}"); sys.exit(0)
print(f"OK {t['module']} {t['test']} {t['requirement']} {t['kind']}")
PY
)"
case "$META" in OK*) ;; *) echo "precondition failed: ${META#ERR }" | tee "$EVID/precondition.txt" >&2; exit 2 ;; esac
read -r _ MODULE TESTID REQ KIND <<<"$META"
echo "task=$TASK module=$MODULE requirement=$REQ test=$TESTID kind=$KIND commit=$SHA"

# --- export exact commit ------------------------------------------------------
SRC="$WORK/src"; mkdir -p "$SRC"
git -C "$REPO" archive "$SHA" | tar -x -C "$SRC" || { echo "archive failed" >&2; exit 2; }
# Each export has a different absolute path. Cargo can otherwise reuse a test
# binary compiled for a previous, already-removed export, leaving embedded
# CARGO_MANIFEST_DIR paths stale. Mark the exported workspace sources newer than
# cached build inputs so local crates and their tests are rebuilt for this path.
find "$SRC/crates" -type f -name '*.rs' -exec touch {} + || { echo "cannot refresh exported source timestamps" >&2; exit 2; }
export CARGO_TARGET_DIR="${GRAPHITY_VERIFY_TARGET:-$HOME/.graphity/verify-target}"
export GRAPHITY_HOME="$WORK/home"; mkdir -p "$GRAPHITY_HOME"   # never touch real runtime data

run() { # run <name> <cmd...>; record exit status; never abort the gate early
  local name="$1"; shift
  ( cd "$SRC" && "$@" ) >"$EVID/$name.log" 2>&1; local rc=$?
  printf '%s\t%s\t%s\n' "$name" "$rc" "$*" >> "$RESULTS"
  [ $rc -eq 0 ] && echo "PASS  $name" || { echo "FAIL  $name (exit $rc) -> $EVID/$name.log"; FAIL=1; }
}

# --- 2. section 7 quality checks ---------------------------------------------
# The Dart analyzer integration tests execute the sidecar from this clean
# archive. Its generated package configuration is intentionally not tracked.
# Resolve only the locked, pre-cached packages; missing prerequisites fail the
# gate instead of silently skipping the integration tests.
run dart-setup bash -c 'cd tool/groundgraph_dart_analyzer && dart pub get --offline --enforce-lockfile'
run fmt     cargo fmt --all -- --check
run check   cargo check --workspace --locked
run clippy  cargo clippy --workspace --all-targets --locked -- -D warnings
run test    cargo test --workspace --locked

# --- 3. task-mapped tests (positive + adverse live in the mapped targets) -----
MAPPED=0
HOOK="$SRC/scripts/verify/$TASK.sh"
if [ -x "$HOOK" ]; then
  MAPPED=1; run "hook-$TASK" bash "$HOOK"
fi
PFX="t$(echo "$MODULE" | sed -E 's/^T//; s/\./_/g')"      # T1.07 -> t1_07
while IFS= read -r f; do
  [ -n "$f" ] || continue
  tgt="$(basename "$f" .rs)"; MAPPED=1
  run "mapped-$tgt" cargo test --workspace --locked --test "$tgt"
done < <(find "$SRC/crates" -path '*/tests/*' -maxdepth 4 -name "${PFX}[ab]_*.rs" -type f | sort)
if [ "$MAPPED" = 0 ]; then
  echo "INCONCLUSIVE  no mapped tests for $TASK (need scripts/verify/$TASK.sh or tests/${PFX}[ab]_*.rs)"
  printf 'mapped\t-\tnone found\n' >> "$RESULTS"; INCONCLUSIVE=1
fi

# --- 4. supply-chain checks when available (recorded, never hidden) -----------
for t in deny audit; do
  if cargo "$t" --version >/dev/null 2>&1; then
    case "$t" in deny) run cargo-deny cargo deny check ;; audit) run cargo-audit cargo audit ;; esac
  else
    printf 'cargo-%s\t-\tnot installed (unrun)\n' "$t" >> "$RESULTS"
    echo "UNRUN cargo-$t (not installed)"
  fi
done

# --- manifest -----------------------------------------------------------------
VERDICT=pass; EXIT=0
[ $INCONCLUSIVE = 1 ] && { VERDICT=inconclusive; EXIT=2; }
[ $FAIL = 1 ] && { VERDICT=fail; EXIT=1; }
python3 -I - "$EVID" "$TASK" "$SHA" "$VERDICT" "$VERIFIER" "$TS" "$(rustc --version 2>/dev/null)" "$(cargo --version 2>/dev/null)" <<'PY'
import csv, json, sys
evid, task, sha, verdict, verifier, ts, rustc, cargo = sys.argv[1:9]
checks = [dict(zip(("name", "exit", "command"), r)) for r in csv.reader(open(f"{evid}/results.tsv"), delimiter="\t")]
json.dump(dict(task=task, commit=sha, verdict=verdict, verifier=verifier or None, utc=ts,
               rustc=rustc, cargo=cargo, checks=checks), open(f"{evid}/manifest.json", "w"), indent=2)
PY
echo "verdict=$VERDICT evidence=$EVID"
[ $EXIT -eq 0 ] || exit $EXIT

# --- ledger update only on full pass ------------------------------------------
if [ "$UPDATE" = 1 ]; then
  python3 -I - "$SPEC/tracking/status.csv" "$TASK" "$SHA" "$EVID" "$VERIFIER" <<'PY'
import csv, sys, datetime, io
path, task, sha, evid, verifier = sys.argv[1:6]
with open(path, newline="", encoding="utf-8") as f: raw = f.read()
bom = raw.startswith("﻿"); rdr = csv.DictReader(io.StringIO(raw.lstrip("﻿")))
rows = list(rdr); cols = rdr.fieldnames
for r in rows:
    if r["task_id"] == task and r["status"] == "review" and sha.startswith(r["commit_sha"]):
        r.update(status="verified", verified_by=f"gate:{verifier}",
                 updated_at=datetime.date.today().isoformat(),
                 evidence_ref=f"{r['evidence_ref']}; gate: {evid}".strip("; "),
                 note="verified by automated gate (ADR-014)")
        break
else: sys.exit("ledger row changed during run; not updated")
out = io.StringIO(); w = csv.DictWriter(out, cols, lineterminator="\n"); w.writeheader(); w.writerows(rows)
open(path, "w", newline="", encoding="utf-8").write(("﻿" if bom else "") + out.getvalue())
PY
  echo "ledger: $TASK -> verified (gate:$VERIFIER)"
fi
exit 0
