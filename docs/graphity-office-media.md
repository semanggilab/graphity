# PDF, Office and media extraction (T2.01, T2.02)

`ingest` indexes `.pdf`, `.docx`, `.pptx` and `.xlsx` files in a registered
source with **location-aware anchors**. The extractor is
`crates/groundgraph-engine/src/office_extract.rs`; it returns the same bounded,
typed batch as the text extractors and only the Graphity store writes graph
data. Formats are chosen by file extension, never by content sniffing.

## What is extracted

| Format | Nodes | Anchor (in node metadata `anchor`) |
|---|---|---|
| PDF | one section per page that has text | `{kind: "page", page: N}` |
| DOCX | heading sections (nested, Markdown-style identity), a `preamble` for text before the first heading, one node per table | `{kind: "paragraphs", start, end}`, `{kind: "table", index, rows, cols}` |
| PPTX | one node per slide in `presentation.xml` order (title in the name), tables, speaker notes | `{kind: "slide", slide, part}`, `{kind: "notes", slide}` |
| XLSX | one node per sheet plus row-chunk nodes (50 rows each) | `{kind: "sheet", sheet, range}`, `{kind: "cell_range", sheet, range, first_row, last_row}` |

Every node's `name` carries a readable locator (`Page 3`, `Slide 2: Roadmap`,
`Sales Q1!A51:B100`, `Requirements (table 1, 2x2)`), so query results show where
the text came from. Identifiers such as `REQ-101` found in the text feed the
relationship resolver like they do for Markdown.

## Coverage is explicit

The file node's `coverage` metadata states what was **not** extracted, so a
partial result is never mistaken for a complete one:

- **PDF:** `pages_with_text`, `pages_needing_ocr`, `pages_failed`,
  `pages_beyond_limit`, `ocr` (`off`/`enabled`), `tables: "not_detected_for_pdf"`,
  `partial`. Table structure is **not** recovered from PDF text.
- **DOCX:** headers, footers, comments and tracked changes are `not_extracted`.
- **PPTX:** images, charts and SmartArt are `not_extracted`; `slide_order_from`
  records whether the order came from `presentation.xml` or part names.
- **XLSX:** formulas are never evaluated (cached values only), hidden sheets are
  indexed but flagged `hidden`, `partial` is true when the cell cap was hit.

## OCR is opt-in

By default a PDF page without a text layer is listed in `pages_needing_ocr` and
the file is `partial`. To OCR such pages, pass a local worker:

```sh
groundgraph ingest --workspace w --source docs \
  --ocr-worker /abs/path/to/worker --ocr-worker-arg=--lang --ocr-worker-arg=en
```

The worker gets `{"op":"ocr","page":N,"pdf_path":"<private temp file>"}` on
stdin and must print `{"text":"..."}`. It runs with an empty environment, a hard
timeout and an output cap. OCR text is stored with `provenance: "ocr"` and no
accuracy claim. A worker declared `--ocr-external` is refused unless
`--allow-external` is also given. The OCR setting is part of the extractor
fingerprint, so turning it on or off re-extracts affected PDFs.

In semantic modes PDF/Office files are still structural-only: their text is not
sent to a model.

## Limits and safety

| Limit | Default |
|---|---|
| File size (scanner and extractor) | 32 MiB |
| ZIP entries | 4096 |
| Decompressed bytes per XML part / total | 32 MiB / 128 MiB |
| PDF pages | 500 |
| Spreadsheet cells | 200,000 |
| Nodes per file | 2000 (`Limits::max_nodes`; truncation is recorded) |

- Content is data: no macros, embedded objects or external relationships are
  followed, DTDs are ignored and only the five predefined XML entities and
  character references are expanded.
- Encrypted or malformed files fail closed: the file is reported as failed and
  stays stale; nothing is silently indexed.
- ZIP sizes are checked both as declared and as actually decompressed.

### Known residual risks

- PDF parsing runs in-process with `lopdf`. A crafted PDF whose compressed
  streams inflate to a very large size is bounded only by the input size limit,
  not by a decompressed-size cap. Treat PDFs from untrusted sources accordingly
  until parsers are sandboxed in a worker process.
- PDF text order follows the content stream, not visual layout; multi-column
  pages can interleave.
- Date-formatted spreadsheet cells keep their raw serial value.

# Image, audio and video extraction (T2.02)

`ingest` also accepts images (`png jpg jpeg gif webp bmp`), audio
(`wav mp3 m4a flac ogg opus`) and video (`mp4 mov m4v mkv webm`). The extractor
is `crates/groundgraph-engine/src/media_extract.rs`.

## Default: header facts only

Without a worker the file node records only what the file's own header proves
(format, pixel size, duration for WAV/MP4/MOV) and `coverage` says so:
`content_analyzed: false`, `partial: true`, `text_in_image: "not_extracted"` or
`transcription: "none"`, and for video `video_frames: "not_analyzed"`. No region
or transcript node exists, so nothing about the *content* can be searched or
claimed. Extension-only containers (MP3, FLAC, OGG, MKV, WebM) record no size or
duration.

## Opt-in analysis: worker + consent + non-structural mode

```sh
groundgraph ingest --workspace w --source media --mode adaptive \
  --media-worker /abs/path/worker --media-worker-arg=--model --media-worker-arg=small \
  --media-consent --max-media-calls 20
```

- `--media-worker` without `--media-consent` is refused; with `--mode structural`
  it is refused (structural never calls a model); `--media-external` additionally
  needs `--allow-external`.
- Per file the worker receives, on stdin,
  `{"op":"vision"|"transcribe","path":"<private temp file>","format","width","height","duration_ms"}`
  and runs with an empty environment, a hard timeout and an output cap.
- `--max-media-calls` bounds worker calls per run. Files beyond the budget fail
  as `partial: media-call budget ... exhausted`, stay stale and are done on the
  next run. A worker failure or an invalid reply also fails the file (it is never
  indexed from a guess).

### Reply formats (validated; anything else is rejected and counted)

- **Images** (`op: vision`): `{"regions":[{"bbox":[x,y,w,h],"kind":"text|diagram_node|diagram_edge|object","label":"...","text":"..."}]}`.
  `bbox` is in pixels and must lie inside the probed image size with `w,h > 0`;
  with an unknown image size no region can be grounded and all are rejected.
  Items without label and text are rejected. Anchor: `{kind:"region", unit:"px", bbox, image:{width,height}}`.
- **Audio/video** (`op: transcribe`): `{"language":"en","segments":[{"start_ms":0,"end_ms":4000,"text":"...","speaker":"A"}]}`.
  Segments need `start_ms < end_ms`, non-empty text, and `end_ms` within the
  probed duration (+1 s tolerance). With an unknown duration ranges cannot be
  verified and `coverage.duration_verified` is `false`. Segments are sorted by
  time. Anchor: `{kind:"time_range", start_ms, end_ms}`.

Everything from a worker is a **candidate**: `claim_status: "candidate"`,
`provenance: "vision-worker"` or `"transcription-worker"`; text is length
bounded and counts are capped (200 regions, 5000 segments). A video transcript
makes no statement about frames; frame/scene understanding is not part of this
release. Changing the worker or consent changes the extractor fingerprint and
re-extracts media files. Default file-size cap for media: 64 MiB.
