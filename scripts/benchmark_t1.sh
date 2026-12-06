#!/usr/bin/env bash
# Synthetic T1 baseline; outputs raw samples, not a release or speedup claim.
set -euo pipefail
if [ "$#" -ne 2 ]; then echo "usage: $0 <groundgraph-binary> <new-output-directory>" >&2; exit 64; fi
BIN=$(realpath "$1")
[ -x "$BIN" ] || { echo 'binary must be executable' >&2; exit 2; }
mkdir "$2"
OUT=$(cd "$2" && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
export GRAPHITY_HOME="$WORK/home"
mkdir "$WORK/docs"
for i in $(seq -w 0 119); do printf '# Document %s\n\nneedle%s synthetic section\n' "$i" "$i" > "$WORK/docs/doc-$i.md"; done
"$BIN" workspace create bench > "$OUT/workspace.log"
"$BIN" source add --workspace bench --name docs --path "$WORK/docs" --kind documentation > "$OUT/source.log"
{
  printf 'utc=%s\n' "$(date -u +%FT%TZ)"
  printf 'binary_sha256='; sha256sum "$BIN"
  printf 'machine='; uname -a
  printf 'fixture_files='; find "$WORK/docs" -type f | wc -l
  printf 'fixture_bytes='; find "$WORK/docs" -type f -printf '%s\n' | awk '{n+=$1} END {print n+0}'
  printf 'model=none\n'
} > "$OUT/environment.txt"
measure() {
  local label=$1 start end
  start=$(date +%s%N)
  "$BIN" ingest --workspace bench --source docs --mode structural --json > "$OUT/$label.json" &
  local pid=$!
  (
    while [ -r "/proc/$pid/status" ]; do
      awk '/^VmHWM:/ {print $2}' "/proc/$pid/status" 2>/dev/null || true
      sleep 0.01
    done
  ) > "$OUT/$label.rss-samples-kib" &
  local sampler=$!
  wait "$pid"
  wait "$sampler"
  sort -n "$OUT/$label.rss-samples-kib" | tail -1 > "$OUT/$label.rss-observed-kib"
  end=$(date +%s%N)
  printf '%s\t%s\n' "$label" "$(( (end-start)/1000000 ))" >> "$OUT/updates-ms.tsv"
  grep -q '"model_calls":0' "$OUT/$label.json"
}
measure cold
measure noop
printf '\nA changed section.\n' >> "$WORK/docs/doc-000.md"
measure one-file-section
for i in $(seq -f '%03g' 0 99); do printf '\nupdated\n' >> "$WORK/docs/doc-$i.md"; done
measure hundred-files
rm "$WORK/docs/doc-119.md"
measure deletion
mv "$WORK/docs/doc-118.md" "$WORK/docs/renamed.md"
measure rename
for i in $(seq 1 30); do
  start=$(date +%s%N)
  "$BIN" query --workspace bench --max-depth 0 --verify-freshness needle000 > /dev/null
  end=$(date +%s%N)
  printf '%s\n' "$(( (end-start)/1000000 ))" >> "$OUT/query-ms.txt"
done
sort -n "$OUT/query-ms.txt" > "$OUT/query-sorted-ms.txt"
{
  printf 'rss_method=sampled /proc VmHWM; lower bound if process exits before last sample\n'
  printf 'query_samples=30\n'
  printf 'query_p50_ms='; sed -n '15p' "$OUT/query-sorted-ms.txt"
  printf 'query_p95_ms='; sed -n '29p' "$OUT/query-sorted-ms.txt"
  printf 'graph_files_bytes='; find "$GRAPHITY_HOME" -type f -printf '%s\n' | awk '{n+=$1} END {print n+0}'
  printf 'cache_and_wal_included_in_graph_files_bytes=yes\n'
  printf 'comparison_with_other_engines=not_run\n'
  printf 'threshold_calibration=not_set\n'
} > "$OUT/summary.txt"
