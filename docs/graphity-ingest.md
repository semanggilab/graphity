# Ingest: incremental and parallel

How `graphity ingest` plans a run, what runs in parallel, what stays
serialized, and the knobs and failure modes that follow from that split.
Commands use the `graphity` binary; onboarding is covered in
[graphity-workspace.md](graphity-workspace.md).

There is no "full" versus "incremental" flag: every ingest is incremental.
A run only feels full when the delta is large — typically because a killed
previous run rolled its manifest back, or a binary upgrade changed the
extractor fingerprint (both described below).

## Pipeline

1. **Scan + hash** (no locks, parallel): the scanner walks the source root
   (nested Graphity workspaces are excluded) and produces
   `{relative_path, content_hash, stat}` per file. A *stat hint* (size +
   `mtime_ns` recorded in the manifest) lets later runs skip re-hashing a
   file when size and mtime match and the mtime predates the previous scan
   by a safety margin — the guard against coarse filesystem timestamps.
2. **`plan_delta`** (read-only): files are classified against the manifest
   (`content_hash` + `extractor_fingerprint` per path):
   - **added** — not in the manifest.
   - **modified** — hash differs *or* the extractor fingerprint differs, so
     a binary upgrade that changes extraction re-extracts affected files.
   - **unchanged** — skipped entirely: no extraction, no write, and the
     generation does not advance if nothing else changed.
   - **deleted** — in the manifest, gone from disk.
   - **renamed** — exactly one deleted + one added file sharing an identical
     content hash; the content is not re-extracted. Ambiguous cases (the
     same hash on many files) are deliberately *not* treated as renames.
3. **Invalidation**: rows in `dependency (dependent_path, input_path,
   reason)` mark files whose results depend on other files' content; every
   dependent of an added/modified/deleted input is re-extracted even when
   its own bytes did not change. Files whose extraction failed earlier stay
   in the dirty journal and are retried (`stale (will retry)` in the run
   summary).
4. **Extraction of the delta only** (parallel, no locks held): thread pool
   sized by `--jobs` / `GRAPHITY_JOBS`. A failing file fails alone; a
   panicking extractor is caught the same way. The writer lock is never
   held during extraction.
5. **Atomic chunk commits** (short writer lock): with the lock taken,
   `BEGIN IMMEDIATE` opens one transaction per chunk of files; inside it
   each batch is applied (nodes, edges, evidence, fulltext via the
   `fts_document` rowid map), the manifest rows are rewritten, dirty-journal
   entries cleared, and the graph generation advances by one. The chunk
   commit ends with `wal_checkpoint(TRUNCATE)` — this is why the `-wal`
   file reads 0 bytes between chunks, which is normal, not a stalled write.
6. **Cross-source resolution**: after all chunks commit, the resolver links
   references across files and sources. `resolver_state (generation, scope)`
   makes it a no-op when nothing changed. The automatic retry (up to 8
   attempts) covers another ingest committing mid-resolution.

## Concurrency model

SQLite WAL allows any number of readers and exactly one writer, so the
design is: *parallelize the expensive part, keep the serialized part short*.

| Concern | Mechanism |
|---|---|
| Extraction parallelism | thread pool, `--jobs` / `GRAPHITY_JOBS` (default: CPU count) |
| Workspace write serialization | one `WriterLock` per graph (`graph.sqlite.writer.lock`, OS flock), held only during chunk commits |
| Queuing behind another writer | waits up to `GRAPHITY_WRITER_WAIT_MS` (default 120000 ms), then fails with `WriterBusy` — a retryable error, not a permanent one |
| Double-ingest of one source | per-source lock (`graph.sqlite.source-<id>.lock`): a second ingest of the *same* source fails immediately with `SourceBusy` |
| Different sources, same workspace | run concurrently; they only queue briefly at commit boundaries |
| Readers during ingest | never blocked (WAL); queries, dashboards and MCP reads overlap freely with writes |
| Cross-run consistency | monotonic graph generation; query cursors carry the generation so pagination never mixes snapshots |

## Running several sources at once

```sh
for s in code docs cms mobile middleware; do
  GRAPHITY_JOBS=4 graphity ingest --workspace my-workspace --source "$s" &
done
wait
```

- Never run two ingests of the **same** source concurrently (`SourceBusy`).
- A `WriterBusy` failure means the wait ran out; re-run that source — the
  next run is cheap because unchanged files are skipped.
- `GRAPHITY_JOBS` throttles extraction so the machine keeps capacity for
  other work; each concurrent ingest process has its own pool.

## Failure and restart semantics

- A run killed mid-chunk rolls that chunk back; its files stay
  un-manifested, so the next run re-applies them. The rollback is what
  keeps the graph consistent after a crash — it is also why a killed full
  run is repeated almost entirely on the next attempt.
- A run killed between chunks keeps everything already committed.
- Extraction failures keep old graph data, mark the file stale, and retry
  on the next run.
- `ingest` never edits source files, Git state, or other workspaces.

## History note: the 2026-12-10 full-scan hang

Replacing a document's fulltext row used to run `DELETE FROM node_fts WHERE
node_id=?`, but `node_id` is an FTS5 `UNINDEXED` column — every replacement
full-scanned the whole FTS index. Workspaces hit this on re-ingest: a killed
run rolls its manifest back, so the next run re-applies every file, each one
paying the scan again (CPU pinned in `fts5NextMethod`, nothing committing).
Migration 014 added `fts_document (node_id -> fts_rowid)`; apply, GC, the
orphan sweep, the wholesale rebuild and snapshot materialization now address
exactly one FTS row by rowid. Evidence and the regression tests live with
the commit; the timing regression in `crates/graphity-store/tests/
fts_fulltext_regression.rs` guards it.

## Boundaries

- SQLite permits exactly one writer; committing in parallel is not possible
  and not useful — extraction is the expensive phase, and it is parallel.
- Semantic mode calls a model for text files **serially**; code, Office and
  media files are what the parallel pool covers.
- Files are re-extracted when the extractor fingerprint changes; there is no
  way to skip that (correctness over convenience).
- `ingest` reports, never guesses: a `current` freshness result describes
  file content when observed, not semantic completeness.
