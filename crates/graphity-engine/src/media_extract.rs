//! Image, audio and video extraction (T2.02, R14).
//!
//! Without a worker this module records only what the file's own header proves
//! (format, pixel size, duration) and states, in the file node's `coverage`,
//! that nothing about the *content* was analysed. With an explicit, consented
//! worker it adds:
//!
//! * images: grounded **regions** (`bbox` in pixels, validated against the
//!   image size) carrying worker-reported text/labels;
//! * audio and video: timestamped **transcript segments** (`start_ms`/`end_ms`,
//!   validated against the probed duration when it is known).
//!
//! Everything a worker says is a *candidate* (`claim_status: "candidate"`,
//! `provenance: "vision-worker"` / `"transcription-worker"`): it is never
//! promoted to a fact, ungrounded or out-of-range items are rejected and counted,
//! and unsupported inferences are not made: a video transcript says nothing
//! about frames (`video_frames: "not_analyzed"`), and an image region says
//! nothing beyond what the worker reported. Content is data, never instructions.
//! Only the Graphity store writes graph data.

use std::sync::Arc;

use groundgraph_core::{ArtifactId, EdgeSource};
use groundgraph_store::SourceBatch;
use serde_json::{json, Value};

use crate::structured_extract::{Limits, Out};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Audio,
    Video,
}

impl MediaKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
        }
    }
}

/// Media kind by file extension (content is never sniffed to choose a path).
pub fn kind_of(path: &str) -> Option<MediaKind> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => MediaKind::Image,
        "wav" | "mp3" | "m4a" | "flac" | "ogg" | "opus" => MediaKind::Audio,
        "mp4" | "mov" | "m4v" | "mkv" | "webm" => MediaKind::Video,
        _ => return None,
    })
}

pub fn supports(path: &str) -> bool {
    kind_of(path).is_some()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaLimits {
    pub max_bytes: usize,
    pub max_regions: usize,
    pub max_segments: usize,
    /// Max characters kept from one region/segment text.
    pub max_text_chars: usize,
}

impl Default for MediaLimits {
    fn default() -> Self {
        Self {
            max_bytes: 64 * 1024 * 1024,
            max_regions: 200,
            max_segments: 5000,
            max_text_chars: 4000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaOp {
    Vision,
    Transcribe,
}

impl MediaOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Vision => "vision",
            Self::Transcribe => "transcribe",
        }
    }
}

/// What the file's own header proves.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaInfo {
    pub format: &'static str,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<u64>,
}

/// A vision or transcription worker. It receives a private temp file path and
/// the probed facts and returns the raw JSON reply; the reply is validated here.
pub trait MediaWorker: Send + Sync {
    fn name(&self) -> &str;
    fn analyze(
        &self,
        op: MediaOp,
        path: &std::path::Path,
        info: &MediaInfo,
    ) -> Result<String, String>;
}

/// Worker plus the workspace's explicit consent to send media to it.
#[derive(Clone, Default)]
pub struct MediaPolicy {
    pub worker: Option<Arc<dyn MediaWorker>>,
    /// Explicit consent to analyse content. Without it no worker is ever called.
    pub consent: bool,
}

impl std::fmt::Debug for MediaPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "MediaPolicy(worker={}, consent={})",
            self.worker.as_ref().map_or("none", |w| w.name()),
            self.consent
        )
    }
}

impl MediaPolicy {
    /// Folded into the extractor fingerprint so changing the worker or consent
    /// re-extracts media files.
    pub fn fingerprint(&self) -> String {
        match &self.worker {
            Some(w) => format!("media={}:consent={}", w.name(), self.consent),
            None => "media=off".into(),
        }
    }
}

/// Media analysis through a bounded local worker command (stdin JSON → stdout
/// JSON). Request: `{"op","kind","path","format","width","height","duration_ms"}`.
#[derive(Debug, Clone)]
pub struct CommandMediaWorker {
    pub name: String,
    pub worker: crate::command_provider::CommandProvider,
    pub timeout: std::time::Duration,
}

impl MediaWorker for CommandMediaWorker {
    fn name(&self) -> &str {
        &self.name
    }
    fn analyze(
        &self,
        op: MediaOp,
        path: &std::path::Path,
        info: &MediaInfo,
    ) -> Result<String, String> {
        use crate::semantic_adapter::SemanticProvider;
        let req = json!({
            "op": op.as_str(), "path": path.to_string_lossy(), "format": info.format,
            "width": info.width, "height": info.height, "duration_ms": info.duration_ms,
        });
        self.worker
            .complete(&req.to_string(), self.timeout)
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    #[error("unsupported media format for `{0}`")]
    Unsupported(String),
    #[error("input is {size} bytes, over the {limit} byte limit")]
    TooLarge { size: usize, limit: usize },
    #[error("malformed {format}: {reason}")]
    Malformed {
        format: &'static str,
        reason: String,
    },
    #[error("media worker failed: {0}")]
    Worker(String),
}

// --------------------------------------------------------------------------
// Header probing (bounded, panic-free: only `get`/checked reads)
// --------------------------------------------------------------------------

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}
fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn probe_png(b: &[u8]) -> Option<MediaInfo> {
    if b.get(..8)? != b"\x89PNG\r\n\x1a\n" || b.get(12..16)? != b"IHDR" {
        return None;
    }
    Some(MediaInfo {
        format: "png",
        width: be32(b, 16),
        height: be32(b, 20),
        duration_ms: None,
    })
}

fn probe_jpeg(b: &[u8]) -> Option<MediaInfo> {
    if b.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut i = 2usize;
    for _ in 0..4096 {
        if *b.get(i)? != 0xFF {
            return None;
        }
        let marker = *b.get(i + 1)?;
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if matches!(marker, 0xD8 | 0x01 | 0xD0..=0xD7) {
            i += 2;
            continue;
        }
        let len = usize::from(be16(b, i + 2)?);
        if matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            return Some(MediaInfo {
                format: "jpeg",
                height: be16(b, i + 5).map(u32::from),
                width: be16(b, i + 7).map(u32::from),
                duration_ms: None,
            });
        }
        if len < 2 {
            return None;
        }
        i += 2 + len;
    }
    None
}

fn probe_gif(b: &[u8]) -> Option<MediaInfo> {
    let h = b.get(..6)?;
    if h != b"GIF87a" && h != b"GIF89a" {
        return None;
    }
    Some(MediaInfo {
        format: "gif",
        width: le16(b, 6).map(u32::from),
        height: le16(b, 8).map(u32::from),
        duration_ms: None,
    })
}

fn probe_bmp(b: &[u8]) -> Option<MediaInfo> {
    if b.get(..2)? != b"BM" {
        return None;
    }
    let w = i32::from_le_bytes(b.get(18..22)?.try_into().ok()?);
    let h = i32::from_le_bytes(b.get(22..26)?.try_into().ok()?);
    Some(MediaInfo {
        format: "bmp",
        width: u32::try_from(w).ok(),
        height: Some(h.unsigned_abs()),
        duration_ms: None,
    })
}

fn probe_webp(b: &[u8]) -> Option<MediaInfo> {
    if b.get(..4)? != b"RIFF" || b.get(8..12)? != b"WEBP" {
        return None;
    }
    let (w, h) = match b.get(12..16)? {
        b"VP8X" => {
            let w = u32::from_le_bytes([*b.get(24)?, *b.get(25)?, *b.get(26)?, 0]) + 1;
            let h = u32::from_le_bytes([*b.get(27)?, *b.get(28)?, *b.get(29)?, 0]) + 1;
            (Some(w), Some(h))
        }
        b"VP8 " => (
            le16(b, 26).map(|v| u32::from(v & 0x3fff)),
            le16(b, 28).map(|v| u32::from(v & 0x3fff)),
        ),
        _ => (None, None),
    };
    Some(MediaInfo {
        format: "webp",
        width: w,
        height: h,
        duration_ms: None,
    })
}

fn probe_wav(b: &[u8]) -> Option<MediaInfo> {
    if b.get(..4)? != b"RIFF" || b.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut byte_rate, mut data_len) = (None, None);
    let mut i = 12usize;
    for _ in 0..256 {
        let (Some(id), Some(len)) = (b.get(i..i + 4), le32(b, i + 4)) else {
            break;
        };
        let len = len as usize;
        match id {
            b"fmt " => byte_rate = le32(b, i + 16),
            b"data" => {
                data_len = Some(len.min(b.len().saturating_sub(i + 8)));
                break;
            }
            _ => {}
        }
        i = i.checked_add(8)?.checked_add(len)?.checked_add(len & 1)?;
    }
    let duration_ms = match (byte_rate, data_len) {
        (Some(r), Some(d)) if r > 0 => Some(d as u64 * 1000 / u64::from(r)),
        _ => None,
    };
    Some(MediaInfo {
        format: "wav",
        width: None,
        height: None,
        duration_ms,
    })
}

/// ISO base media (MP4/MOV/M4A): duration from `moov/mvhd`.
fn probe_isobmff(b: &[u8], ext: &str) -> Option<MediaInfo> {
    if b.get(4..8)? != b"ftyp" && !matches!(ext, "mov") {
        return None;
    }
    let mut duration_ms = None;
    let (mut i, mut end) = (0usize, b.len());
    let mut in_moov = false;
    for _ in 0..512 {
        if i + 8 > end {
            break;
        }
        let size = be32(b, i)? as usize;
        let ty = b.get(i + 4..i + 8)?;
        let (hdr, size) = if size == 1 {
            (
                16,
                usize::try_from(u64::from_be_bytes(b.get(i + 8..i + 16)?.try_into().ok()?)).ok()?,
            )
        } else if size == 0 {
            (8, end - i)
        } else {
            (8, size)
        };
        if size < hdr || i.checked_add(size).is_none_or(|e| e > end) {
            break;
        }
        match ty {
            b"moov" if !in_moov => {
                in_moov = true;
                end = i + size;
                i += hdr;
                continue;
            }
            b"mvhd" if in_moov => {
                let v = *b.get(i + hdr)?;
                let (ts, dur) = if v == 1 {
                    (
                        be32(b, i + hdr + 20)?,
                        u64::from_be_bytes(b.get(i + hdr + 24..i + hdr + 32)?.try_into().ok()?),
                    )
                } else {
                    (be32(b, i + hdr + 12)?, u64::from(be32(b, i + hdr + 16)?))
                };
                if ts > 0 {
                    duration_ms = Some(dur.saturating_mul(1000) / u64::from(ts));
                }
                break;
            }
            _ => {}
        }
        i += size;
    }
    Some(MediaInfo {
        format: if matches!(ext, "m4a") { "m4a" } else { "mp4" },
        width: None,
        height: None,
        duration_ms,
    })
}

fn probe(path: &str, bytes: &[u8]) -> Result<MediaInfo, MediaError> {
    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    let bad = |format: &'static str| MediaError::Malformed {
        format,
        reason: "header does not match the file extension".into(),
    };
    match ext.as_str() {
        "png" => probe_png(bytes).ok_or_else(|| bad("png")),
        "jpg" | "jpeg" => probe_jpeg(bytes).ok_or_else(|| bad("jpeg")),
        "gif" => probe_gif(bytes).ok_or_else(|| bad("gif")),
        "bmp" => probe_bmp(bytes).ok_or_else(|| bad("bmp")),
        "webp" => probe_webp(bytes).ok_or_else(|| bad("webp")),
        "wav" => probe_wav(bytes).ok_or_else(|| bad("wav")),
        "mp4" | "mov" | "m4v" | "m4a" => probe_isobmff(bytes, &ext).ok_or_else(|| bad("mp4")),
        // Container recognised by extension only; the header proves nothing.
        _ => Ok(MediaInfo {
            format: match ext.as_str() {
                "mp3" => "mp3",
                "flac" => "flac",
                "ogg" => "ogg",
                "opus" => "opus",
                "mkv" => "mkv",
                _ => "webm",
            },
            ..MediaInfo::default()
        }),
    }
}

// --------------------------------------------------------------------------
// Worker output validation
// --------------------------------------------------------------------------

fn trunc(s: &str, max: usize) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

pub fn hms(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

struct Region {
    bbox: [u32; 4],
    kind: String,
    label: String,
    text: String,
}

fn parse_regions(
    reply: &str,
    info: &MediaInfo,
    limits: &MediaLimits,
) -> Result<(Vec<Region>, usize), MediaError> {
    let v: Value = serde_json::from_str(reply)
        .map_err(|e| MediaError::Worker(format!("reply is not JSON: {e}")))?;
    let items = v
        .get("regions")
        .and_then(Value::as_array)
        .ok_or_else(|| MediaError::Worker("reply has no `regions` array".into()))?;
    let (mut out, mut rejected) = (Vec::new(), 0usize);
    for it in items {
        let bbox: Option<Vec<u64>> = it
            .get("bbox")
            .and_then(Value::as_array)
            .filter(|a| a.len() == 4)
            .and_then(|a| a.iter().map(Value::as_u64).collect());
        let ok = bbox.as_ref().and_then(|b| {
            let (x, y, w, h) = (b[0], b[1], b[2], b[3]);
            let (iw, ih) = (u64::from(info.width?), u64::from(info.height?));
            (w > 0
                && h > 0
                && x.checked_add(w).is_some_and(|r| r <= iw)
                && y.checked_add(h).is_some_and(|b| b <= ih))
            .then(|| [x, y, w, h].map(|n| u32::try_from(n).unwrap_or(u32::MAX)))
        });
        let Some(bbox) = ok else {
            rejected += 1;
            continue;
        };
        if out.len() >= limits.max_regions {
            rejected += 1;
            continue;
        }
        let s = |k: &str| {
            trunc(
                it.get(k).and_then(Value::as_str).unwrap_or(""),
                limits.max_text_chars,
            )
        };
        let (label, text) = (s("label"), s("text"));
        if label.is_empty() && text.is_empty() {
            rejected += 1;
            continue;
        }
        let kind = match it.get("kind").and_then(Value::as_str) {
            Some(k @ ("text" | "diagram_node" | "diagram_edge" | "object")) => k.to_string(),
            _ => "other".to_string(),
        };
        out.push(Region {
            bbox,
            kind,
            label,
            text,
        });
    }
    Ok((out, rejected))
}

struct Segment {
    start: u64,
    end: u64,
    text: String,
    speaker: Option<String>,
}

fn parse_segments(
    reply: &str,
    info: &MediaInfo,
    limits: &MediaLimits,
) -> Result<(Vec<Segment>, usize, Option<String>), MediaError> {
    let v: Value = serde_json::from_str(reply)
        .map_err(|e| MediaError::Worker(format!("reply is not JSON: {e}")))?;
    let items = v
        .get("segments")
        .and_then(Value::as_array)
        .ok_or_else(|| MediaError::Worker("reply has no `segments` array".into()))?;
    let language = v
        .get("language")
        .and_then(Value::as_str)
        .map(|s| trunc(s, 16));
    let (mut out, mut rejected) = (Vec::new(), 0usize);
    for it in items {
        let (Some(start), Some(end)) = (
            it.get("start_ms").and_then(Value::as_u64),
            it.get("end_ms").and_then(Value::as_u64),
        ) else {
            rejected += 1;
            continue;
        };
        let in_range = info
            .duration_ms
            .is_none_or(|d| end <= d.saturating_add(1000));
        let text = trunc(
            it.get("text").and_then(Value::as_str).unwrap_or(""),
            limits.max_text_chars,
        );
        if start >= end || !in_range || text.is_empty() || out.len() >= limits.max_segments {
            rejected += 1;
            continue;
        }
        out.push(Segment {
            start,
            end,
            text,
            speaker: it
                .get("speaker")
                .and_then(Value::as_str)
                .map(|s| trunc(s, 64)),
        });
    }
    out.sort_by_key(|s| (s.start, s.end));
    Ok((out, rejected, language))
}

// --------------------------------------------------------------------------
// Extraction
// --------------------------------------------------------------------------

/// Extract one image/audio/video file. `relative_path` is source-relative.
pub fn extract(
    source_id: &str,
    relative_path: &str,
    bytes: &[u8],
    limits: &Limits,
    media: &MediaLimits,
    policy: &MediaPolicy,
) -> Result<SourceBatch, MediaError> {
    let kind =
        kind_of(relative_path).ok_or_else(|| MediaError::Unsupported(relative_path.into()))?;
    if bytes.len() > media.max_bytes {
        return Err(MediaError::TooLarge {
            size: bytes.len(),
            limit: media.max_bytes,
        });
    }
    let info = probe(relative_path, bytes)?;
    let mut out = Out::new(source_id, relative_path, *limits, EdgeSource::Filesystem);
    let mut coverage = json!({
        "kind": kind.as_str(),
        "content_analyzed": false,
        "consent": if policy.worker.is_none() { "not_required" } else if policy.consent { "given" } else { "not_given" },
        "claims": "candidate_only",
    });
    let worker = policy.worker.as_ref().filter(|_| policy.consent);
    let op = if kind == MediaKind::Image {
        MediaOp::Vision
    } else {
        MediaOp::Transcribe
    };
    match kind {
        MediaKind::Image => coverage["text_in_image"] = json!("not_extracted"),
        MediaKind::Audio => coverage["transcription"] = json!("none"),
        MediaKind::Video => {
            coverage["transcription"] = json!("none");
            coverage["video_frames"] = json!("not_analyzed");
        }
    }
    if let Some(worker) = worker {
        let dir = tempfile::tempdir().map_err(|e| MediaError::Worker(e.to_string()))?;
        let ext = relative_path.rsplit('.').next().unwrap_or("bin");
        let path = dir.path().join(format!("media.{ext}"));
        std::fs::write(&path, bytes).map_err(|e| MediaError::Worker(e.to_string()))?;
        let reply = worker
            .analyze(op, &path, &info)
            .map_err(MediaError::Worker)?;
        coverage["content_analyzed"] = json!(true);
        coverage["worker"] = json!(worker.name());
        match op {
            MediaOp::Vision => {
                let (regions, rejected) = parse_regions(&reply, &info, media)?;
                coverage["text_in_image"] = json!("worker_reported");
                coverage["regions"] = json!(regions.len());
                coverage["regions_rejected"] = json!(rejected);
                for (i, r) in regions.iter().enumerate() {
                    let n = i + 1;
                    let [x, y, w, h] = r.bbox;
                    let body = format!("{} {}", r.label, r.text);
                    let meta = json!({
                        "format": info.format,
                        "anchor": {"kind": "region", "unit": "px", "bbox": [x, y, w, h],
                                   "image": {"width": info.width, "height": info.height}},
                        "region_kind": r.kind, "label": r.label,
                        "provenance": "vision-worker", "claim_status": "candidate",
                    });
                    if out
                        .add(
                            &format!("region-{n}"),
                            &format!("Region {n} ({x},{y} {w}x{h})"),
                            None,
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
            MediaOp::Transcribe => {
                let (segs, rejected, language) = parse_segments(&reply, &info, media)?;
                coverage["transcription"] = json!("worker");
                coverage["segments"] = json!(segs.len());
                coverage["segments_rejected"] = json!(rejected);
                coverage["language"] = json!(language);
                if info.duration_ms.is_none() {
                    coverage["duration_verified"] = json!(false);
                }
                let parent: Option<ArtifactId> = None;
                for (i, s) in segs.iter().enumerate() {
                    let n = i + 1;
                    let meta = json!({
                        "format": info.format,
                        "anchor": {"kind": "time_range", "start_ms": s.start, "end_ms": s.end},
                        "speaker": s.speaker,
                        "provenance": "transcription-worker", "claim_status": "candidate",
                    });
                    if out
                        .add(
                            &format!("seg-{n}"),
                            &format!("{}–{}", hms(s.start), hms(s.end)),
                            parent.as_ref(),
                            None,
                            &s.text,
                            meta,
                        )
                        .is_none()
                    {
                        break;
                    }
                }
            }
        }
    }
    coverage["partial"] = json!(!coverage["content_analyzed"].as_bool().unwrap_or(false));
    let meta = json!({
        "format": info.format,
        "media": {"width": info.width, "height": info.height, "duration_ms": info.duration_ms},
        "coverage": coverage,
    });
    Ok(out.finish_binary(bytes, meta))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_is_chosen_by_extension_only_and_case_insensitively() {
        assert_eq!(kind_of("a/b/photo.PNG"), Some(MediaKind::Image));
        assert_eq!(kind_of("clip.mp4"), Some(MediaKind::Video));
        assert_eq!(kind_of("talk.flac"), Some(MediaKind::Audio));
        assert_eq!(kind_of("notes.txt"), None);
        assert_eq!(kind_of("png"), None, "no extension, no kind");
        assert!(supports("x.webm") && !supports("x.pdf"));
        assert_eq!(MediaKind::Audio.as_str(), "audio");
    }

    #[test]
    fn integer_readers_are_bounds_checked() {
        let b = [0x00, 0x00, 0x01, 0x02, 0x03];
        assert_eq!(be32(&b, 0), Some(0x0000_0102));
        assert_eq!(le32(&b, 1), Some(0x0302_0100));
        assert_eq!(be16(&b, 3), Some(0x0203));
        assert_eq!(le16(&b, 3), Some(0x0302));
        assert_eq!(be32(&b, 2), None, "runs past the end");
        assert_eq!(le16(&b, 4), None);
        assert_eq!(be32(&b, usize::MAX), None, "offset overflow is not a panic");
    }

    #[test]
    fn png_probe_reads_dimensions_and_rejects_bad_signatures() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&640u32.to_be_bytes());
        png.extend_from_slice(&480u32.to_be_bytes());
        let info = probe_png(&png).expect("valid header");
        assert_eq!((info.width, info.height), (Some(640), Some(480)));
        assert_eq!(info.duration_ms, None);

        assert!(probe_png(&png[..10]).is_none(), "truncated");
        let mut bad = png.clone();
        bad[0] = 0;
        assert!(probe_png(&bad).is_none(), "bad signature");
    }

    #[test]
    fn hms_formats_timestamps_and_does_not_overflow() {
        assert_eq!(hms(0), "00:00:00.000");
        assert_eq!(hms(61_001), "00:01:01.001");
        assert_eq!(hms(3_600_000 + 2 * 60_000 + 3_004), "01:02:03.004");
        let _ = hms(u64::MAX);
    }

    #[test]
    fn trunc_collapses_whitespace_and_bounds_characters() {
        assert_eq!(trunc("  a \n b\t c ", 100), "a b c");
        assert_eq!(trunc("abcdef", 3), "abc");
        assert_eq!(trunc("é世界x", 2), "é世", "counts chars, not bytes");
        assert_eq!(trunc("", 5), "");
    }
}
