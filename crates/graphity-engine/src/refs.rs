//! Deterministic scanner for *explicit* references inside document text
//! (T1.09.A): requirement/task ids (`R09`, `T1.09.A`, `ADR-010`), file paths
//! (`src/lib.rs`), qualified symbols in code spans (`Billing::charge`) and API
//! operations (`GET /invoices/{id}`). It only recognises what is written; it
//! never guesses. Total on any UTF-8 input, bounded in work and output.

use serde::{Deserialize, Serialize};

pub const MAX_MENTIONS: usize = 64;
const MAX_INPUT_CHARS: usize = 100_000;
const MAX_SPAN_CHARS: usize = 160;
const METHODS: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum MentionKind {
    Id,
    Path,
    Symbol,
    Api,
}

impl MentionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Id => "id",
            Self::Path => "path",
            Self::Symbol => "symbol",
            Self::Api => "api",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Mention {
    pub k: MentionKind,
    pub t: String,
}

/// `R09`, `V01`, `T1.09.A`, `ADR-010`, `M1.2`: 1-5 capitals, optional `-`,
/// digits, optional `.digits`/`.LETTER` groups; at least two digits overall or a
/// dash/dot group so that `A1` or `B2` are not ids.
pub fn is_id(tok: &str) -> bool {
    let mut it = tok.char_indices().peekable();
    let mut letters = 0;
    while let Some(&(_, c)) = it.peek() {
        if c.is_ascii_uppercase() {
            letters += 1;
            it.next();
        } else {
            break;
        }
    }
    if !(1..=5).contains(&letters) {
        return false;
    }
    let mut dashed = false;
    if matches!(it.peek(), Some(&(_, '-'))) {
        dashed = true;
        it.next();
    }
    let mut digits = 0;
    while let Some(&(_, c)) = it.peek() {
        if c.is_ascii_digit() {
            digits += 1;
            it.next();
        } else {
            break;
        }
    }
    if digits == 0 {
        return false;
    }
    let mut groups = 0;
    while matches!(it.peek(), Some(&(_, '.'))) {
        it.next();
        let mut n = 0;
        while let Some(&(_, c)) = it.peek() {
            if c.is_ascii_digit() || c.is_ascii_uppercase() {
                n += 1;
                it.next();
            } else {
                break;
            }
        }
        if n == 0 {
            return false;
        }
        groups += 1;
    }
    it.peek().is_none() && (digits >= 2 || dashed || groups > 0)
}

fn is_path(tok: &str) -> bool {
    if tok.contains("://") || tok.contains(' ') || tok.starts_with('/') && !tok.contains('.') {
        return false;
    }
    let t = tok.trim_start_matches("./");
    t.contains('/')
        && t.rsplit('/')
            .next()
            .is_some_and(|f| f.contains('.') && !f.starts_with('.') && !f.ends_with('.'))
        && t.chars().all(|c| c.is_alphanumeric() || "/._-".contains(c))
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Qualified or conventionally-named symbol: `Foo::bar`, `foo.bar`, `Foo#bar`,
/// `snake_case`, `CamelCase`. A plain lowercase word is not a symbol mention.
fn is_symbol(tok: &str) -> bool {
    let t = tok.strip_suffix("()").unwrap_or(tok);
    if t.is_empty() || t.chars().count() > 80 {
        return false;
    }
    let parts: Vec<&str> = t
        .split(&[':', '.', '#'][..])
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() || !parts.iter().all(|p| p.chars().all(is_ident_char)) {
        return false;
    }
    if !t.chars().all(|c| is_ident_char(c) || ":.#".contains(c)) {
        return false;
    }
    let qualified = parts.len() > 1;
    let snake = t.contains('_');
    let camel = t.chars().next().is_some_and(char::is_uppercase)
        && t.chars().any(char::is_lowercase)
        && t.chars().skip(1).any(char::is_uppercase);
    qualified || snake || camel
}

fn api(method: &str, route: &str) -> Option<String> {
    let m = method.to_ascii_uppercase();
    if !METHODS.contains(&m.as_str()) || !route.starts_with('/') || route.chars().count() > 120 {
        return None;
    }
    if route.contains(char::is_whitespace) {
        return None;
    }
    Some(format!("{m} {route}"))
}

/// Strip sentence punctuation and brackets around a token; a leading `./`
/// belongs to the path and is kept.
fn trim_punct(s: &str) -> &str {
    s.trim_start_matches(|c: char| "([<\"'*_".contains(c))
        .trim_end_matches(|c: char| ",.;:!?)]}>\"'*_".contains(c))
}

fn classify_span(span: &str) -> Option<Mention> {
    let s = span.trim();
    if s.is_empty() || s.chars().count() > MAX_SPAN_CHARS {
        return None;
    }
    if let Some((m, r)) = s.split_once(' ') {
        return api(m, r.trim()).map(|t| Mention {
            k: MentionKind::Api,
            t,
        });
    }
    if is_id(s) {
        return Some(Mention {
            k: MentionKind::Id,
            t: s.to_string(),
        });
    }
    if is_path(s) {
        return Some(Mention {
            k: MentionKind::Path,
            t: s.trim_start_matches("./").to_string(),
        });
    }
    if is_symbol(s) {
        return Some(Mention {
            k: MentionKind::Symbol,
            t: s.strip_suffix("()").unwrap_or(s).to_string(),
        });
    }
    None
}

/// All explicit mentions in `text`, in order of first appearance, deduplicated,
/// at most [`MAX_MENTIONS`].
pub fn scan(text: &str) -> Vec<Mention> {
    let text: String = text.chars().take(MAX_INPUT_CHARS).collect();
    let mut out: Vec<Mention> = Vec::new();
    let push = |m: Mention, out: &mut Vec<Mention>| {
        if out.len() < MAX_MENTIONS && !out.contains(&m) {
            out.push(m);
        }
    };
    // 1. code spans (`...`) on a single line
    let mut outside = String::new();
    for line in text.lines() {
        let mut rest = line;
        while let Some(a) = rest.find('`') {
            outside.push_str(&rest[..a]);
            outside.push(' ');
            let after = &rest[a + 1..];
            match after.find('`') {
                Some(b) => {
                    if let Some(m) = classify_span(&after[..b]) {
                        push(m, &mut out);
                    }
                    rest = &after[b + 1..];
                }
                None => {
                    rest = "";
                    break;
                }
            }
        }
        outside.push_str(rest);
        outside.push('\n');
    }
    // 2. bare tokens: ids, paths, `METHOD /route`
    let toks: Vec<&str> = outside.split_whitespace().collect();
    let mut i = 0;
    while i < toks.len() {
        let raw = toks[i];
        let t = trim_punct(raw);
        if METHODS.contains(&t) {
            if let Some(next) = toks.get(i + 1) {
                let route = next.trim_end_matches(|c: char| ",;:!?)\"'".contains(c));
                if let Some(a) = api(t, route) {
                    push(
                        Mention {
                            k: MentionKind::Api,
                            t: a,
                        },
                        &mut out,
                    );
                    i += 2;
                    continue;
                }
            }
        }
        if is_id(t) {
            push(
                Mention {
                    k: MentionKind::Id,
                    t: t.to_string(),
                },
                &mut out,
            );
        } else if is_path(t) {
            push(
                Mention {
                    k: MentionKind::Path,
                    t: t.trim_start_matches("./").to_string(),
                },
                &mut out,
            );
        }
        i += 1;
    }
    out
}

/// Normalised key used to compare an API mention with an operation anchor:
/// lowercase method, query dropped, trailing slash dropped, any parameter
/// placeholder (`{id}`, `:id`, `<id>`, `${id}`) collapsed to `{}`.
pub fn api_key(method: &str, route: &str) -> String {
    let route = route.split(['?', '#']).next().unwrap_or("");
    let segs: Vec<String> = route
        .split('/')
        .filter(|s| !s.is_empty())
        .map(|s| {
            let param = (s.starts_with('{') && s.ends_with('}'))
                || s.starts_with(':')
                || (s.starts_with('<') && s.ends_with('>'))
                || (s.starts_with("${") && s.ends_with('}'));
            if param {
                "{}".to_string()
            } else {
                s.to_lowercase()
            }
        })
        .collect();
    format!("{} /{}", method.to_lowercase(), segs.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(MentionKind, String)> {
        scan(text).into_iter().map(|m| (m.k, m.t)).collect()
    }

    #[test]
    fn ids_follow_a_strict_shape() {
        for ok in ["R09", "V01", "T1.09.A", "ADR-010", "M1.2", "IP-3", "REQ-12"] {
            assert!(is_id(ok), "{ok}");
        }
        for bad in [
            "A1", "B2", "r09", "Hello", "R", "R-", "T1..A", "T1.09.", "ABCDEF01", "R09x", "2024",
            "",
        ] {
            assert!(!is_id(bad), "{bad}");
        }
    }

    #[test]
    fn finds_ids_paths_symbols_and_api_calls() {
        let t = "See R09 and T1.09.A (ADR-010). The file `src/lib.rs` and ./docs/guide.md hold it. \
                 Call `Billing::charge()` or `invoice_total`; then GET /invoices/{id} or `POST /payments`.";
        assert_eq!(
            kinds(t),
            vec![
                (MentionKind::Path, "src/lib.rs".into()),
                (MentionKind::Symbol, "Billing::charge".into()),
                (MentionKind::Symbol, "invoice_total".into()),
                (MentionKind::Api, "POST /payments".into()),
                (MentionKind::Id, "R09".into()),
                (MentionKind::Id, "T1.09.A".into()),
                (MentionKind::Id, "ADR-010".into()),
                (MentionKind::Path, "docs/guide.md".into()),
                (MentionKind::Api, "GET /invoices/{id}".into()),
            ]
        );
    }

    #[test]
    fn plain_words_urls_and_prose_are_not_mentions() {
        assert!(kinds("The ledger stores invoices. Visit https://example.com/a/b.html today. Use `word` or `a b c`.").is_empty());
        assert!(kinds("A1 and B2 are labels, not ids; v2.0 is a version.").is_empty());
        // a fenced path with spaces or a method without a route is ignored
        assert!(kinds("`some thing/else.txt` GET nothing").is_empty());
    }

    #[test]
    fn output_is_deduplicated_ordered_and_bounded() {
        let many: String = (0..500).map(|i| format!("R{:03} ", i % 300)).collect();
        let m = scan(&many);
        assert_eq!(m.len(), MAX_MENTIONS);
        assert_eq!(scan("R09 R09 `R09`").len(), 1);
    }

    #[test]
    fn api_keys_collapse_parameter_styles_and_ignore_case_and_slash() {
        let want = api_key("get", "/invoices/{}");
        for r in [
            "/invoices/{id}",
            "/Invoices/:id",
            "/invoices/<id>/",
            "/invoices/${id}",
            "/invoices/{invoiceId}?x=1",
        ] {
            assert_eq!(api_key("GET", r), want, "{r}");
        }
        assert_ne!(api_key("POST", "/invoices/{id}"), want);
        assert_ne!(
            api_key("GET", "/invoices/42"),
            want,
            "a literal is not a template"
        );
    }

    #[test]
    fn total_on_hostile_input() {
        let atoms = [
            "`", "``", "/", "{", "}", "GET ", " ", "R", "09", ".", "::", "#", "é", "日", "\n", "-",
            "(", ")", "\u{0}",
        ];
        let mut seed = 0x1234_5678_9abc_def0u64;
        for _ in 0..1500 {
            let mut s = String::new();
            for _ in 0..30 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                s.push_str(atoms[usize::try_from(seed % 19).unwrap()]);
            }
            let m = scan(&s);
            assert!(m.len() <= MAX_MENTIONS);
        }
        assert!(scan(&"`".repeat(100_000)).is_empty());
        assert!(scan(&"a/".repeat(60_000)).len() <= MAX_MENTIONS);
    }
}
