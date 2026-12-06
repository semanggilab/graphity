#!/usr/bin/env bash
# Build a local pilot bundle. Distribution and release require separate approval.
set -euo pipefail
if [ "$#" -ne 1 ]; then echo "usage: $0 <new-output-directory>" >&2; exit 64; fi
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"
if [ "$(uname -s)" != Linux ] || [ "$(uname -m)" != x86_64 ]; then
  echo 'this local packaging procedure has only been tested on Linux x86_64' >&2; exit 2
fi
git diff --quiet && git diff --cached --quiet || { echo 'tracked changes must be committed before packaging' >&2; exit 2; }
mkdir "$1"
OUT=$(cd "$1" && pwd)
cargo build --release --locked --workspace
TARGET=${CARGO_TARGET_DIR:-"$ROOT/target"}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$WORK/graphity-pilot/bin"
install -m 0755 "$TARGET/release/groundgraph" "$WORK/graphity-pilot/bin/groundgraph"
install -m 0755 "$TARGET/release/groundgraph-mcp" "$WORK/graphity-pilot/bin/groundgraph-mcp"
cp README.md LICENSE-MIT LICENSE-APACHE Cargo.lock "$WORK/graphity-pilot/"
{
  printf 'purpose=local pilot only; not a release\n'
  printf 'commit='; git rev-parse HEAD
  printf 'built_utc='; date -u +%FT%TZ
  printf 'rustc='; rustc --version
  printf 'platform='; uname -sm
  printf 'third_party_license_review=required before distribution\n'
  sha256sum "$TARGET/release/groundgraph" "$TARGET/release/groundgraph-mcp"
} > "$WORK/graphity-pilot/BUILD-INFO"
tar --sort=name --mtime='@0' --owner=0 --group=0 --numeric-owner -czf "$OUT/graphity-pilot-linux-x86_64.tar.gz" -C "$WORK" graphity-pilot
(cd "$OUT" && sha256sum graphity-pilot-linux-x86_64.tar.gz > graphity-pilot-linux-x86_64.tar.gz.sha256)
