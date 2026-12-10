# Document and Media Intelligence

Workspace ingest supports text and structured documents as well as PDF, DOCX,
PPTX and XLSX. Office and PDF results include page, paragraph, slide, table or
sheet anchors where available.

- Scanned PDF pages require an explicitly configured OCR worker.
- PDF and Office text is structurally indexed even in semantic modes.
- Images, audio and video yield header facts by default. Content analysis
  requires a media worker, explicit consent and a non-structural mode.
- Video transcription does not analyze video frames.
- Report partial coverage and worker failures alongside results.

Supported formats, worker options and extraction limits:
`docs/graphity-office-media.md`.

Ingest commands and workspace rules: `workspace.md`; `ingest` modes and
`--max-calls` semantics are identical for documents. Add the LLM layer only
via `semantic-extraction.md`.
