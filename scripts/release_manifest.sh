#!/usr/bin/env bash
# T3.02 — release integrity manifest: SHA256SUMS over every artifact in the
# given directory, optionally signed.
#
# Signing is opportunistic and honest: minisign or gpg is used only when both
# the tool AND a usable key are present; otherwise the manifest is recorded as
# unsigned. Nothing is fabricated, nothing is uploaded.
#
# Usage: scripts/release_manifest.sh <artifact-dir>
set -euo pipefail

DIR="${1:?usage: release_manifest.sh <artifact-dir>}"
[ -d "$DIR" ] || { echo "not a directory: $DIR" >&2; exit 2; }

# Refuse to run against the repo itself by accident.
if [ -f "$DIR/Cargo.toml" ]; then
  echo "refusing to treat a source directory as an artifact directory" >&2
  exit 2
fi

(
  cd "$DIR"
  find . -maxdepth 1 -type f \
    ! -name SHA256SUMS ! -name 'SHA256SUMS.sig' ! -name 'SHA256SUMS.minisig' \
    -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
)
echo "wrote $DIR/SHA256SUMS ($(wc -l < "$DIR/SHA256SUMS") entries)"

# Detached signatures, best effort with real tools only.
if command -v minisign >/dev/null 2>&1 && [ -f "$HOME/.minisign/minisign.key" ]; then
  (cd "$DIR" && minisign -Sm SHA256SUMS) && echo "signed with minisign" && exit 0
  echo "minisign present but signing failed; manifest left unsigned" >&2
  exit 0
fi
if command -v gpg >/dev/null 2>&1 && gpg --list-secret-keys >/dev/null 2>&1; then
  (cd "$DIR" && gpg --batch --yes --detach-sign \
      --output SHA256SUMS.sig SHA256SUMS) \
    && echo "signed with gpg" && exit 0
  echo "gpg present but signing failed; manifest left unsigned" >&2
  exit 0
fi
echo "no signer tool or key available (minisign/gpg); manifest recorded as unsigned"
