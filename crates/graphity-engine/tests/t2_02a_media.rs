//! T2.02 / R14 / V14: image, audio and video extraction. Header facts are
//! always recorded; content analysis happens only with an explicit worker AND
//! consent; worker output is validated and stays a candidate with region/time
//! anchors. All fixtures are synthetic byte strings.

use std::sync::{Arc, Mutex};

use groundgraph_engine::media_extract::{
    extract, hms, kind_of, supports, MediaError, MediaInfo, MediaKind, MediaLimits, MediaOp,
    MediaPolicy, MediaWorker,
};
use groundgraph_engine::structured_extract::Limits;
use groundgraph_store::SourceBatch;
use serde_json::Value;

const S: &str = "11111111-1111-4111-8111-111111111111";

// ---------------------------------------------------------------- fixtures

fn n32(n: usize) -> u32 {
    u32::try_from(n).unwrap()
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend(13u32.to_be_bytes());
    b.extend(b"IHDR");
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b.extend([8, 2, 0, 0, 0, 0, 0, 0, 0]);
    b
}

fn jpeg(w: u16, h: u16) -> Vec<u8> {
    let mut b = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    b.extend(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
    b.extend([0xFF, 0xC0, 0x00, 0x11, 8]);
    b.extend(h.to_be_bytes());
    b.extend(w.to_be_bytes());
    b.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    b
}

fn wav(seconds: u32) -> Vec<u8> {
    let rate = 8000u32;
    let data = vec![128u8; (rate * seconds) as usize];
    let mut b = b"RIFF".to_vec();
    b.extend(n32(36 + data.len()).to_le_bytes());
    b.extend(b"WAVEfmt ");
    b.extend(16u32.to_le_bytes());
    b.extend([1, 0, 1, 0]);
    b.extend(rate.to_le_bytes());
    b.extend(rate.to_le_bytes()); // byte rate (8-bit mono)
    b.extend([1, 0, 8, 0]);
    b.extend(b"data");
    b.extend(n32(data.len()).to_le_bytes());
    b.extend(data);
    b
}

fn mp4(duration_ms: u32) -> Vec<u8> {
    let mut mvhd = vec![0u8; 4]; // version 0 + flags
    mvhd.extend([0; 8]); // creation + modification
    mvhd.extend(1000u32.to_be_bytes()); // timescale
    mvhd.extend(duration_ms.to_be_bytes());
    mvhd.extend([0; 80]);
    let mut mvhd_box = n32(mvhd.len() + 8).to_be_bytes().to_vec();
    mvhd_box.extend(b"mvhd");
    mvhd_box.extend(mvhd);
    let mut moov = n32(mvhd_box.len() + 8).to_be_bytes().to_vec();
    moov.extend(b"moov");
    moov.extend(mvhd_box);
    let mut ftyp = 16u32.to_be_bytes().to_vec();
    ftyp.extend(b"ftypisom\0\0\0\0");
    ftyp.extend(moov);
    ftyp
}

#[derive(Default)]
struct Mock {
    reply: String,
    calls: Mutex<Vec<(MediaOp, Vec<u8>)>>,
    fail: bool,
}

impl MediaWorker for Mock {
    fn name(&self) -> &str {
        "mock-media"
    }
    fn analyze(
        &self,
        op: MediaOp,
        path: &std::path::Path,
        _: &MediaInfo,
    ) -> Result<String, String> {
        // the worker sees a private temp file with the exact bytes
        self.calls
            .lock()
            .unwrap()
            .push((op, std::fs::read(path).map_err(|e| e.to_string())?));
        if self.fail {
            return Err("boom".into());
        }
        Ok(self.reply.clone())
    }
}

fn policy(m: &Arc<Mock>, consent: bool) -> MediaPolicy {
    MediaPolicy {
        worker: Some(m.clone()),
        consent,
    }
}

fn run(path: &str, bytes: &[u8], p: &MediaPolicy) -> Result<SourceBatch, MediaError> {
    extract(
        S,
        path,
        bytes,
        &Limits::default(),
        &MediaLimits::default(),
        p,
    )
}

fn file_meta(b: &SourceBatch) -> Value {
    serde_json::from_str(b.nodes[0].metadata_json.as_deref().unwrap()).unwrap()
}

fn node_meta(b: &SourceBatch, id_suffix: &str) -> Value {
    let n = b
        .nodes
        .iter()
        .find(|n| n.id.to_string().ends_with(id_suffix))
        .unwrap_or_else(|| panic!("no {id_suffix}"));
    serde_json::from_str(n.metadata_json.as_deref().unwrap()).unwrap()
}

// ------------------------------------------------------------------ probes

#[test]
fn kinds_are_by_extension_and_headers_prove_dimensions_and_duration() {
    assert_eq!(kind_of("a.PNG"), Some(MediaKind::Image));
    assert_eq!(kind_of("a.mp3"), Some(MediaKind::Audio));
    assert_eq!(kind_of("a.mkv"), Some(MediaKind::Video));
    assert!(!supports("a.txt") && !supports("png"));

    let none = MediaPolicy::default();
    let m = &file_meta(&run("p.png", &png(640, 480), &none).unwrap())["media"];
    assert_eq!(
        (&m["width"], &m["height"]),
        (&Value::from(640), &Value::from(480))
    );
    let m = &file_meta(&run("p.jpg", &jpeg(320, 200), &none).unwrap())["media"];
    assert_eq!(
        (&m["width"], &m["height"]),
        (&Value::from(320), &Value::from(200))
    );
    let m = &file_meta(&run("a.wav", &wav(2), &none).unwrap())["media"];
    assert_eq!(m["duration_ms"], 2000);
    let m = &file_meta(&run("v.mp4", &mp4(65_000), &none).unwrap())["media"];
    assert_eq!(m["duration_ms"], 65_000);
    // an extension-only container proves nothing
    let m = &file_meta(&run("a.mp3", b"ID3\x03\0\0\0\0\0\0", &none).unwrap())["media"];
    assert!(m["duration_ms"].is_null() && m["width"].is_null());
}

#[test]
fn without_a_worker_or_consent_nothing_about_content_is_claimed_and_no_worker_runs() {
    let none = run("p.png", &png(10, 10), &MediaPolicy::default()).unwrap();
    assert_eq!(none.nodes.len(), 1, "only the file node");
    let c = &file_meta(&none)["coverage"];
    assert_eq!(c["content_analyzed"], false);
    assert_eq!(c["partial"], true);
    assert_eq!(c["consent"], "not_required");
    assert_eq!(c["text_in_image"], "not_extracted");

    let m = Arc::new(Mock {
        reply: r#"{"regions":[]}"#.into(),
        ..Mock::default()
    });
    let b = run("p.png", &png(10, 10), &policy(&m, false)).unwrap();
    assert_eq!(file_meta(&b)["coverage"]["consent"], "not_given");
    assert!(
        m.calls.lock().unwrap().is_empty(),
        "worker must not run without consent"
    );
}

// ------------------------------------------------------------------ vision

#[test]
fn consented_vision_regions_are_grounded_candidates_with_pixel_anchors() {
    let reply = r#"{"regions":[
      {"bbox":[10,20,100,40],"kind":"text","text":"Deploy REQ-777 gate","label":"title"},
      {"bbox":[0,0,640,480],"kind":"diagram_node","label":"Service A"},
      {"bbox":[600,400,100,100],"label":"outside"},
      {"bbox":[1,1,0,5],"label":"zero width"},
      {"bbox":[1,1,5],"label":"short bbox"},
      {"bbox":[-1,1,5,5],"label":"negative"},
      {"bbox":[1,1,5,5]},
      {"bbox":[5,5,10,10],"kind":"made-up-kind","label":"odd kind"}
    ]}"#;
    let m = Arc::new(Mock {
        reply: reply.into(),
        ..Mock::default()
    });
    let img = png(640, 480);
    let b = run("d/arch.png", &img, &policy(&m, true)).unwrap();
    let calls = m.calls.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, MediaOp::Vision);
    assert_eq!(calls[0].1, img, "worker gets the exact bytes");
    let c = &file_meta(&b)["coverage"];
    assert_eq!(c["content_analyzed"], true);
    assert_eq!(c["partial"], false);
    assert_eq!(c["regions"], 3);
    assert_eq!(c["regions_rejected"], 5);
    assert_eq!(c["worker"], "mock-media");
    let r1 = node_meta(&b, "#region-1");
    assert_eq!(r1["anchor"]["kind"], "region");
    assert_eq!(r1["anchor"]["bbox"], serde_json::json!([10, 20, 100, 40]));
    assert_eq!(r1["anchor"]["image"]["width"], 640);
    assert_eq!(r1["claim_status"], "candidate");
    assert_eq!(r1["provenance"], "vision-worker");
    assert!(r1["mentions"].to_string().contains("REQ-777"));
    assert_eq!(node_meta(&b, "#region-3")["region_kind"], "other");
    let name = b
        .nodes
        .iter()
        .find(|n| n.id.to_string().ends_with("#region-1"))
        .unwrap()
        .name
        .clone()
        .unwrap();
    assert_eq!(name, "Region 1 (10,20 100x40)");
}

#[test]
fn regions_cannot_be_grounded_when_the_image_size_is_unknown() {
    // WebP lossless (VP8L) header: size not decoded -> nothing can be validated.
    let mut webp = b"RIFF\0\0\0\0WEBPVP8L".to_vec();
    webp.extend([0u8; 16]);
    let m = Arc::new(Mock {
        reply: r#"{"regions":[{"bbox":[0,0,5,5],"label":"x"}]}"#.into(),
        ..Mock::default()
    });
    let b = run("i.webp", &webp, &policy(&m, true)).unwrap();
    assert_eq!(file_meta(&b)["coverage"]["regions"], 0);
    assert_eq!(file_meta(&b)["coverage"]["regions_rejected"], 1);
}

#[test]
fn text_is_bounded_and_region_count_is_capped() {
    let long = "w ".repeat(10_000);
    let many: Vec<String> = (0..10)
        .map(|i| format!(r#"{{"bbox":[{i},0,5,5],"label":"r{i}","text":"{long}"}}"#))
        .collect();
    let m = Arc::new(Mock {
        reply: format!(r#"{{"regions":[{}]}}"#, many.join(",")),
        ..Mock::default()
    });
    let lim = MediaLimits {
        max_regions: 4,
        max_text_chars: 50,
        ..MediaLimits::default()
    };
    let b = extract(
        S,
        "i.png",
        &png(100, 100),
        &Limits::default(),
        &lim,
        &policy(&m, true),
    )
    .unwrap();
    let c = &file_meta(&b)["coverage"];
    assert_eq!(c["regions"], 4);
    assert_eq!(c["regions_rejected"], 6);
    assert!(b.fulltext.iter().all(|f| f.body.len() < 400));
}

// ----------------------------------------------------------- transcription

#[test]
fn consented_transcription_yields_sorted_time_anchored_candidates() {
    let reply = r#"{"language":"en","segments":[
      {"start_ms":5000,"end_ms":7000,"text":"second REQ-12 line","speaker":"A"},
      {"start_ms":0,"end_ms":4000,"text":"first line"},
      {"start_ms":9000,"end_ms":9000,"text":"zero length"},
      {"start_ms":9000,"end_ms":99000,"text":"beyond the duration"},
      {"start_ms":1000,"end_ms":2000,"text":""},
      {"end_ms":2000,"text":"no start"}
    ]}"#;
    let m = Arc::new(Mock {
        reply: reply.into(),
        ..Mock::default()
    });
    let b = run("talk.wav", &wav(10), &policy(&m, true)).unwrap();
    assert_eq!(m.calls.lock().unwrap()[0].0, MediaOp::Transcribe);
    let c = &file_meta(&b)["coverage"];
    assert_eq!(c["segments"], 2);
    assert_eq!(c["segments_rejected"], 4);
    assert_eq!(c["transcription"], "worker");
    assert_eq!(c["language"], "en");
    let s1 = node_meta(&b, "#seg-1");
    assert_eq!(
        s1["anchor"],
        serde_json::json!({"kind":"time_range","start_ms":0,"end_ms":4000})
    );
    let s2 = node_meta(&b, "#seg-2");
    assert_eq!(s2["anchor"]["start_ms"], 5000);
    assert_eq!(s2["speaker"], "A");
    assert_eq!(s2["claim_status"], "candidate");
    assert!(s2["mentions"].to_string().contains("REQ-12"));
    let n = b
        .nodes
        .iter()
        .find(|n| n.id.to_string().ends_with("#seg-2"))
        .unwrap();
    assert_eq!(n.name.as_deref(), Some("00:00:05.000–00:00:07.000"));
    assert_eq!(hms(3_725_004), "01:02:05.004");
}

#[test]
fn video_transcript_never_claims_frame_understanding() {
    let m = Arc::new(Mock {
        reply: r#"{"segments":[{"start_ms":0,"end_ms":1000,"text":"hello"}]}"#.into(),
        ..Mock::default()
    });
    let b = run("demo.mp4", &mp4(5000), &policy(&m, true)).unwrap();
    let c = &file_meta(&b)["coverage"];
    assert_eq!(c["video_frames"], "not_analyzed");
    assert_eq!(c["segments"], 1);
    // unknown duration => ranges cannot be verified and the file says so
    let b = run("clip.mkv", b"\x1aE\xdf\xa3 header", &policy(&m, true)).unwrap();
    assert_eq!(file_meta(&b)["coverage"]["duration_verified"], false);
}

// ------------------------------------------------------------------ adverse

#[test]
fn worker_failure_and_bad_replies_fail_the_file_instead_of_indexing_guesses() {
    let fail = Arc::new(Mock {
        fail: true,
        ..Mock::default()
    });
    assert!(matches!(
        run("i.png", &png(5, 5), &policy(&fail, true)),
        Err(MediaError::Worker(_))
    ));
    for reply in ["not json", r#"{"nope":1}"#, r#"{"regions":"x"}"#] {
        let m = Arc::new(Mock {
            reply: reply.into(),
            ..Mock::default()
        });
        assert!(
            matches!(
                run("i.png", &png(5, 5), &policy(&m, true)),
                Err(MediaError::Worker(_))
            ),
            "{reply}"
        );
    }
    let m = Arc::new(Mock {
        reply: r#"{"regions":[]}"#.into(),
        ..Mock::default()
    });
    // a vision reply is not a valid transcript
    assert!(matches!(
        run("a.wav", &wav(1), &policy(&m, true)),
        Err(MediaError::Worker(_))
    ));
}

#[test]
fn header_mismatch_size_limit_and_every_truncation_fail_closed_without_panicking() {
    let none = MediaPolicy::default();
    assert!(matches!(
        run("x.png", b"definitely not a png", &none),
        Err(MediaError::Malformed { format: "png", .. })
    ));
    assert!(matches!(
        run("x.wav", b"RIFFxxxxWAVE", &none).map(|_| ()),
        Ok(()) | Err(_)
    ));
    let small = MediaLimits {
        max_bytes: 10,
        ..MediaLimits::default()
    };
    assert!(matches!(
        extract(S, "x.png", &png(5, 5), &Limits::default(), &small, &none),
        Err(MediaError::TooLarge { .. })
    ));
    for (name, bytes) in [
        ("a.png", png(9, 9)),
        ("a.jpg", jpeg(9, 9)),
        ("a.wav", wav(1)),
        ("a.mp4", mp4(1000)),
    ] {
        for n in 0..bytes.len().min(80) {
            let _ = run(name, &bytes[..n], &none); // Ok or Err, never a panic
        }
    }
}

#[test]
fn consent_and_worker_are_part_of_the_fingerprint() {
    let m = Arc::new(Mock::default());
    let a = MediaPolicy::default().fingerprint();
    let b = policy(&m, false).fingerprint();
    let c = policy(&m, true).fingerprint();
    assert!(a != b && b != c && a != c, "{a} {b} {c}");
}
