#!/bin/sh
# Graphity installer for Linux (x86_64, aarch64) and macOS (Apple silicon / Intel).
#
#   curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/semanggilab/graphity/main/scripts/install.sh | sh -s -- v0.2.1
#
# Downloads the release archive for this platform from GitHub Releases, verifies
# its SHA-256 checksum, unpacks it into a versioned directory and links
# `graphity` and `graphity-mcp` into a bin directory. It never edits shell
# profiles, never needs root, and keeps runtime data (~/.graphity) out of the
# install directory. Review this script before piping it to a shell.
#
# Environment (all optional):
#   GRAPHITY_VERSION       release tag or version to install (default: latest)
#   GRAPHITY_INSTALL_DIR   versioned install root   (default: $HOME/.local/opt/graphity)
#   GRAPHITY_BIN_DIR       where the links go       (default: $HOME/.local/bin)
#   GRAPHITY_REPO          GitHub owner/name        (default: semanggilab/graphity)
#   GRAPHITY_DOWNLOAD_BASE override the release download base URL (testing)
#   GRAPHITY_LOCAL_DIST      install from a local directory mirroring the
#                            release layout (offline installs and CI)
#   GRAPHITY_FORCE=1       replace an existing, foreign `graphity` in the bin dir

set -eu

REPO="${GRAPHITY_REPO:-semanggilab/graphity}"
INSTALL_DIR="${GRAPHITY_INSTALL_DIR:-$HOME/.local/opt/graphity}"
BIN_DIR="${GRAPHITY_BIN_DIR:-$HOME/.local/bin}"
BASE="${GRAPHITY_DOWNLOAD_BASE:-https://github.com/$REPO/releases/download}"
VERSION="${1:-${GRAPHITY_VERSION:-latest}}"

say() { printf '%s\n' "$*"; }
die() { printf 'graphity-install: error: %s\n' "$*" >&2; exit 1; }

case "$VERSION" in
  -h | --help)
    sed -n '2,21p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'
    exit 0
    ;;
esac

command -v curl >/dev/null 2>&1 || die "curl is required"
command -v tar >/dev/null 2>&1 || die "tar is required"
[ -n "${HOME:-}" ] || die "HOME is not set"

# --- platform ---------------------------------------------------------------
os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
  Linux)
    case "$arch" in
      x86_64 | amd64) platform="linux-x86_64" ;;
      aarch64 | arm64) platform="linux-aarch64" ;;
      *) die "unsupported Linux architecture: $arch (supported: x86_64, aarch64)" ;;
    esac
    ;;
  Darwin) platform="macos-universal" ;;
  *) die "unsupported operating system: $os (supported: Linux, macOS)" ;;
esac

# --- version ----------------------------------------------------------------
if [ "$VERSION" = "latest" ]; then
  url="$(curl -fsSL -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest")" \
    || die "could not resolve the latest release of $REPO"
  VERSION="${url##*/}"
fi
case "$VERSION" in
  v[0-9]*) tag="$VERSION" ;;
  [0-9]*) tag="v$VERSION" ;;
  *) die "invalid version: $VERSION (expected e.g. v0.2.1)" ;;
esac
version="${tag#v}"
case "$version" in
  *[!0-9A-Za-z.+-]*) die "invalid version: $version" ;;
esac

package="graphity-$version-$platform"
archive="$package.tar.gz"

# --- checksum tool ----------------------------------------------------------
if command -v sha256sum >/dev/null 2>&1; then
  sha256() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
  sha256() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
  die "sha256sum or shasum is required to verify the download"
fi

tmp="$(mktemp -d "${TMPDIR:-/tmp}/graphity-install.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT INT TERM

# --- download + verify ------------------------------------------------------
# GRAPHITY_LOCAL_DIST installs from a local directory that mirrors the release
# layout (offline installs and CI validation); checksums are still verified.
say "Installing Graphity $tag ($platform)"
if [ -n "${GRAPHITY_LOCAL_DIST:-}" ]; then
  cp "$GRAPHITY_LOCAL_DIST/$tag/$archive" "$tmp/$archive" \
    || die "local dist has no $tag/$archive under $GRAPHITY_LOCAL_DIST"
  cp "$GRAPHITY_LOCAL_DIST/$tag/$archive.sha256" "$tmp/$archive.sha256" \
    || die "local dist has no $tag/$archive.sha256 under $GRAPHITY_LOCAL_DIST"
else
  curl -fsSL -o "$tmp/$archive" "$BASE/$tag/$archive" \
    || die "download failed: $BASE/$tag/$archive"
  curl -fsSL -o "$tmp/$archive.sha256" "$BASE/$tag/$archive.sha256" \
    || die "checksum download failed: $BASE/$tag/$archive.sha256"
fi

expected="$(cut -d ' ' -f 1 "$tmp/$archive.sha256" | head -n 1 | tr 'A-F' 'a-f')"
actual="$(sha256 "$tmp/$archive")"
[ -n "$expected" ] && [ "$expected" = "$actual" ] \
  || die "checksum mismatch for $archive (expected $expected, got $actual)"
say "Checksum OK ($actual)"

# --- unpack safely ----------------------------------------------------------
tar -tzf "$tmp/$archive" > "$tmp/list" || die "cannot read the archive"
if grep -E '^/|(^|/)\.\.(/|$)' "$tmp/list" >/dev/null; then
  die "archive contains absolute or parent-relative paths; refusing to extract"
fi
if grep -v -E "^$package(/|$)" "$tmp/list" >/dev/null; then
  die "archive contains entries outside $package/; refusing to extract"
fi
mkdir -p "$tmp/unpack"
tar -xzf "$tmp/$archive" -C "$tmp/unpack"
[ -x "$tmp/unpack/$package/bin/graphity" ] || die "archive has no bin/graphity"

# --- install (staged, then moved into place) --------------------------------
mkdir -p "$INSTALL_DIR" "$BIN_DIR"
dest="$INSTALL_DIR/$version"
if [ -e "$dest" ]; then
  mv "$dest" "$dest.old.$$"
fi
if mv "$tmp/unpack/$package" "$dest"; then
  # keep $dest.old.$$ until the new install passes its smoke test
  :
else
  [ -e "$dest.old.$$" ] && mv "$dest.old.$$" "$dest"
  die "could not install into $dest"
fi

for name in graphity graphity-mcp; do
  [ -x "$dest/bin/$name" ] || continue
  link="$BIN_DIR/$name"
  if [ -e "$link" ] || [ -L "$link" ]; then
    current="$(readlink "$link" 2>/dev/null || true)"
    case "$current" in
      "$INSTALL_DIR"/*) ;;
      *)
        [ "${GRAPHITY_FORCE:-0}" = "1" ] \
          || die "$link exists and is not managed by this installer; set GRAPHITY_FORCE=1 to replace it"
        ;;
    esac
    rm -f "$link"
  fi
  ln -s "$dest/bin/$name" "$link"
done

say "Installed: $dest"
if "$BIN_DIR/graphity" --version; then
  rm -rf "$dest.old.$$" 2>/dev/null || true
else
  if [ -e "$dest.old.$$" ]; then
    rm -rf "$dest"
    mv "$dest.old.$$" "$dest"
    say "Smoke test failed; the previous install was restored (rollback)."
  fi
  die "installed binary failed to run"
fi

case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *)
    say ""
    say "Add $BIN_DIR to your PATH, for example:"
    say "  export PATH=\"$BIN_DIR:\$PATH\""
    ;;
esac
say ""
say "Next: run 'graphity --help'. Runtime data lives in \$GRAPHITY_HOME (default ~/.graphity)."
