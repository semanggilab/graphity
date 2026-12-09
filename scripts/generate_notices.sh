#!/bin/sh
# Generate THIRD_PARTY_NOTICES.md from `cargo metadata`: one sorted entry per
# third-party crate (name, version, license, homepage when declared). Run
# from anywhere; output lands in the repository root. Idempotent.
#
#   scripts/generate_notices.sh
set -eu
cd "$(dirname "$0")/.."

command -v cargo >/dev/null 2>&1 || { echo "cargo is required" >&2; exit 1; }
command -v python3 >/dev/null 2>&1 || { echo "python3 is required" >&2; exit 1; }

cargo metadata --format-version 1 --locked > /tmp/graphity-notices-metadata.json 2>/dev/null || \
  cargo metadata --format-version 1 > /tmp/graphity-notices-metadata.json

python3 - <<'PY'
import json

with open("/tmp/graphity-notices-metadata.json", encoding="utf-8") as f:
    meta = json.load(f)

workspace_members = set(meta.get("workspace_members", []))
rows = []
for pkg in meta.get("packages", []):
    if pkg["id"] in workspace_members:
        continue
    license_id = pkg.get("license") or "license unknown"
    homepage = pkg.get("homepage") or pkg.get("repository") or ""
    rows.append((pkg["name"].lower(), pkg["name"], pkg["version"], license_id, homepage))

rows.sort()
out = ["# Third-party notices", "",
       "Graphity (workspace crates) is dual-licensed under MIT OR Apache-2.0.",
       "This file lists the third-party crates distributed or linked with",
       "Graphity builds, with the license each crate declares in its manifest.",
       "Full license texts ship in the Cargo registry cache and upstream",
       "repositories; regenerate this file with `scripts/generate_notices.sh`.",
       ""]
for _, name, version, license_id, homepage in rows:
    line = f"- **{name} {version}** — {license_id}"
    if homepage:
        line += f" — {homepage}"
    out.append(line)
out.append("")

with open("THIRD_PARTY_NOTICES.md", "w", encoding="utf-8") as f:
    f.write("\n".join(out))
print(f"THIRD_PARTY_NOTICES.md: {len(rows)} third-party crates")
PY
rm -f /tmp/graphity-notices-metadata.json
