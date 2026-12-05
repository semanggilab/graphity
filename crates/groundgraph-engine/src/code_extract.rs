//! File-scoped adapter from the existing tree-sitter scans to Graphity batches.
use std::collections::BTreeMap;

use groundgraph_core::{ArtifactId, EdgeAssertion, EdgeKind, EdgeSource, Node, NodeKind};
use groundgraph_store::{FulltextRow, SourceBatch};

use crate::structured_extract::{content_hash, ExtractError, Limits};
use crate::treesitter::{self, LangSpec, TestKind};

fn spec(path: &str) -> Option<&'static LangSpec> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    if crate::typescript_treesitter::TSX_SPEC
        .extensions
        .contains(&ext.as_str())
    {
        return Some(&crate::typescript_treesitter::TSX_SPEC);
    }
    if crate::dart_treesitter::DART_SPEC
        .extensions
        .contains(&ext.as_str())
    {
        return Some(&crate::dart_treesitter::DART_SPEC);
    }
    treesitter::SUPPORTED_LANGUAGES
        .iter()
        .filter_map(|lang| treesitter::spec_for_language(lang))
        .find(|s| s.extensions.contains(&ext.as_str()))
}

pub(crate) fn supports(path: &str) -> bool {
    spec(path).is_some()
}

pub(crate) fn extract(
    source: &str,
    path: &str,
    bytes: &[u8],
    limits: &Limits,
) -> Result<SourceBatch, ExtractError> {
    let spec = spec(path).ok_or_else(|| ExtractError::Unsupported(path.into()))?;
    if bytes.len() > limits.max_bytes {
        return Err(ExtractError::TooLarge {
            size: bytes.len(),
            limit: limits.max_bytes,
        });
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ExtractError::NotUtf8)?;
    let scan = treesitter::extract(spec, text);
    if scan.parse_timed_out {
        return Err(ExtractError::Malformed {
            format: "code",
            reason: "parser timed out".into(),
        });
    }
    let file_id = ArtifactId::new(format!("file::{path}"));
    let mut file = Node::new(file_id.clone(), NodeKind::File);
    file.path = Some(path.into());
    file.name = path.rsplit('/').next().map(str::to_owned);
    file.source_file = Some(path.into());
    file.content_hash = Some(content_hash(bytes));
    file.indexer = Some("code_extract".into());
    let mut batch = SourceBatch {
        source_id: source.into(),
        relative_path: path.into(),
        nodes: vec![file],
        ..Default::default()
    };
    let mut occurrences = BTreeMap::<(String, &'static str), usize>::new();
    let symbols = scan
        .symbols
        .into_iter()
        .map(|s| {
            (
                s.kind,
                s.qualified_name,
                s.start_line,
                s.end_line,
                s.metadata,
                s.identity_signature,
            )
        })
        .chain(scan.tests.into_iter().map(|s| {
            (
                match s.kind {
                    TestKind::Case => NodeKind::TestCase,
                    TestKind::Group => NodeKind::TestGroup,
                },
                s.qualified_name,
                s.start_line,
                s.end_line,
                None,
                None,
            )
        }));
    for (kind, name, start, end, metadata, signature) in symbols {
        if batch.nodes.len().saturating_sub(1) >= limits.max_nodes {
            return Err(ExtractError::Malformed {
                format: "code",
                reason: "symbol limit reached; file remains stale".into(),
            });
        }
        let signature_hash = signature
            .as_ref()
            .map(|s| content_hash(s.as_bytes()))
            .unwrap_or_default();
        let ordinal = occurrences
            .entry((format!("{name}::{signature_hash}"), kind.as_str()))
            .or_default();
        if *ordinal != 0 {
            return Err(ExtractError::Malformed {
                format: "code",
                reason: format!("indistinguishable duplicate declaration: {name}"),
            });
        }
        let id = ArtifactId::new(format!(
            "code::{path}::{}::{}::{}::{}",
            kind.as_str(),
            name,
            signature_hash,
            *ordinal
        ));
        *ordinal += 1;
        let mut node = Node::new(id.clone(), kind);
        node.path = Some(path.into());
        node.name = Some(name.clone());
        node.stable_key = Some(name.clone());
        node.start_line = Some(start);
        node.end_line = Some(end.max(start));
        node.source_file = Some(path.into());
        node.indexer = Some("code_extract".into());
        node.metadata_json = metadata;
        batch.nodes.push(node);
        batch.edges.push(EdgeAssertion::declared(
            file_id.clone(),
            id.clone(),
            EdgeKind::Contains,
            EdgeSource::LanguageAdapter,
        ));
        let body = crate::fts_text::fts_tokens(&name).join(" ");
        if !body.is_empty() {
            batch.fulltext.push(FulltextRow {
                node_id: id.to_string(),
                body,
            });
        }
    }
    batch.nodes[0].metadata_json =
        Some(serde_json::json!({"format": spec.language_id, "truncated": false}).to_string());
    Ok(batch)
}
