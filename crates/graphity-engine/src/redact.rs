//! T3.02 — secret redaction for diagnostics (R20).
//!
//! Every text that leaves a Graphity process — CLI error chains, MCP tool
//! errors, external-provider failure messages — passes through [`redact`]
//! first. Redaction is mechanical and conservative: well-known credential
//! shapes (provider API keys, bearer tokens, AWS access keys, Slack tokens,
//! private-key blocks), credential-bearing URI authorities and
//! `password=…`-style assignments are replaced with [`REDACTED`]. The goal is
//! that a leaked log line cannot leak a credential; it is **not** a general
//! DLP engine and makes no claim of catching every secret shape.
//!
//! No regex dependency: all scanning is hand-rolled ASCII matching, which
//! keeps the supply chain tight (R20) and the behaviour fully unit-tested.

/// Replacement marker for every redacted span.
pub const REDACTED: &str = "[REDACTED]";
/// Inputs beyond this size are truncated before scanning: diagnostics are
/// never this large, and unbounded scanning is a DoS vector.
pub const MAX_REDACT_INPUT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redacted {
    pub text: String,
    pub findings: usize,
}

impl Redacted {
    /// The redacted text (convenience for call sites that ignore the count).
    pub fn as_str(&self) -> &str {
        &self.text
    }
}

/// Redact credential-shaped spans from `text`.
pub fn redact(text: &str) -> Redacted {
    let truncated: String = if text.len() > MAX_REDACT_INPUT_BYTES {
        text.chars().take(MAX_REDACT_INPUT_BYTES).collect()
    } else {
        text.to_string()
    };
    let mut spans = Vec::new();
    spans.extend(find_private_key_blocks(&truncated));
    spans.extend(find_prefixed_tokens(&truncated));
    spans.extend(find_bearer_tokens(&truncated));
    spans.extend(find_uri_credentials(&truncated));
    spans.extend(find_assignments(&truncated));
    // Merge overlapping spans into disjoint intervals, then replace from the
    // last interval backwards so earlier byte offsets stay valid.
    spans.sort_unstable_by_key(|s| s.start);
    let mut merged: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans {
        match merged.last_mut() {
            Some(last) if span.start <= last.end => {
                if span.end > last.end {
                    last.end = span.end;
                }
            }
            _ => merged.push(span),
        }
    }
    let mut out = truncated;
    let findings = merged.len();
    for span in merged.into_iter().rev() {
        out.replace_range(span.start..span.end, REDACTED);
    }
    Redacted {
        text: out,
        findings,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: usize,
    end: usize,
}

fn is_secret_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b'~')
}

/// ASCII-case-insensitive `find`.
fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let hay = hay.as_bytes();
    let needle = needle.as_bytes();
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    for i in 0..=hay.len() - needle.len() {
        if hay[i..i + needle.len()]
            .iter()
            .zip(needle)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            return Some(i);
        }
    }
    None
}

/// `-----BEGIN … PRIVATE KEY-----` through the matching `-----END … -----`
/// (or end of text; a truncated block is still not safe to print).
fn find_private_key_blocks(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let begin = "-----begin";
    let mut search_from = 0usize;
    while let Some(rel) = find_ci(&text[search_from..], begin) {
        let start = search_from + rel;
        let after_begin = start + begin.len();
        // Only treat it as a private key block when the header says so.
        let header_end = text[after_begin..]
            .find("-----")
            .map(|p| after_begin + p)
            .unwrap_or(after_begin);
        let header = text[after_begin..header_end].to_ascii_lowercase();
        if !header.contains("private key") {
            // Skip past this line to avoid rescanning the same header.
            search_from = text[start..]
                .find('\n')
                .map(|p| start + p + 1)
                .unwrap_or(text.len());
            continue;
        }
        let end_marker = "-----end";
        let end = find_ci(&text[after_begin..], end_marker)
            .map(|p| {
                let e = after_begin + p;
                // Consume through the end of the END line.
                text[e..]
                    .find('\n')
                    .map(|n| e + n + 1)
                    .unwrap_or(text.len())
            })
            .unwrap_or(text.len());
        spans.push(Span { start, end });
        search_from = end;
    }
    spans
}

/// Known provider token prefixes (GitHub, AWS access keys, Slack, OpenAI-style).
type PrefixRule<'a> = (&'a str, fn(u8) -> bool);

fn find_prefixed_tokens(text: &str) -> Vec<Span> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    // (prefix, body-character predicate); bodies are capped at 255 chars.
    let prefixes: [PrefixRule; 4] = [
        ("ghp_", |c| c.is_ascii_alphanumeric()),
        ("gho_", |c| c.is_ascii_alphanumeric()),
        ("github_pat_", |c| c.is_ascii_alphanumeric() || c == b'_'),
        ("xox", |c| {
            c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')
        }),
    ];
    for (prefix, body) in prefixes {
        let mut from = 0usize;
        while let Some(rel) = text[from..].find(prefix) {
            let start = from + rel;
            let body_start = start + prefix.len();
            let mut end = body_start;
            while end < bytes.len() && end - body_start < 255 && body(bytes[end]) {
                end += 1;
            }
            if end - body_start >= 10 {
                spans.push(Span { start, end });
            }
            from = end.max(start + prefix.len());
        }
    }
    // AWS access key id: AKIA + 16 uppercase alphanumerics.
    let mut from = 0usize;
    while let Some(rel) = text[from..].find("AKIA") {
        let start = from + rel;
        let body_start = start + 4;
        let mut end = body_start;
        while end < bytes.len()
            && end - body_start < 16
            && (bytes[end].is_ascii_uppercase() || bytes[end].is_ascii_digit())
        {
            end += 1;
        }
        if end - body_start == 16 {
            spans.push(Span { start, end });
        }
        from = start + 4;
    }
    // OpenAI-style keys: sk- or sk-proj- followed by a long token body.
    let mut from = 0usize;
    while let Some(rel) = text[from..].find("sk-") {
        let start = from + rel;
        let body_start = start + 3;
        let mut end = body_start;
        while end < bytes.len() && end - body_start < 200 && is_secret_char(bytes[end]) {
            end += 1;
        }
        if end - body_start >= 20 {
            spans.push(Span { start, end });
        }
        from = end.max(start + 3);
    }
    spans
}

/// `Bearer <token>` (and the quoted `"Bearer <token>"` form in headers).
fn find_bearer_tokens(text: &str) -> Vec<Span> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = find_ci(&text[from..], "bearer") {
        let word_start = from + rel;
        let mut i = word_start + "bearer".len();
        // Only a scheme-like occurrence: followed by whitespace/quote.
        if i >= bytes.len() || !(bytes[i] == b' ' || bytes[i] == b'"' || bytes[i] == b'\t') {
            from = word_start + "bearer".len();
            continue;
        }
        while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'"' || bytes[i] == b'\t') {
            i += 1;
        }
        let token_start = i;
        while i < bytes.len() && is_secret_char(bytes[i]) {
            i += 1;
        }
        if i - token_start >= 8 {
            spans.push(Span {
                start: word_start,
                end: i,
            });
        }
        from = i.max(word_start + "bearer".len());
    }
    spans
}

/// Credentials inside URI authorities: `scheme://user:password@host`.
fn find_uri_credentials(text: &str) -> Vec<Span> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut from = 0usize;
    while let Some(rel) = text[from..].find("://") {
        let scheme_start = from + rel;
        // Authority starts after `://`; find its end (first `/`, `?`, `#`,
        // whitespace or quote).
        let auth_start = scheme_start + 3;
        let mut auth_end = auth_start;
        while auth_end < bytes.len()
            && !matches!(
                bytes[auth_end],
                b'/' | b'?' | b'#' | b' ' | b'\t' | b'\n' | b'"' | b'\''
            )
        {
            auth_end += 1;
        }
        let authority = &text[auth_start..auth_end];
        if let Some(at) = authority.rfind('@') {
            // user:password@ — the password is the segment after the last
            // ':' *before* the '@' (a later colon belongs to host:port).
            if let Some(colon) = authority[..at].rfind(':') {
                let pw_start = auth_start + colon + 1;
                let pw_end = auth_start + at;
                if pw_end > pw_start {
                    spans.push(Span {
                        start: pw_start,
                        end: pw_end,
                    });
                }
            }
        }
        from = auth_end.max(scheme_start + 3);
    }
    spans
}

/// `password = value` style assignments (value consumed to end of line, with
/// surrounding quotes trimmed). Markers are matched ASCII-case-insensitively.
fn find_assignments(text: &str) -> Vec<Span> {
    let markers = [
        "password",
        "passwd",
        "pwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "api-key",
        "access_key",
        "client_secret",
        "private_key",
    ];
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    for marker in markers {
        let mut from = 0usize;
        while let Some(rel) = find_ci(&text[from..], marker) {
            let marker_start = from + rel;
            let marker_end = marker_start + marker.len();
            // Word boundary: the marker must not be the tail of a longer
            // identifier (e.g. `multitoken`), except for `-`/`_` separators.
            if marker_start > 0 {
                let prev = bytes[marker_start - 1];
                if prev.is_ascii_alphanumeric() {
                    from = marker_end;
                    continue;
                }
            }
            // Assignment separator within a short gap: `=`, `:` possibly with
            // spaces, or JSON `": "`.
            let mut i = marker_end;
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b'"') {
                i += 1;
            }
            if i >= bytes.len() || (bytes[i] != b'=' && bytes[i] != b':') {
                from = marker_end;
                continue;
            }
            i += 1;
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t' || bytes[i] == b'"') {
                i += 1;
            }
            let value_start = i;
            let line_end = bytes[value_start..]
                .iter()
                .position(|c| *c == b'\n' || *c == b'\r')
                .map(|p| value_start + p)
                .unwrap_or(bytes.len());
            // Trim trailing quotes/whitespace/JSON comma.
            let mut value_end = line_end;
            while value_end > value_start
                && matches!(bytes[value_end - 1], b'"' | b' ' | b'\t' | b',')
            {
                value_end -= 1;
            }
            if value_end > value_start {
                spans.push(Span {
                    start: value_start,
                    end: value_end,
                });
            }
            from = value_end.max(marker_end);
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_tokens_are_redacted() {
        let text = "key ghp_0123456789abcdefghijklmnopqrstuvwxyz0123456789abcd past";
        let out = redact(text);
        assert_eq!(out.findings, 1);
        assert!(out.text.contains(REDACTED), "{}", out.text);
        assert!(!out.text.contains("ghp_0123"));
        assert!(out.text.contains("key ") && out.text.contains(" past"));
    }

    #[test]
    fn aws_slack_and_openai_shapes_are_redacted() {
        let text = "AKIAIOSFODNN7EXAMPLE and xoxb-123456789-abcdefgh and sk-abcdefghijklmnopqrstuvwxyz012345";
        let out = redact(text);
        assert_eq!(out.findings, 3, "{}", out.text);
        assert!(!out.text.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(!out.text.contains("xoxb-123456789"));
        assert!(!out.text.contains("sk-abcdefghijklmnopqrst"));
    }

    #[test]
    fn bearer_tokens_and_assignments_are_redacted() {
        let text = "Authorization: Bearer abcdef0123456789abcdef\npassword = hunter2scape\n\"api_key\": \"z9y8x7w6v5u4t3s2r1q0\"\n";
        let out = redact(text);
        assert!(!out.text.contains("hunter2scape"), "{}", out.text);
        assert!(!out.text.contains("z9y8x7w6v5u4t3s2r1q0"), "{}", out.text);
        assert!(
            !out.text.contains("Bearer abcdef0123456789"),
            "{}",
            out.text
        );
        assert!(
            out.text.contains("password = "),
            "the marker stays, the value goes"
        );
    }

    #[test]
    fn uri_credentials_are_redacted_but_scheme_and_host_survive() {
        let text = "postgres://admin:s3cretPw@db.internal:5432/app";
        let out = redact(text);
        assert!(!out.text.contains("s3cretPw"), "{}", out.text);
        assert!(out.text.starts_with("postgres://admin:"), "{}", out.text);
        assert!(out.text.contains("@db.internal:5432/app"), "{}", out.text);
    }

    #[test]
    fn private_key_blocks_vanish_completely() {
        let text = "preamble\n-----BEGIN RSA PRIVATE KEY-----\nMIIB\nmore\n-----END RSA PRIVATE KEY-----\ntrail";
        let out = redact(text);
        assert_eq!(out.findings, 1);
        assert!(!out.text.contains("MIIB"), "{}", out.text);
        assert!(out.text.contains("preamble") && out.text.contains("trail"));
    }

    #[test]
    fn benign_text_is_untouched() {
        let text = "fn password_strength(name: &str) -> u32 { name.len() }\nhttps://example.com/docs\ntoken ring topology explained\n";
        let out = redact(text);
        assert_eq!(out.findings, 0, "{}", out.text);
        assert_eq!(out.text, text);
    }

    #[test]
    fn oversized_input_is_truncated_not_scanned_unbounded() {
        let long = "a".repeat(MAX_REDACT_INPUT_BYTES + 5000);
        let out = redact(&long);
        assert!(out.text.len() <= MAX_REDACT_INPUT_BYTES);
    }

    #[test]
    fn word_boundaries_do_not_swallow_identifiers() {
        let text = "let password_hint = \"visible\"; multitoken = 1;";
        let out = redact(text);
        // `password_hint` is a different identifier: `password` followed by
        // `_hint`, so no assignment value is consumed.
        assert!(out.text.contains("password_hint"), "{}", out.text);
        assert!(out.text.contains("visible"));
    }
}
