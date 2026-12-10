#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 1 ]; then
  echo "usage: scripts/validate_macos_package.sh dist/graphity-<version>-macos-universal.tar.gz" >&2
  exit 2
fi

ARCHIVE="$1"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

# issues.md #80: refuse archives whose members use absolute paths or `..`
# components before extracting — bsdtar warns but still writes such members,
# letting a tampered upstream archive escape "$TMP".
if tar -tzf "$ARCHIVE" | grep -Eq '^/|(^|/)\.\.(/|$)'; then
  echo "error: archive contains absolute or parent-relative (..) member paths; refusing to extract" >&2
  exit 1
fi

tar -xzf "$ARCHIVE" -C "$TMP"

# A well-formed package has exactly one top-level directory. `find ... | head`
# silently picked the first of several; require exactly one so a multi-root
# (or traversal-padded) archive is rejected rather than mis-validated.
TOP_COUNT="$(find "$TMP" -mindepth 1 -maxdepth 1 -type d | wc -l | tr -d ' ')"
if [ "$TOP_COUNT" != "1" ]; then
  echo "error: archive must contain exactly one top-level directory, found $TOP_COUNT" >&2
  exit 1
fi
ROOT="$(find "$TMP" -mindepth 1 -maxdepth 1 -type d | head -n 1)"

test -x "$ROOT/bin/graphity"
test -x "$ROOT/libexec/graphity"
test -x "$ROOT/bin/graphity-mcp"
test -x "$ROOT/libexec/graphity-mcp"
test -f "$ROOT/tool/groundgraph_dart_analyzer/bin/groundgraph_dart_analyzer.dart"
test -f "$ROOT/tool/groundgraph_dart_analyzer/pubspec.yaml"
test -f "$ROOT/skills/graphity/SKILL.md"
test -f "$ROOT/skills/graphity/agents/openai.yaml"
REFERENCE_COUNT="$(find "$ROOT/skills/graphity/references" -name '*.md' | wc -l | tr -d ' ')"
if [ "$REFERENCE_COUNT" -lt 18 ]; then
  echo "error: skill must ship its reference modules (found $REFERENCE_COUNT, need 18)" >&2
  exit 1
fi
test -f "$ROOT/README.md"
test -f "$ROOT/README-AI-SKILL.md"

if find "$ROOT" -path "*/.dart_tool/*" -print -quit | grep -q .; then
  echo "error: package must not contain Dart cache files under .dart_tool" >&2
  exit 1
fi

lipo -info "$ROOT/libexec/graphity" | grep -q "x86_64"
lipo -info "$ROOT/libexec/graphity" | grep -q "arm64"
lipo -info "$ROOT/libexec/graphity-mcp" | grep -q "x86_64"
lipo -info "$ROOT/libexec/graphity-mcp" | grep -q "arm64"
"$ROOT/bin/graphity" --help >/dev/null
"$ROOT/bin/graphity-mcp" --help >/dev/null

echo "package is valid: $ARCHIVE"
