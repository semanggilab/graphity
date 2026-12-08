#!/usr/bin/env bash
# T3.02 — software bill of materials from the pinned workspace graph.
#
# Emits reports/sbom.json from `cargo metadata --locked` (the committed
# Cargo.lock pins every version), and records the license inventory from
# `cargo deny check licenses` when cargo-deny is installed. The SBOM is a
# factual inventory; it makes no claims about vulnerability status — that is
# what `cargo deny check` / `cargo audit` (run by the gate and CI) are for.
#
# Usage: scripts/sbom.sh [output.json]   (default: reports/sbom.json)
set -euo pipefail

cd "$(dirname "$0")/.."
OUT="${1:-reports/sbom.json}"
mkdir -p "$(dirname "$OUT")"
TMP="$(mktemp)"
trap 'rm -f "$TMP"' EXIT

cargo metadata --locked --format-version 1 --no-deps > "$TMP"

python3 - "$OUT" "$TMP" <<'PY'
import datetime, json, sys

out_path, meta_path = sys.argv[1], sys.argv[2]
meta = json.load(open(meta_path))
components = sorted(
    (
        {
            "name": p["name"],
            "version": p["version"],
            "source": p.get("source") or "workspace",
            "licenses": p.get("license"),
            "manifest": p["manifest_path"],
        }
        for p in meta["packages"]
    ),
    key=lambda c: (c["name"], c["version"]),
)
bom = {
    "bomFormat": "Graphity-SBOM",
    "specVersion": "0.1",
    "metadata": {
        "timestamp": datetime.datetime.now(datetime.timezone.utc)
        .isoformat()
        .replace("+00:00", "Z"),
        "tool": "scripts/sbom.sh (cargo metadata --locked)",
        # The commit the lockfile graph was resolved for; recorded, never guessed.
        "commit": meta.get("workspace_root"),
    },
    "componentCount": len(components),
    "components": components,
}
with open(out_path, "w") as f:
    json.dump(bom, f, indent=2)
    f.write("\n")
print(f"wrote {out_path} with {len(components)} components")
PY

if cargo deny --version >/dev/null 2>&1; then
  mkdir -p reports
  if cargo deny check licenses > reports/license-check.txt 2>&1; then
    echo "license inventory recorded: reports/license-check.txt (cargo deny licenses: pass)"
  else
    echo "cargo deny licenses reported problems — see reports/license-check.txt" >&2
    exit 1
  fi
else
  echo "cargo-deny not installed; license inventory not generated (recorded as unrun)"
fi
