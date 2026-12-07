//! PDF and Office extraction (T2.01, R13).
//!
//! Turns one PDF/DOCX/PPTX/XLSX file's bytes into the same bounded, typed
//! [`SourceBatch`] the text extractors produce, but with *location-aware*
//! anchors: PDF pages, DOCX heading sections and tables, PPTX slides, tables and
//! speaker notes, XLSX sheets and row-chunk cell ranges. Every node's `name`
//! carries a human-readable locator (so queries show it) and its metadata holds
//! a structured `anchor`.
//!
//! Safety properties: content is data, never executed (no macros, no external
//! relationships, no XML entity/DTD resolution, no embedded objects); inputs are
//! bounded by [`OfficeLimits`] (file size, ZIP entry count, per-part and total
//! decompressed bytes, pages, cells); encrypted or malformed files fail closed;
//! OCR is opt-in through an [`OcrProvider`] and OCR text is labelled
//! `provenance: "ocr"`; anything not extracted (pages without a text layer,
//! hidden sheets, truncation, table detection in PDF) is reported in the file
//! node's `coverage` so a partial result is never mistaken for a complete one.
//! Only the Graphity store writes graph data.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use groundgraph_core::{ArtifactId, EdgeSource};
use groundgraph_store::SourceBatch;
use quick_xml::events::Event;
use quick_xml::Reader;
use serde_json::{json, Value};

use crate::structured_extract::{slug, unique_anchor, Limits, Out};

/// Resource limits for one Office/PDF extraction (all enforced, none advisory).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfficeLimits {
    /// Max size of the container file itself.
    pub max_bytes: usize,
    /// Max pages extracted from one PDF (the rest are reported as not covered).
    pub max_pages: usize,
    /// Max ZIP entries in an Office container.
    pub max_entries: usize,
    /// Max decompressed bytes of any single XML part.
    pub max_part_bytes: usize,
    /// Max decompressed bytes summed over all parts read from one file.
    pub max_total_bytes: usize,
    /// Max spreadsheet cells kept per file.
    pub max_cells: usize,
    /// Max rows per spreadsheet row-chunk node.
    pub rows_per_chunk: usize,
}

impl Default for OfficeLimits {
    fn default() -> Self {
        Self {
            max_bytes: 32 * 1024 * 1024,
            max_pages: 500,
            max_entries: 4096,
            max_part_bytes: 32 * 1024 * 1024,
            max_total_bytes: 128 * 1024 * 1024,
            max_cells: 200_000,
            rows_per_chunk: 50,
        }
    }
}

/// Opt-in OCR for PDF pages that have no text layer. The provider receives the
/// whole PDF and a 1-based page number and returns that page's text. It is never
/// consulted unless the caller passes one (OCR is off by default); its output is
/// stored with `provenance: "ocr"` and no confidence claim.
pub trait OcrProvider: Send + Sync {
    fn name(&self) -> &str;
    fn recognize_page(&self, pdf: &[u8], page: u32) -> Result<String, String>;
}

/// Cloneable, optional OCR provider carried in ingest options (off by default).
#[derive(Clone, Default)]
pub struct OcrHandle(pub Option<std::sync::Arc<dyn OcrProvider>>);

impl std::fmt::Debug for OcrHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.0 {
            Some(p) => write!(f, "OcrHandle({})", p.name()),
            None => write!(f, "OcrHandle(off)"),
        }
    }
}

impl OcrHandle {
    /// Stable identity folded into the extractor fingerprint so that turning OCR
    /// on, off or changing the engine re-extracts affected PDFs.
    pub fn fingerprint(&self) -> String {
        self.0
            .as_ref()
            .map_or_else(|| "ocr=off".into(), |p| format!("ocr={}", p.name()))
    }
}

/// OCR through a bounded local worker command (stdin JSON, stdout JSON). The
/// request is `{"op":"ocr","page":N,"pdf_path":"<temp file>"}`; the reply is
/// `{"text":"..."}`. The PDF is written to a private temp file that is removed
/// afterwards; the worker runs with an empty environment, a hard timeout and an
/// output cap (see [`crate::command_provider::CommandProvider`]).
#[derive(Debug, Clone)]
pub struct CommandOcr {
    pub name: String,
    pub worker: crate::command_provider::CommandProvider,
    pub timeout: std::time::Duration,
}

impl OcrProvider for CommandOcr {
    fn name(&self) -> &str {
        &self.name
    }
    fn recognize_page(&self, pdf: &[u8], page: u32) -> Result<String, String> {
        use crate::semantic_adapter::SemanticProvider;
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = dir.path().join("document.pdf");
        std::fs::write(&path, pdf).map_err(|e| e.to_string())?;
        let req = json!({"op": "ocr", "page": page, "pdf_path": path.to_string_lossy()});
        let reply = self
            .worker
            .complete(&req.to_string(), self.timeout)
            .map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_str(&reply).map_err(|e| format!("bad worker JSON: {e}"))?;
        v.get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "worker reply has no `text` string".to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OfficeError {
    #[error("unsupported office/pdf format for `{0}`")]
    Unsupported(String),
    #[error("input is {size} bytes, over the {limit} byte limit")]
    TooLarge { size: usize, limit: usize },
    #[error("encrypted or password-protected {0} is not supported")]
    Encrypted(&'static str),
    #[error("malformed {format}: {reason}")]
    Malformed {
        format: &'static str,
        reason: String,
    },
    #[error("{format} exceeds a parser limit: {reason}")]
    LimitExceeded {
        format: &'static str,
        reason: String,
    },
}

fn malformed(format: &'static str, reason: impl Into<String>) -> OfficeError {
    OfficeError::Malformed {
        format,
        reason: reason.into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Pdf,
    Docx,
    Pptx,
    Xlsx,
}

impl Kind {
    fn of(path: &str) -> Option<Self> {
        let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
        Some(match ext.as_str() {
            "pdf" => Self::Pdf,
            "docx" => Self::Docx,
            "pptx" => Self::Pptx,
            "xlsx" => Self::Xlsx,
            _ => return None,
        })
    }
    fn name(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Docx => "docx",
            Self::Pptx => "pptx",
            Self::Xlsx => "xlsx",
        }
    }
}

/// True for the extensions this module extracts (by extension only; content is
/// never trusted to select an extractor).
pub fn supports(path: &str) -> bool {
    Kind::of(path).is_some()
}

/// Extract one PDF/Office file. `relative_path` is source-relative.
pub fn extract(
    source_id: &str,
    relative_path: &str,
    bytes: &[u8],
    limits: &Limits,
    office: &OfficeLimits,
    ocr: Option<&dyn OcrProvider>,
) -> Result<SourceBatch, OfficeError> {
    let kind =
        Kind::of(relative_path).ok_or_else(|| OfficeError::Unsupported(relative_path.into()))?;
    if bytes.len() > office.max_bytes {
        return Err(OfficeError::TooLarge {
            size: bytes.len(),
            limit: office.max_bytes,
        });
    }
    let mut out = Out::new(source_id, relative_path, *limits, EdgeSource::Filesystem);
    let coverage = match kind {
        Kind::Pdf => pdf(&mut out, bytes, office, ocr)?,
        Kind::Docx => docx(&mut out, bytes, office)?,
        Kind::Pptx => pptx(&mut out, bytes, office)?,
        Kind::Xlsx => xlsx(&mut out, bytes, office)?,
    };
    let meta = json!({"format": kind.name(), "coverage": coverage});
    Ok(out.finish_binary(bytes, meta))
}

// --------------------------------------------------------------------------
// XML helpers
// --------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum Xe {
    Open(String, Vec<(String, String)>),
    Close(String),
    Text(String),
}

fn local(name: &str) -> String {
    name.rsplit(':').next().unwrap_or("").to_string()
}

fn resolve_ref(r: &quick_xml::events::BytesRef<'_>) -> Option<String> {
    if let Ok(Some(c)) = r.resolve_char_ref() {
        return Some(c.to_string());
    }
    match &**r {
        "amp" => Some("&".into()),
        "lt" => Some("<".into()),
        "gt" => Some(">".into()),
        "quot" => Some("\"".into()),
        "apos" => Some("'".into()),
        // Custom/DTD entities are never expanded (no external fetch, no bombs).
        _ => None,
    }
}

/// Flatten an XML part into events. Entities other than the five predefined
/// ones and character references are dropped, DTDs are ignored, and the event
/// count is bounded.
fn xml_events(data: &[u8], format: &'static str) -> Result<Vec<Xe>, OfficeError> {
    const MAX_EVENTS: usize = 4_000_000;
    let mut reader = Reader::from_reader(data);
    let mut events = Vec::new();
    loop {
        if events.len() > MAX_EVENTS {
            return Err(OfficeError::LimitExceeded {
                format,
                reason: "too many XML events".into(),
            });
        }
        match reader.read_event() {
            Ok(Event::Start(e)) => events.push(Xe::Open(local(e.name().0), attrs(&e))),
            Ok(Event::Empty(e)) => {
                let n = local(e.name().0);
                events.push(Xe::Open(n.clone(), attrs(&e)));
                events.push(Xe::Close(n));
            }
            Ok(Event::End(e)) => events.push(Xe::Close(local(e.name().0))),
            Ok(Event::Text(t)) => {
                events.push(Xe::Text(t.to_string()));
            }
            Ok(Event::CData(t)) => {
                events.push(Xe::Text(t.to_string()));
            }
            Ok(Event::GeneralRef(r)) => {
                if let Some(s) = resolve_ref(&r) {
                    events.push(Xe::Text(s));
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(malformed(format, e.to_string())),
        }
    }
    Ok(events)
}

fn attrs(e: &quick_xml::events::BytesStart<'_>) -> Vec<(String, String)> {
    e.attributes()
        .flatten()
        .filter_map(|a| {
            let key = a.key.0.to_string();
            let val = a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()?
                .into_owned();
            Some((key, val))
        })
        .collect()
}

fn attr<'a>(a: &'a [(String, String)], name: &str) -> Option<&'a str> {
    a.iter()
        .find(|(k, _)| k == name || k.rsplit(':').next() == Some(name) && !k.contains("xmlns"))
        .map(|(_, v)| v.as_str())
}

/// Attribute whose *prefixed* name is exactly `key` (e.g. `r:id`).
fn attr_exact<'a>(a: &'a [(String, String)], key: &str) -> Option<&'a str> {
    a.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

// --------------------------------------------------------------------------
// ZIP container
// --------------------------------------------------------------------------

struct Container<'a> {
    zip: zip::ZipArchive<Cursor<&'a [u8]>>,
    format: &'static str,
    limits: OfficeLimits,
    total: usize,
}

impl<'a> Container<'a> {
    fn open(
        bytes: &'a [u8],
        format: &'static str,
        limits: OfficeLimits,
    ) -> Result<Self, OfficeError> {
        let zip = zip::ZipArchive::new(Cursor::new(bytes))
            .map_err(|e| malformed(format, format!("not a valid OOXML zip: {e}")))?;
        if zip.len() > limits.max_entries {
            return Err(OfficeError::LimitExceeded {
                format,
                reason: format!("{} zip entries (limit {})", zip.len(), limits.max_entries),
            });
        }
        Ok(Self {
            zip,
            format,
            limits,
            total: 0,
        })
    }

    fn names(&self) -> Vec<String> {
        self.zip
            .file_names()
            .flatten()
            .map(|n| n.into_owned())
            .collect()
    }

    /// Read one part with declared-size, real-size and cumulative limits.
    fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, OfficeError> {
        let (max_part, max_total) = (self.limits.max_part_bytes, self.limits.max_total_bytes);
        let format = self.format;
        let Ok(file) = self.zip.by_name(name) else {
            return Ok(None);
        };
        if file.encrypted() {
            return Err(OfficeError::Encrypted(format));
        }
        if usize::try_from(file.size()).map_or(true, |s| s > max_part) {
            return Err(OfficeError::LimitExceeded {
                format,
                reason: format!(
                    "part `{name}` declares {} bytes (limit {max_part})",
                    file.size()
                ),
            });
        }
        let mut buf = Vec::new();
        file.take(max_part as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|e| malformed(format, format!("cannot read `{name}`: {e}")))?;
        if buf.len() > max_part {
            return Err(OfficeError::LimitExceeded {
                format,
                reason: format!("part `{name}` exceeds {max_part} decompressed bytes"),
            });
        }
        self.total += buf.len();
        if self.total > max_total {
            return Err(OfficeError::LimitExceeded {
                format,
                reason: format!("decompressed total exceeds {max_total} bytes"),
            });
        }
        Ok(Some(buf))
    }

    fn events(&mut self, name: &str) -> Result<Option<Vec<Xe>>, OfficeError> {
        let format = self.format;
        match self.read(name)? {
            Some(b) => xml_events(&b, format).map(Some),
            None => Ok(None),
        }
    }
}

/// Parse `Relationship` elements into `Id -> (Type suffix, Target)`.
fn relationships(events: &[Xe]) -> BTreeMap<String, (String, String)> {
    let mut map = BTreeMap::new();
    for e in events {
        if let Xe::Open(n, a) = e {
            if n == "Relationship" {
                if let (Some(id), Some(target)) = (attr(a, "Id"), attr(a, "Target")) {
                    let ty = attr(a, "Type").unwrap_or("");
                    let ty = ty.rsplit('/').next().unwrap_or("").to_string();
                    // External targets are never followed.
                    if attr(a, "TargetMode") == Some("External") {
                        continue;
                    }
                    map.insert(id.to_string(), (ty, target.to_string()));
                }
            }
        }
    }
    map
}

fn resolve_target(base_dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if let Some(t) = target.strip_prefix('/') {
        t.split('/').collect()
    } else {
        base_dir
            .split('/')
            .filter(|s| !s.is_empty())
            .chain(target.split('/'))
            .collect()
    };
    let mut stack: Vec<&str> = Vec::new();
    for p in parts.drain(..) {
        match p {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            _ => stack.push(p),
        }
    }
    stack.join("/")
}

// --------------------------------------------------------------------------
// Shared table rendering
// --------------------------------------------------------------------------

fn clean(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn table_text(rows: &[Vec<String>]) -> String {
    rows.iter()
        .map(|r| r.join(" | "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn cols_of(rows: &[Vec<String>]) -> usize {
    rows.iter().map(Vec::len).max().unwrap_or(0)
}

#[allow(clippy::too_many_arguments)]
fn add_table(
    out: &mut Out<'_>,
    anchor: &str,
    label: &str,
    index: usize,
    parent: Option<&ArtifactId>,
    rows: &[Vec<String>],
    extra: Value,
    format: &str,
) {
    let mut meta = json!({
        "format": format,
        "anchor": {"kind": "table", "index": index, "rows": rows.len(), "cols": cols_of(rows)},
    });
    if let (Some(m), Some(x)) = (meta.as_object_mut(), extra.as_object()) {
        for (k, v) in x {
            m["anchor"][k] = v.clone();
        }
    }
    let name = format!("{label} (table {index}, {}x{})", rows.len(), cols_of(rows));
    out.add(anchor, &name, parent, None, &table_text(rows), meta);
}

// --------------------------------------------------------------------------
// PDF
// --------------------------------------------------------------------------

fn pdf(
    out: &mut Out<'_>,
    bytes: &[u8],
    office: &OfficeLimits,
    ocr: Option<&dyn OcrProvider>,
) -> Result<Value, OfficeError> {
    if !bytes.starts_with(b"%PDF-") {
        return Err(malformed("pdf", "missing %PDF- header"));
    }
    // A malformed PDF must produce a per-file error, never a panic.
    let parsed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        lopdf::Document::load_mem(bytes)
    }));
    let doc = match parsed {
        Ok(Ok(d)) => d,
        Ok(Err(e)) => return Err(malformed("pdf", e.to_string())),
        Err(_) => return Err(malformed("pdf", "parser aborted on malformed input")),
    };
    if doc.is_encrypted() {
        return Err(OfficeError::Encrypted("pdf"));
    }
    let pages: Vec<u32> = doc.get_pages().keys().copied().collect();
    let total_pages = pages.len();
    let mut with_text = 0usize;
    let mut ocr_pages: Vec<u32> = Vec::new();
    let mut needs_ocr: Vec<u32> = Vec::new();
    let mut failed: Vec<u32> = Vec::new();
    for &page in pages.iter().take(office.max_pages) {
        let extracted =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| doc.extract_text(&[page])));
        let text = match extracted {
            Ok(Ok(t)) => t.replace('\0', ""),
            _ => {
                failed.push(page);
                String::new()
            }
        };
        let text = text.trim().to_string();
        let (body, provenance) = if !text.is_empty() {
            with_text += 1;
            (text, "text-layer")
        } else if let Some(provider) = ocr {
            match provider.recognize_page(bytes, page) {
                Ok(t) if !t.trim().is_empty() => {
                    ocr_pages.push(page);
                    (t.trim().to_string(), "ocr")
                }
                _ => {
                    failed.push(page);
                    continue;
                }
            }
        } else {
            if !failed.contains(&page) {
                needs_ocr.push(page);
            }
            continue;
        };
        let mut meta = json!({
            "format": "pdf",
            "anchor": {"kind": "page", "page": page},
            "provenance": provenance,
        });
        if provenance == "ocr" {
            if let Some(p) = ocr {
                meta["ocr_engine"] = json!(p.name());
            }
            meta["ocr_note"] = json!("machine-recognized text; accuracy not measured");
        }
        out.add(
            &format!("page-{page}"),
            &format!("Page {page}"),
            None,
            None,
            &body,
            meta,
        );
    }
    let covered = with_text + ocr_pages.len();
    let skipped_pages = total_pages.saturating_sub(office.max_pages);
    Ok(json!({
        "pages_total": total_pages,
        "pages_with_text": with_text,
        "pages_ocr": ocr_pages,
        "pages_needing_ocr": needs_ocr,
        "pages_failed": failed,
        "pages_beyond_limit": skipped_pages,
        "ocr": if ocr.is_some() { "enabled" } else { "off" },
        "tables": "not_detected_for_pdf",
        "partial": covered < total_pages,
    }))
}

// --------------------------------------------------------------------------
// DOCX
// --------------------------------------------------------------------------

struct DocSection {
    level: usize,
    title: String,
    paras: Vec<String>,
    first: usize,
    last: usize,
    tables: Vec<Vec<Vec<String>>>,
}

fn heading_level(style: &str) -> Option<usize> {
    let s = style.to_ascii_lowercase().replace([' ', '-', '_'], "");
    if s == "title" {
        return Some(1);
    }
    let n = s.strip_prefix("heading")?;
    n.parse::<usize>().ok().filter(|n| (1..=9).contains(n))
}

fn docx(out: &mut Out<'_>, bytes: &[u8], office: &OfficeLimits) -> Result<Value, OfficeError> {
    let mut c = Container::open(bytes, "docx", *office)?;
    let events = c
        .events("word/document.xml")?
        .ok_or_else(|| malformed("docx", "missing word/document.xml"))?;
    // blocks: paragraphs (with optional heading level) and tables, in order
    let mut sections: Vec<DocSection> = vec![DocSection {
        level: 0,
        title: String::new(),
        paras: Vec::new(),
        first: 0,
        last: 0,
        tables: Vec::new(),
    }];
    let mut para_index = 0usize;
    let mut in_p = 0usize;
    let mut in_t = false;
    let mut text = String::new();
    let mut style: Option<String> = None;
    let mut table_depth = 0usize;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell: Vec<String> = Vec::new();
    for e in &events {
        match e {
            Xe::Open(n, a) => match n.as_str() {
                "tbl" => {
                    table_depth += 1;
                    if table_depth == 1 {
                        rows.clear();
                    }
                }
                "tr" if table_depth == 1 => row.clear(),
                "tc" if table_depth == 1 => cell.clear(),
                "p" => {
                    in_p += 1;
                    if in_p == 1 {
                        text.clear();
                        style = None;
                    }
                }
                "pStyle" if in_p == 1 => style = attr(a, "val").map(str::to_string),
                "t" if in_p > 0 => in_t = true,
                "tab" if in_p > 0 => text.push('\t'),
                "br" | "cr" if in_p > 0 => text.push('\n'),
                _ => {}
            },
            Xe::Text(t) if in_t => text.push_str(t),
            Xe::Close(n) => match n.as_str() {
                "t" => in_t = false,
                "p" => {
                    in_p = in_p.saturating_sub(1);
                    if in_p == 0 {
                        let para = clean(&text);
                        if table_depth > 0 {
                            if table_depth >= 1 && !para.is_empty() {
                                cell.push(para);
                            }
                        } else if !para.is_empty() {
                            para_index += 1;
                            match style.as_deref().and_then(heading_level) {
                                Some(level) => sections.push(DocSection {
                                    level,
                                    title: para,
                                    paras: Vec::new(),
                                    first: para_index,
                                    last: para_index,
                                    tables: Vec::new(),
                                }),
                                None => {
                                    let s = sections.last_mut().expect("preamble section exists");
                                    if s.paras.is_empty() && s.level == 0 {
                                        s.first = para_index;
                                    }
                                    s.last = para_index;
                                    s.paras.push(para);
                                }
                            }
                        }
                    }
                }
                "tc" if table_depth == 1 => row.push(cell.join(" ")),
                "tr" if table_depth == 1 => rows.push(std::mem::take(&mut row)),
                "tbl" => {
                    table_depth = table_depth.saturating_sub(1);
                    if table_depth == 0 && !rows.is_empty() {
                        let s = sections.last_mut().expect("preamble section exists");
                        s.tables.push(std::mem::take(&mut rows));
                    }
                }
                _ => {}
            },
            Xe::Text(_) => {}
        }
    }
    // Emit nested heading sections (same identity rules as Markdown headings).
    let mut stack: Vec<(usize, String, ArtifactId)> = Vec::new();
    let mut seen = BTreeMap::new();
    let mut table_no = 0usize;
    let (mut n_sections, mut n_tables) = (0usize, 0usize);
    for s in &sections {
        if s.level == 0 && s.paras.is_empty() && s.tables.is_empty() {
            continue;
        }
        let (title, this_slug, level) = if s.level == 0 {
            ("Preamble".to_string(), "preamble".to_string(), 1)
        } else {
            let sl = slug(&s.title);
            (
                s.title.clone(),
                if sl.is_empty() { "untitled".into() } else { sl },
                s.level,
            )
        };
        while stack.last().is_some_and(|(l, _, _)| *l >= level) {
            stack.pop();
        }
        let mut path: Vec<String> = stack.iter().map(|(_, sl, _)| sl.clone()).collect();
        path.push(this_slug.clone());
        let anchor = unique_anchor(&mut seen, &path.join("/"));
        let body = s.paras.join("\n");
        let meta = json!({
            "format": "docx",
            "level": level,
            "heading_path": path,
            "anchor": {"kind": "paragraphs", "start": s.first, "end": s.last},
        });
        let id = out.add(
            &anchor,
            &title,
            stack.last().map(|(_, _, id)| id),
            None,
            &body,
            meta,
        );
        let Some(id) = id else { break };
        n_sections += 1;
        for t in &s.tables {
            table_no += 1;
            add_table(
                out,
                &format!("{anchor}/table-{table_no}"),
                &title,
                table_no,
                Some(&id),
                t,
                json!({}),
                "docx",
            );
            n_tables += 1;
        }
        stack.push((level, this_slug, id));
    }
    Ok(json!({
        "sections": n_sections,
        "tables": n_tables,
        "paragraphs": para_index,
        "headers_footers_comments": "not_extracted",
        "partial": false,
    }))
}

// --------------------------------------------------------------------------
// PPTX
// --------------------------------------------------------------------------

#[derive(Default)]
struct Slide {
    title: String,
    body: Vec<String>,
    tables: Vec<Vec<Vec<String>>>,
    notes: Vec<String>,
}

/// Parse one slide or notes-slide part. Returns title, body paragraphs, tables.
fn slide_parts(events: &[Xe], notes: bool) -> Slide {
    let mut s = Slide::default();
    let (mut in_sp, mut shape_title, mut shape_body_ph) = (false, false, false);
    let mut shape_paras: Vec<String> = Vec::new();
    let (mut in_p, mut in_t) = (0usize, false);
    let mut text = String::new();
    let mut table_depth = 0usize;
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell: Vec<String> = Vec::new();
    for e in events {
        match e {
            Xe::Open(n, a) => match n.as_str() {
                "sp" if table_depth == 0 => {
                    in_sp = true;
                    shape_title = false;
                    shape_body_ph = false;
                    shape_paras.clear();
                }
                "ph" if in_sp => {
                    let ty = attr(a, "type").unwrap_or("");
                    shape_title = matches!(ty, "title" | "ctrTitle");
                    shape_body_ph = ty == "body";
                }
                "tbl" => {
                    table_depth += 1;
                    if table_depth == 1 {
                        rows.clear();
                    }
                }
                "tr" if table_depth == 1 => row.clear(),
                "tc" if table_depth == 1 => cell.clear(),
                "p" => {
                    in_p += 1;
                    if in_p == 1 {
                        text.clear();
                    }
                }
                "t" if in_p > 0 => in_t = true,
                "br" if in_p > 0 => text.push('\n'),
                _ => {}
            },
            Xe::Text(t) if in_t => text.push_str(t),
            Xe::Close(n) => match n.as_str() {
                "t" => in_t = false,
                "p" => {
                    in_p = in_p.saturating_sub(1);
                    if in_p == 0 {
                        let para = clean(&text);
                        if table_depth > 0 {
                            if !para.is_empty() {
                                cell.push(para);
                            }
                        } else if in_sp && !para.is_empty() {
                            shape_paras.push(para);
                        }
                    }
                }
                "tc" if table_depth == 1 => row.push(cell.join(" ")),
                "tr" if table_depth == 1 => rows.push(std::mem::take(&mut row)),
                "tbl" => {
                    table_depth = table_depth.saturating_sub(1);
                    if table_depth == 0 && !rows.is_empty() {
                        s.tables.push(std::mem::take(&mut rows));
                    }
                }
                "sp" if table_depth == 0 => {
                    in_sp = false;
                    if notes {
                        if shape_body_ph {
                            s.notes.append(&mut shape_paras);
                        }
                    } else if shape_title {
                        if s.title.is_empty() {
                            s.title = shape_paras.join(" ");
                        }
                        shape_paras.clear();
                    } else {
                        s.body.append(&mut shape_paras);
                    }
                }
                _ => {}
            },
            Xe::Text(_) => {}
        }
    }
    s
}

fn pptx(out: &mut Out<'_>, bytes: &[u8], office: &OfficeLimits) -> Result<Value, OfficeError> {
    let mut c = Container::open(bytes, "pptx", *office)?;
    // Order: presentation.xml slide list, falling back to numeric part names.
    let mut slide_parts_ordered: Vec<String> = Vec::new();
    if let (Some(pres), Some(rels)) = (
        c.events("ppt/presentation.xml")?,
        c.events("ppt/_rels/presentation.xml.rels")?,
    ) {
        let rels = relationships(&rels);
        for e in &pres {
            if let Xe::Open(n, a) = e {
                if n == "sldId" {
                    if let Some((_, target)) = attr_exact(a, "r:id").and_then(|id| rels.get(id)) {
                        slide_parts_ordered.push(resolve_target("ppt", target));
                    }
                }
            }
        }
    }
    let mut ordered_by = "presentation.xml";
    if slide_parts_ordered.is_empty() {
        ordered_by = "part-name";
        let mut names: Vec<(u32, String)> = c
            .names()
            .into_iter()
            .filter_map(|n| {
                let num = n
                    .strip_prefix("ppt/slides/slide")?
                    .strip_suffix(".xml")?
                    .parse::<u32>()
                    .ok()?;
                Some((num, n))
            })
            .collect();
        names.sort();
        slide_parts_ordered = names.into_iter().map(|(_, n)| n).collect();
    }
    if slide_parts_ordered.is_empty() {
        return Err(malformed("pptx", "no slides found"));
    }
    let mut n_tables = 0usize;
    let mut n_notes = 0usize;
    for (i, part) in slide_parts_ordered.iter().enumerate() {
        let number = i + 1;
        let events = c
            .events(part)?
            .ok_or_else(|| malformed("pptx", format!("slide part `{part}` is missing")))?;
        let mut slide = slide_parts(&events, false);
        // notes via the slide's relationships (internal targets only)
        let rel_part = format!(
            "{}/_rels/{}.rels",
            part.rsplit_once('/').map_or("", |(d, _)| d),
            part.rsplit('/').next().unwrap_or(part)
        );
        let mut notes_part = None;
        if let Some(rels) = c.events(&rel_part)? {
            for (ty, target) in relationships(&rels).values() {
                if ty == "notesSlide" {
                    notes_part = Some(resolve_target(
                        part.rsplit_once('/').map_or("", |(d, _)| d),
                        target,
                    ));
                }
            }
        }
        if let Some(np) = notes_part {
            if let Some(ev) = c.events(&np)? {
                slide.notes = slide_parts(&ev, true).notes;
            }
        }
        let title = if slide.title.is_empty() {
            format!("Slide {number}")
        } else {
            format!("Slide {number}: {}", slide.title)
        };
        let mut text = slide.title.clone();
        for b in &slide.body {
            text.push('\n');
            text.push_str(b);
        }
        let meta = json!({
            "format": "pptx",
            "anchor": {"kind": "slide", "slide": number, "part": part},
            "slide_title": slide.title,
        });
        let anchor = format!("slide-{number}");
        let Some(id) = out.add(&anchor, &title, None, None, &text, meta) else {
            break;
        };
        for (k, t) in slide.tables.iter().enumerate() {
            add_table(
                out,
                &format!("{anchor}/table-{}", k + 1),
                &title,
                k + 1,
                Some(&id),
                t,
                json!({"slide": number}),
                "pptx",
            );
            n_tables += 1;
        }
        if !slide.notes.is_empty() {
            n_notes += 1;
            out.add(
                &format!("{anchor}/notes"),
                &format!("Slide {number} notes"),
                Some(&id),
                None,
                &slide.notes.join("\n"),
                json!({"format": "pptx", "anchor": {"kind": "notes", "slide": number}}),
            );
        }
    }
    Ok(json!({
        "slides": slide_parts_ordered.len(),
        "tables": n_tables,
        "notes": n_notes,
        "slide_order_from": ordered_by,
        "images_charts_smartart": "not_extracted",
        "partial": false,
    }))
}

// --------------------------------------------------------------------------
// XLSX
// --------------------------------------------------------------------------

/// `A1` → (row, col), both 1-based. `None` for malformed references.
fn parse_ref(r: &str) -> Option<(u32, u32)> {
    let letters: String = r.chars().take_while(char::is_ascii_alphabetic).collect();
    let digits = &r[letters.len()..];
    if letters.is_empty() || letters.len() > 3 || digits.is_empty() {
        return None;
    }
    let col = letters
        .to_ascii_uppercase()
        .bytes()
        .try_fold(0u32, |acc, b| Some(acc * 26 + u32::from(b - b'A' + 1)))?;
    let row: u32 = digits.parse().ok()?;
    (row >= 1 && col >= 1).then_some((row, col))
}

fn col_letters(mut col: u32) -> String {
    let mut s = Vec::new();
    while col > 0 {
        col -= 1;
        s.push(b'A' + u8::try_from(col % 26).unwrap_or(0));
        col /= 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

fn shared_strings(events: &[Xe]) -> Vec<String> {
    let mut out = Vec::new();
    let (mut in_si, mut in_t, mut phonetic) = (false, false, 0usize);
    let mut cur = String::new();
    for e in events {
        match e {
            Xe::Open(n, _) => match n.as_str() {
                "si" => {
                    in_si = true;
                    cur.clear();
                }
                "rPh" => phonetic += 1,
                "t" if in_si && phonetic == 0 => in_t = true,
                _ => {}
            },
            Xe::Text(t) if in_t => cur.push_str(t),
            Xe::Close(n) => match n.as_str() {
                "t" => in_t = false,
                "rPh" => phonetic = phonetic.saturating_sub(1),
                "si" => {
                    in_si = false;
                    out.push(clean(&cur));
                }
                _ => {}
            },
            Xe::Text(_) => {}
        }
    }
    out
}

struct Sheet {
    name: String,
    hidden: bool,
    cells: BTreeMap<(u32, u32), String>,
    has_formulas: bool,
    truncated: bool,
}

fn read_sheet(
    events: &[Xe],
    shared: &[String],
    max_cells: usize,
    budget: &mut usize,
) -> (BTreeMap<(u32, u32), String>, bool, bool) {
    let mut cells = BTreeMap::new();
    let (mut formulas, mut truncated) = (false, false);
    let mut cur: Option<((u32, u32), String)> = None; // (pos, type)
    let (mut in_v, mut in_t, mut in_is) = (false, false, false);
    let mut val = String::new();
    for e in events {
        match e {
            Xe::Open(n, a) => match n.as_str() {
                "c" => {
                    cur = attr(a, "r")
                        .and_then(parse_ref)
                        .map(|p| (p, attr(a, "t").unwrap_or("n").to_string()));
                    if cur.is_none() {
                        // `r` is optional in SpreadsheetML; without an address we
                        // cannot anchor the cell, so report the sheet as partial.
                        truncated = true;
                    }
                    val.clear();
                }
                "v" if cur.is_some() => in_v = true,
                "is" if cur.is_some() => in_is = true,
                "t" if in_is => in_t = true,
                "f" if cur.is_some() => formulas = true,
                _ => {}
            },
            Xe::Text(t) if in_v || in_t => val.push_str(t),
            Xe::Close(n) => match n.as_str() {
                "v" => in_v = false,
                "t" => in_t = false,
                "is" => in_is = false,
                "c" => {
                    if let Some((pos, ty)) = cur.take() {
                        let text = match ty.as_str() {
                            "s" => val
                                .trim()
                                .parse::<usize>()
                                .ok()
                                .and_then(|i| shared.get(i).cloned())
                                .unwrap_or_default(),
                            "b" => if val.trim() == "1" { "TRUE" } else { "FALSE" }.to_string(),
                            _ => clean(&val),
                        };
                        if !text.is_empty() {
                            if cells.len() >= max_cells || *budget == 0 {
                                truncated = true;
                            } else {
                                *budget -= 1;
                                cells.insert(pos, text);
                            }
                        }
                    }
                }
                _ => {}
            },
            Xe::Text(_) => {}
        }
    }
    (cells, formulas, truncated)
}

fn xlsx(out: &mut Out<'_>, bytes: &[u8], office: &OfficeLimits) -> Result<Value, OfficeError> {
    let mut c = Container::open(bytes, "xlsx", *office)?;
    let wb = c
        .events("xl/workbook.xml")?
        .ok_or_else(|| malformed("xlsx", "missing xl/workbook.xml"))?;
    let rels = c
        .events("xl/_rels/workbook.xml.rels")?
        .map(|e| relationships(&e))
        .unwrap_or_default();
    let shared = c
        .events("xl/sharedStrings.xml")?
        .map(|e| shared_strings(&e))
        .unwrap_or_default();
    let mut sheets: Vec<(String, bool, String)> = Vec::new();
    for e in &wb {
        if let Xe::Open(n, a) = e {
            if n == "sheet" {
                let (Some(name), Some(rid)) = (attr(a, "name"), attr_exact(a, "r:id")) else {
                    continue;
                };
                if let Some((_, target)) = rels.get(rid) {
                    sheets.push((
                        name.to_string(),
                        attr(a, "state").is_some_and(|s| s != "visible"),
                        resolve_target("xl", target),
                    ));
                }
            }
        }
    }
    if sheets.is_empty() {
        return Err(malformed("xlsx", "no worksheets found"));
    }
    let mut budget = office.max_cells;
    let mut loaded: Vec<Sheet> = Vec::new();
    for (name, hidden, part) in sheets {
        let events = c
            .events(&part)?
            .ok_or_else(|| malformed("xlsx", format!("worksheet part `{part}` is missing")))?;
        let (cells, has_formulas, truncated) =
            read_sheet(&events, &shared, office.max_cells, &mut budget);
        loaded.push(Sheet {
            name,
            hidden,
            cells,
            has_formulas,
            truncated,
        });
    }
    let (mut total_cells, mut hidden_sheets, mut any_trunc) = (0usize, 0usize, false);
    let mut seen = BTreeMap::new();
    for sh in &loaded {
        total_cells += sh.cells.len();
        any_trunc |= sh.truncated;
        if sh.hidden {
            hidden_sheets += 1;
        }
        let sl = slug(&sh.name);
        let base = format!("sheet-{}", if sl.is_empty() { "untitled" } else { &sl });
        let anchor = unique_anchor(&mut seen, &base);
        let rows: Vec<u32> = {
            let mut r: Vec<u32> = sh.cells.keys().map(|(r, _)| *r).collect();
            r.dedup();
            r
        };
        let max_col = sh.cells.keys().map(|(_, c)| *c).max().unwrap_or(0);
        let range = match (rows.first(), rows.last()) {
            (Some(a), Some(b)) => format!("A{a}:{}{b}", col_letters(max_col)),
            _ => String::new(),
        };
        let header: String = rows
            .first()
            .map(|r| {
                sh.cells
                    .range((*r, 0)..=(*r, u32::MAX))
                    .map(|(_, v)| v.as_str())
                    .collect::<Vec<_>>()
                    .join(" | ")
            })
            .unwrap_or_default();
        let meta = json!({
            "format": "xlsx",
            "anchor": {"kind": "sheet", "sheet": sh.name, "range": range},
            "rows": rows.len(), "cols": max_col, "hidden": sh.hidden,
            "has_formulas": sh.has_formulas,
            "formulas_note": "cached values only; formulas are never evaluated",
            "truncated": sh.truncated,
        });
        let Some(id) = out.add(
            &anchor,
            &format!("Sheet {} {range}", sh.name),
            None,
            None,
            &format!("{} {header}", sh.name),
            meta,
        ) else {
            break;
        };
        for chunk in rows.chunks(office.rows_per_chunk.max(1)) {
            let (a, b) = (chunk[0], chunk[chunk.len() - 1]);
            let mut body = String::new();
            for r in chunk {
                let line: Vec<&str> = sh
                    .cells
                    .range((*r, 0)..=(*r, u32::MAX))
                    .map(|(_, v)| v.as_str())
                    .collect();
                body.push_str(&format!("{r}: {}\n", line.join(" | ")));
            }
            let cell_range = format!("A{a}:{}{b}", col_letters(max_col));
            let meta = json!({
                "format": "xlsx",
                "anchor": {"kind": "cell_range", "sheet": sh.name, "range": cell_range,
                           "first_row": a, "last_row": b},
            });
            if out
                .add(
                    &format!("{anchor}/rows-{a}-{b}"),
                    &format!("{}!{cell_range}", sh.name),
                    Some(&id),
                    None,
                    &body,
                    meta,
                )
                .is_none()
            {
                break;
            }
        }
    }
    Ok(json!({
        "sheets": loaded.len(),
        "hidden_sheets": hidden_sheets,
        "cells": total_cells,
        "formulas": "cached_values_only",
        "charts_pivots_macros": "not_extracted",
        "partial": any_trunc,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_only_the_office_and_pdf_extensions() {
        for ok in ["a.pdf", "a.docx", "a.pptx", "a.xlsx"] {
            assert!(supports(ok), "{ok}");
        }
        for bad in ["a.txt", "a.doc", "a", "docx"] {
            assert!(!supports(bad), "{bad}");
        }
    }

    #[test]
    fn resolve_target_normalizes_and_cannot_escape_the_package_root() {
        assert_eq!(resolve_target("word", "media/a.png"), "word/media/a.png");
        assert_eq!(resolve_target("word/sub", "../x.xml"), "word/x.xml");
        assert_eq!(resolve_target("word", "/xl/sheet1.xml"), "xl/sheet1.xml");
        assert_eq!(resolve_target("a", "./b//c"), "a/b/c");
        assert_eq!(resolve_target("a", "../../../etc/passwd"), "etc/passwd");
    }

    #[test]
    fn table_helpers_render_rows_and_count_columns() {
        let rows = vec![
            vec!["a".to_string(), "b".to_string()],
            vec!["c".to_string()],
        ];
        assert_eq!(table_text(&rows), "a | b\nc");
        assert_eq!(cols_of(&rows), 2);
        assert_eq!(cols_of(&[]), 0);
        assert_eq!(table_text(&[]), "");
        assert_eq!(clean("  a \n  b\t"), "a b");
    }

    #[test]
    fn heading_levels_follow_word_style_names() {
        assert_eq!(heading_level("Heading 1"), Some(1));
        assert_eq!(heading_level("heading-3"), Some(3));
        assert_eq!(heading_level("Title"), Some(1));
        assert_eq!(heading_level("Heading 10"), None);
        assert_eq!(heading_level("Heading 0"), None);
        assert_eq!(heading_level("Normal"), None);
    }

    #[test]
    fn cell_references_round_trip_and_reject_malformed_ones() {
        assert_eq!(parse_ref("A1"), Some((1, 1)));
        assert_eq!(parse_ref("b2"), Some((2, 2)));
        assert_eq!(parse_ref("AA10"), Some((10, 27)));
        assert_eq!(parse_ref("1A"), None);
        assert_eq!(parse_ref("A"), None);
        assert_eq!(parse_ref("A0"), None, "rows are 1-based");
        assert_eq!(parse_ref("ABCD1"), None, "more than three column letters");
        assert_eq!(col_letters(1), "A");
        assert_eq!(col_letters(26), "Z");
        assert_eq!(col_letters(27), "AA");
        for c in [1, 26, 27, 52, 702, 703] {
            let (_, col) = parse_ref(&format!("{}1", col_letters(c))).unwrap();
            assert_eq!(col, c);
        }
    }

    #[test]
    fn local_name_drops_the_xml_namespace_prefix() {
        assert_eq!(local("w:p"), "p");
        assert_eq!(local("p"), "p");
        assert_eq!(local("a:b:c"), "c");
    }
}
