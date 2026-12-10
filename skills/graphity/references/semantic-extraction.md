# Semantic Extraction (optional LLM layer)

By default `graphity ingest` is deterministic (`model calls 0`): no LLM is
invoked. To add an LLM concept-extraction layer, pass the bundled worker.

## Bundled worker

```bash
graphity ingest --workspace my-workspace --source docs \
  --semantic-worker "$PWD/skills/graphity/scripts/semantic-worker.sh" \
  --mode semantic --max-calls 50        # or --mode adaptive / deep
```

The worker (`skills/graphity/scripts/semantic-worker.sh`) reads the prompt on
stdin and writes one JSON object with a `concepts` array on stdout. Backend is
picked by first argument or `$GRAPHITY_SEMANTIC_BACKEND`, then auto-detected:

- `claude` — `claude -p` headless (`$GRAPHITY_CLAUDE_MODEL` optional);
- `chatgpt` — `codex exec` headless (`$GRAPHITY_CODEX_MODEL` optional);
- `openai` — any OpenAI-compatible `chat/completions` endpoint via
  `$OPENAI_API_KEY`, `$OPENAI_BASE_URL` (default `https://api.openai.com/v1`)
  and `$GRAPHITY_OPENAI_MODEL`.

## Automatic worker (opt-in, config file)

Instead of passing `--semantic-worker` every time, opt in once. `graphity
ingest` (any mode except `structural`, so `adaptive` by default) then runs the
worker installed at `.agents/skills/graphity/scripts/semantic-worker.sh`
(looked up in the current directory, then `$HOME`). A template lives at
`assets/templates/graphity-semantic.yaml`:

```yaml
# ./.graphity.yaml (per project) or $GRAPHITY_HOME/config.yaml (global)
semantic:
  enabled: true          # without this, ingest makes zero model calls
  model: claude-sonnet-5-5   # recorded in provenance/cache keys; sent as $GRAPHITY_SEMANTIC_MODEL
  backend: claude        # optional: claude | chatgpt | openai
  write_roots: []        # extra dirs the sandboxed worker may write
  # OpenAI-compatible endpoints (e.g. Z.AI) — reach the worker as
  # OPENAI_BASE_URL / OPENAI_API_KEY_FILE (relative paths resolve against
  # the ingest directory):
  # backend_url: https://api.z.ai/api/paas/v4
  # api_key_file: .graphity/zai.key
```

`./.graphity.yaml` overrides the global file per field; the config of the
indexed repository is never read. An explicit `--semantic-worker` always wins.
The worker runs sandboxed with network allowed and a cleared environment (only
`PATH`, `HOME` and the model are passed), so backends needing credentials from
environment variables (e.g. `OPENAI_API_KEY`) must use a stored login instead.

## Graphify backend worker (optional, pinned)

`skills/graphity/scripts/graphify-worker.py` wraps the upstream Graphify
package (`graphifyy`, Apache-2.0 + MIT; install the pinned revision yourself)
as another semantic worker with the same protocol. Offline validation uses a
frozen Graphify-shaped result:

```bash
graphity ingest --workspace my-workspace --source docs --mode semantic \
  --semantic-worker "$PWD/skills/graphity/scripts/graphify-worker.py" \
  --worker-arg "GRAPHITY_GRAPHIFY_RESULT_JSON=/path/to/result.json"
```

Without the frozen file it calls `graphify.llm.extract_corpus_parallel` with
`$GRAPHITY_GRAPHIFY_BACKEND/_API_KEY/_MODEL`. Node/edge output is translated
into verbatim-grounded concepts (ungrounded ones dropped, relations mapped to
Graphity's vocabulary); workers run sandboxed, so pass `--worker-write-root`
when a backend needs a temp directory. License review and mapping validation:
`audit/T1.06-graphify-integration-2026-12-10.md` in the specification.

## Safety and cost contract

The engine treats document text as untrusted data, validates every concept
quote verbatim against the source and drops ungrounded ones; replies are
cached per section (identical sections never re-call the model); `--max-calls`
bounds the budget; a failed or malformed reply marks the section stale for
retry instead of writing unverified concepts into the graph. Model output is a
grounded **candidate**, never a fact.
