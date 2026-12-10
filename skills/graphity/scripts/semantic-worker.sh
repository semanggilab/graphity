#!/bin/sh
# semantic-worker.sh — Graphity semantic worker (stdin: prompt, stdout: JSON).
#
# Wraps a headless LLM agent or an OpenAI-compatible chat/completions API and
# speaks the worker protocol `graphity ingest --semantic-worker` expects:
# the prompt arrives on stdin, the reply on stdout must be a single JSON
# object with a "concepts" array ({"concepts":[{"name","quote",…}]}; the
# engine validates quotes verbatim against the document and rejects the rest,
# so a slightly imperfect model answer degrades safely instead of poisoning
# the graph).
#
# Usage (invoked by graphity; can also be tested standalone):
#   graphity ingest --workspace WS --source SRC \
#     --semantic-worker "$PWD/.agents/skills/graphity/scripts/semantic-worker.sh" \
#     --mode semantic --max-calls 50
#
# Configuration channels (the engine spawns workers with a cleared
# environment — only PATH and HOME pass — so shell-exported variables never
# arrive; everything reaches this script as `--worker-arg KEY=VALUE` argv
# entries instead, or as KEY VALUE argv pairs):
#
#   BACKEND / GRAPHITY_SEMANTIC_BACKEND   claude | chatgpt | openai
#   OPENAI_API_KEY                        API key for the openai backend
#   OPENAI_API_KEY_FILE                   file holding the key; default
#                                         $HOME/.graphity/zai.key
#   OPENAI_BASE_URL                       default: https://api.openai.com/v1
#   OPENAI_DISABLE_THINKING               1/true adds "thinking":{"type":
#                                         "disabled"} (GLM thinking mode)
#   GRAPHITY_SEMANTIC_MODEL / GRAPHITY_OPENAI_MODEL / GRAPHITY_CLAUDE_MODEL /
#   GRAPHITY_CODEX_MODEL                  model overrides
#
# A bare positional claude|chatgpt|openai argument still selects the backend.
# When the backend is not chosen explicitly, an OpenAI configuration
# (OPENAI_BASE_URL, OPENAI_API_KEY or OPENAI_API_KEY_FILE) selects `openai`
# before the claude -> codex -> openai binary autodetection.
#
# Backends:
#   claude   `claude -p` headless;   $GRAPHITY_CLAUDE_MODEL  optional model
#   chatgpt  `codex exec` headless;  $GRAPHITY_CODEX_MODEL  optional model
#   openai   POST $OPENAI_BASE_URL/chat/completions with $OPENAI_API_KEY
#            (e.g. Z.AI: OPENAI_BASE_URL=https://api.z.ai/api/paas/v4,
#            GRAPHITY_OPENAI_MODEL=glm-5.3). Works with any
#            OpenAI-compatible endpoint (vLLM, Ollama, proxies).
#
# No temp files: python helpers run via `python3 -c` (not heredocs), so the
# worker needs no --worker-write-root under the T3.02 worker sandbox (shell
# heredocs create temp files, which the sandbox denies by default).
#
# Contract honoured (see crates/graphity-engine/src/command_provider.rs):
#   - the prompt is read from stdin and is NEVER echoed to stderr or logs;
#   - stdout carries ONLY the JSON reply (diagnostics go to stderr);
#   - any failure exits non-zero with a short, prompt-free message — Graphity
#     then marks the section stale and retries on the next ingest run;
#   - a wall-clock timeout is enforced by Graphity itself (whole process
#     group), so no retry logic lives here.
set -u

err() { printf 'semantic-worker: %s\n' "$*" >&2; exit 1; }

BACKEND=""
apply_kv() {
  case "$1" in
    BACKEND|GRAPHITY_SEMANTIC_BACKEND)
      [ -n "$2" ] && BACKEND=$2
      ;;
    *) [ -n "$1" ] && export "$1=$2" ;;
  esac
}

while [ $# -gt 0 ]; do
  arg=$1
  shift
  case "$arg" in
    *=*)
      apply_kv "${arg%%=*}" "${arg#*=}"
      ;;
    claude|chatgpt|openai)
      [ -z "$BACKEND" ] && BACKEND=$arg
      ;;
    *)
      # bare KEY followed by a bare VALUE token forms a pair
      if [ $# -gt 0 ] && ! printf '%s' "$1" | grep -q '='; then
        VAL=$1
        shift
        apply_kv "$arg" "$VAL"
      fi
      ;;
  esac
done

# A key file keeps the API key off the command line (a KEY=VALUE worker arg is
# briefly visible in the local process list).
if [ -z "${OPENAI_API_KEY:-}" ]; then
  KEYFILE="${OPENAI_API_KEY_FILE:-${HOME:-}/.graphity/zai.key}"
  if [ -r "$KEYFILE" ]; then
    OPENAI_API_KEY=$(tr -d '\r\n' < "$KEYFILE")
    export OPENAI_API_KEY
  fi
fi

BACKEND="${BACKEND:-${GRAPHITY_SEMANTIC_BACKEND:-}}"
[ -n "$BACKEND" ] || {
  if [ -n "${OPENAI_BASE_URL:-}" ] || [ -n "${OPENAI_API_KEY:-}" ] || [ -n "${OPENAI_API_KEY_FILE:-}" ]; then
    BACKEND=openai
  elif command -v claude >/dev/null 2>&1; then BACKEND=claude
  elif command -v codex >/dev/null 2>&1; then BACKEND=chatgpt
  elif [ -n "${OPENAI_API_KEY:-}" ]; then BACKEND=openai
  else err "no backend: pass claude|chatgpt|openai, set GRAPHITY_SEMANTIC_BACKEND, or install claude/codex/OPENAI_API_KEY"
  fi
}

# $GRAPHITY_SEMANTIC_MODEL (set from `semantic.model` in .graphity.yaml) wins.
case "$BACKEND" in
  claude)  MODEL_OVERRIDE="${GRAPHITY_SEMANTIC_MODEL:-${GRAPHITY_CLAUDE_MODEL:-}}" ;;
  chatgpt) MODEL_OVERRIDE="${GRAPHITY_SEMANTIC_MODEL:-${GRAPHITY_CODEX_MODEL:-}}" ;;
  *)       MODEL_OVERRIDE="" ;;
esac

PROMPT="$(cat)"
[ -n "$PROMPT" ] || err "empty prompt on stdin"

case "$BACKEND" in
  claude)
    command -v claude >/dev/null 2>&1 || err "claude CLI not on PATH"
    REPLY_TEXT=$(claude -p "$PROMPT" ${MODEL_OVERRIDE:+--model "$MODEL_OVERRIDE"} 2>/dev/null) \
      || err "claude exited non-zero"
    ;;
  chatgpt)
    command -v codex >/dev/null 2>&1 || err "codex CLI not on PATH"
    REPLY_TEXT=$(codex exec ${MODEL_OVERRIDE:+-m "$MODEL_OVERRIDE"} \
      --skip-git-repo-check "$PROMPT" 2>/dev/null | tail -n +2) \
      || err "codex exited non-zero"
    ;;
  openai)
    [ -n "${OPENAI_API_KEY:-}" ] || err "openai backend needs OPENAI_API_KEY (env, --worker-arg OPENAI_API_KEY=..., or a key file)"
    command -v curl >/dev/null 2>&1 || err "curl is required for the openai backend"
    BASE="${OPENAI_BASE_URL:-https://api.openai.com/v1}"
    BASE=${BASE%/}
    MODEL="${GRAPHITY_SEMANTIC_MODEL:-${GRAPHITY_OPENAI_MODEL:-gpt-4o-mini}}"
    PAYLOAD=$(PROMPT="$PROMPT" MODEL="$MODEL" python3 -c '
import json, os
body = {
    "model": os.environ["MODEL"],
    "temperature": 0,
    "messages": [
        {"role": "system", "content": "You extract knowledge-graph concepts. Reply with JSON only."},
        {"role": "user", "content": os.environ["PROMPT"]},
    ],
}
if os.environ.get("OPENAI_DISABLE_THINKING", "") in ("1", "true", "yes"):
    body["thinking"] = {"type": "disabled"}
print(json.dumps(body))
') || err "cannot build request payload"
    BODY=$(curl -sS -w '\n%{http_code}' \
      -H "Authorization: Bearer $OPENAI_API_KEY" \
      -H "Content-Type: application/json" \
      -d "$PAYLOAD" "$BASE/chat/completions" 2>/dev/null) || err "request to $BASE failed"
    CODE=$(printf '%s' "$BODY" | tail -n 1)
    REPLY_TEXT=$(printf '%s' "$BODY" | sed '$d' | python3 -c '
import json, sys
try:
    r = json.load(sys.stdin)
    print(r["choices"][0]["message"]["content"])
except Exception as e:
    sys.exit("unexpected API response shape: %s" % e)
') || err "cannot read choices[0].message.content (check model name / quota)"
    [ "$CODE" = "200" ] || err "API returned HTTP $CODE"
    ;;
  *)
    err "unknown backend '$BACKEND' (use claude | chatgpt | openai)"
    ;;
esac

[ -n "${REPLY_TEXT:-}" ] || err "empty reply from backend"

# The model may wrap the JSON in prose or markdown fences. Pull out the first
# JSON object that carries a "concepts" array, normalise it, and re-emit it
# compactly, so the engine strict parser sees exactly one clean JSON document.
printf '%s' "$REPLY_TEXT" | python3 -c '
import json, sys
text = sys.stdin.read()
start = text.find("{")
obj = None
while start != -1:
    try:
        candidate = json.loads(text[start:text.rfind("}") + 1])
    except Exception:
        candidate = None
    if isinstance(candidate, dict) and isinstance(candidate.get("concepts"), list):
        obj = candidate
        break
    start = text.find("{", start + 1)
if obj is None:
    sys.exit("reply does not contain a {\"concepts\": [...]} JSON object")
concepts = []
for c in obj["concepts"]:
    if not isinstance(c, dict):
        continue
    concepts.append({
        "name": str(c.get("name", "")),
        "quote": str(c.get("quote", "")),
        "relations": [
            {"relation": str(rel.get("relation", "")), "target": str(rel.get("target", ""))}
            for rel in c.get("relations", []) or []
            if isinstance(rel, dict)
        ],
    })
print(json.dumps({"concepts": concepts}))
' || err "model reply carried no concepts JSON"
