//! `graphity graph --format svg` — T3.05 on-demand SVG export (R23).
//!
//! The SVG is a static, self-contained, script-free image of the curated
//! [`GraphViewModel`]: one rounded rect per node laid out on a deterministic
//! grid, one line per edge, XML-escaped labels, and a visible note whenever
//! the node cap truncated the view. Nothing renders unless the command is run
//! explicitly — ingest, update and watch never write an export file — and the
//! renderer never executes or fetches anything.

use graphity_engine::graph::GraphViewModel;

/// Labels are truncated before they reach the XML layer: layout must stay
/// readable and the escaped output bounded.
const MAX_LABEL_CHARS: usize = 40;

/// Escape XML attribute and text content: `<`, `>`, `&`, quotes. Applied to
/// every dynamic string before it enters the document.
pub fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => {
                // Control characters are not representable in XML 1.0.
                if c >= '\u{20}' || c == '\u{9}' || c == '\u{a}' {
                    out.push(c);
                } else {
                    out.push('?');
                }
            }
        }
    }
    out
}

/// ceil(sqrt(n)) without float casts: exact and clippy-quiet.
fn integer_sqrt_ceil(n: usize) -> usize {
    let mut guess = 1usize;
    while guess * guess < n {
        guess += 1;
    }
    guess
}

fn shorten(s: &str) -> String {
    s.chars().take(MAX_LABEL_CHARS).collect()
}

/// Render the view model as a bounded, escaped, deterministic SVG document.
pub fn render_svg(view: &GraphViewModel) -> String {
    let nodes = &view.nodes;
    let count = nodes.len();
    // Deterministic grid: ceil(sqrt(n)) columns.
    let cols: usize = integer_sqrt_ceil(count);
    let cell_w: f64 = 240.0;
    let cell_h: f64 = 80.0;
    let margin: f64 = 40.0;
    let rows = count.div_ceil(cols).max(1);
    let width = margin * 2.0 + (cols as f64) * cell_w;
    let height = margin * 2.0 + 40.0 + (rows as f64) * cell_h;

    let mut out = String::with_capacity(16 * 1024);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">"
    ));
    out.push('\n');
    out.push_str(&format!(
        "<title>Graphity graph export — {} nodes, {} edges (view: {})</title>\n",
        escape_xml(&count.to_string()),
        escape_xml(&view.edges.len().to_string()),
        escape_xml(&view.view.to_string()),
    ));

    // Node positions by id, then edges between surviving nodes only.
    let mut position = std::collections::HashMap::with_capacity(count);
    for (idx, node) in nodes.iter().enumerate() {
        let col = idx % cols;
        let row = idx / cols;
        let x = margin + col as f64 * cell_w;
        let y = margin + 40.0 + row as f64 * cell_h;
        position.insert(node.id.as_str(), (x, y));

        let label = shorten(node.label.as_str());
        let kind = shorten(&node.kind);
        let mut badge = String::new();
        if let Some(counts) = &view.evidence_counts {
            if let Some(c) = counts.iter().find(|c| c.node == node.id) {
                badge = format!(
                    "<text x=\"{}\" y=\"{}\" class=\"ev\">evidence: {}</text>\n",
                    escape_xml((x + 12.0).to_string().as_str()),
                    escape_xml((y + 60.0).to_string().as_str()),
                    escape_xml(&c.count.to_string()),
                );
            }
        }
        out.push_str(&format!(
            "<g class=\"node\"><rect x=\"{x}\" y=\"{y}\" width=\"216\" height=\"64\" rx=\"8\" />\n\
             <text x=\"{tx}\" y=\"{ty}\" class=\"label\">{label}</text>\n\
             <text x=\"{tx}\" y=\"{ky}\" class=\"kind\">{kind}</text>\n{badge}</g>\n",
            x = x + 12.0,
            y = y + 8.0,
            tx = x + 12.0,
            ty = y + 30.0,
            ky = y + 46.0,
            label = escape_xml(&label),
            kind = escape_xml(&kind),
            badge = badge,
        ));
    }
    for edge in &view.edges {
        let (Some(&(x1, y1)), Some(&(x2, y2))) =
            (position.get(edge.from.as_str()), position.get(edge.to.as_str()))
        else {
            continue; // endpoints truncated by the cap: never draw dangling lines
        };
        out.push_str(&format!(
            "<line x1=\"{x1}\" y1=\"{y1}\" x2=\"{x2}\" y2=\"{y2}\" class=\"edge\" data-kind=\"{kind}\" />\n",
            x1 = x1 + 108.0,
            y1 = y1 + 40.0,
            x2 = x2 + 108.0,
            y2 = y2 + 40.0,
            kind = escape_xml(&edge.kind),
        ));
    }

    // Visible truncation note: the viewer must show what was left out. The
    // engine records `graph_truncated` exactly when the node cap dropped
    // lower-priority nodes.
    if let Some(f) = view.findings.iter().find(|f| f.code == "graph_truncated") {
        out.push_str(&format!(
            "<text x=\"{x}\" y=\"{y}\" class=\"note\">{msg}</text>\n",
            x = escape_xml(margin.to_string().as_str()),
            y = escape_xml((margin + 16.0).to_string().as_str()),
            msg = escape_xml(&f.message),
        ));
    }

    out.push_str(
        "<style>rect{fill:none;stroke:currentColor}line{stroke:currentColor;stroke-opacity:0.35}\
         text{font-family:sans-serif;fill:currentColor}.kind{opacity:0.6}.note{font-weight:bold}\
         .ev{opacity:0.8}.label{font-weight:bold}</style>\n</svg>\n",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_xml_neutralises_markup_and_entities() {
        assert_eq!(escape_xml("<script>&\"'</script>"), "&lt;script&gt;&amp;&quot;&apos;&lt;/script&gt;");
        assert_eq!(escape_xml("plain text"), "plain text");
        // Control characters cannot appear raw in XML 1.0.
        assert_eq!(escape_xml("a\u{7}b"), "a?b");
    }
}
