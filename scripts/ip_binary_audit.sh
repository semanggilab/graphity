#!/usr/bin/env bash
# IP-protection matrix path "static binary" (AGENTS.md section 8).
#
# Evidence-only audit of packaged release binaries: file identification,
# linked libraries, symbol-table surface, and string scans for build-host
# paths, credentials and embedded non-English prompt material. The script is
# strictly read-only over the archive contents; scoring is done in the
# owner-approved assessment artefact (docs/audit/ip-protection-assessment.md),
# never here.
#
# Usage: ip_binary_audit.sh <archive.tar.gz> <report-file>
set -euo pipefail

ARCHIVE="${1:?usage: ip_binary_audit.sh <archive.tar.gz> <report>}"
REPORT="${2:?usage: ip_binary_audit.sh <archive.tar.gz> <report>}"

command -v tar >/dev/null || { echo "tar is required" >&2; exit 1; }
command -v strings >/dev/null || { echo "strings is required" >&2; exit 1; }
command -v nm >/dev/null || { echo "nm is required" >&2; exit 1; }

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
tar -xzf "$ARCHIVE" -C "$TMP"
PKG="$(find "$TMP" -mindepth 1 -maxdepth 1 -type d | head -n1)"
ARCHIVE_SHA="$( (sha256sum "$ARCHIVE" 2>/dev/null || shasum -a 256 "$ARCHIVE") | awk '{print $1}')"

count_matches() { # <strings-file> <fixed-string>
    grep -F -c -- "$2" "$1" || true
}
sample_matches() { # <strings-file> <fixed-string> [limit]
    grep -F -- "$2" "$1" | head -n "${3:-5}" || true
}
cjk_strings() { # non-ASCII string inventory for prompt-material findings
    perl -CSD -ne 'print if /[\x{3040}-\x{30ff}\x{4e00}-\x{9fff}\x{ac00}-\x{d7af}]/' "$1"
}

{
    echo "# Graphity static-binary audit (evidence, no score)"
    echo "generated: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "archive: $(basename "$ARCHIVE")"
    echo "archive_sha256: $ARCHIVE_SHA"
    echo "tools: file=$(command -v file >/dev/null && echo present || echo missing) otool=$(command -v otool >/dev/null && echo present || echo absent) ldd=$(command -v ldd >/dev/null && echo present || echo absent) codesign=$(command -v codesign >/dev/null && echo present || echo absent)"

    for BIN in "$PKG"/bin/graphity "$PKG"/bin/graphity-mcp "$PKG"/libexec/graphity "$PKG"/libexec/graphity-mcp; do
        [ -f "$BIN" ] || continue
        NAME="${BIN#"$PKG"/}"
        echo
        echo "==================================================================="
        echo "== binary: $NAME"
        echo "-- file"
        file "$BIN"
        if command -v codesign >/dev/null 2>&1; then
            echo "-- codesign -dv (signing state)"
            codesign -dv "$BIN" 2>&1 | grep -Ev '^Executable|^Identifier|^Format' || true
        fi
        echo "-- linked libraries"
        if command -v otool >/dev/null 2>&1; then
            otool -L "$BIN"
            echo "-- PIE/__PAGEZERO size (ASLR)"
            otool -l "$BIN" | awk '/segname __PAGEZERO/{show=1} show&&/vmsize/{print; show=0}'
        elif command -v ldd >/dev/null 2>&1; then
            ldd "$BIN" 2>&1 || true
        fi
        echo "-- symbol table"
        if nm "$BIN" > "$TMP/nm.txt" 2> "$TMP/nm.err"; then
            echo "nm exit: 0, entries: $(wc -l < "$TMP/nm.txt" | tr -d ' ')"
            echo "first entries:"
            head -n 5 "$TMP/nm.txt" | sed 's/^/    /'
        else
            echo "nm exit: non-zero ($(head -n 1 "$TMP/nm.err"))"
        fi
        echo "-- string scans"
        strings -a "$BIN" > "$TMP/strings.txt"
        echo "total strings: $(wc -l < "$TMP/strings.txt" | tr -d ' ')"
        for PATTERN in '/Users/' '/home/' '/root/' '.cargo' 'rustc/' 'registry/src' 'BEGIN PRIVATE KEY' 'BEGIN RSA PRIVATE KEY' 'AKIA' 'ghp_' 'sk-ant' 'xoxb' 'password='; do
            printf '  %-22s count=%s\n' "$PATTERN" "$(count_matches "$TMP/strings.txt" "$PATTERN")"
            if [ "$(count_matches "$TMP/strings.txt" "$PATTERN")" -gt 0 ]; then
                echo "  samples:"
                sample_matches "$TMP/strings.txt" "$PATTERN" 5 | cut -c1-200 | sed 's/^/    /'
            fi
        done
        echo "  https:// URLs (top 12):"
        grep -oE 'https://[A-Za-z0-9._~/-]+' "$TMP/strings.txt" | sort -u | head -n 12 | sed 's/^/    /' || true
        echo "  CJK (Chinese/Japanese/Korean) strings: $(cjk_strings "$TMP/strings.txt" | wc -l | tr -d ' ')"
        cjk_strings "$TMP/strings.txt" | head -n 8 | cut -c1-160 | sed 's/^/    /'
    done
    echo
    echo "== end of audit"
} > "$REPORT"
echo "wrote $REPORT"
