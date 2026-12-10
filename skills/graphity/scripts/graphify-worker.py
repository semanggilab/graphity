#!/usr/bin/env python3
"""Graphify backend worker for `graphity ingest --semantic-worker`.

Speaks Graphity's worker contract (stdin: the engine prompt, stdout: one
`{"concepts": [...]}` JSON object) on top of the upstream Graphify package
(`graphifyy` on PyPI, Apache-2.0 with MIT portions).

Backend selection, in order:
  1. $GRAPHITY_GRAPHIFY_RESULT_JSON — a frozen Graphify-shaped result JSON
     file (offline validation; no upstream code runs).
  2. The installed `graphify.llm.extract_corpus_parallel` API, configured via
     $GRAPHITY_GRAPHIFY_BACKEND / $GRAPHITY_GRAPHIFY_API_KEY /
     $GRAPHITY_GRAPHIFY_MODEL (the audited interface at pinned revision
     da1245e367935c31d41d6ec99d9d9b6f6f213134).
  3. $GRAPHITY_GRAPHIFY_CMD — a custom command (prompt on stdin ignored; the
     document is written to a temp file whose path is appended).

Translation rules (the audited mapping, T1.06):
  - Graphify nodes/edges are graph-shaped; Graphity requires concepts grounded
    by a *verbatim* quote from the section. The wrapper slices the quote from
    the section text at the node's recorded source location/snippet and drops
    any concept whose quote is not found verbatim (counted as rejected —
    Graphity applies its own grounding validation on top).
  - Graphity allows only the relation vocabulary
    {related_to, part_of, depends_on, defines}. Graphify relation strings are
    normalised (lower-case, spaces/hyphens -> underscore) and mapped to that
    vocabulary; anything unrecognised becomes `related_to`.
  - Relations targeting a dropped concept are dropped with it.

The prompt is never echoed to stderr; failures exit non-zero with a short,
prompt-free message so Graphity marks the section stale for retry.
"""

from __future__ import annotations

import json
import os
import re
import sys
import tempfile
from pathlib import Path

MARKER_OPEN = "<<<DOCUMENT"
MARKER_CLOSE = "DOCUMENT>>>"
VOCAB = {"part_of", "depends_on", "defines", "related_to"}


def fail(msg: str) -> "NoReturn":  # type: ignore[valid-type]
    print(f"graphify-worker: {msg}", file=sys.stderr)
    sys.exit(1)


def document_from_prompt(prompt: str) -> str:
    start = prompt.find(MARKER_OPEN)
    end = prompt.find(MARKER_CLOSE, start)
    if start == -1 or end == -1:
        fail("prompt has no <<<DOCUMENT … DOCUMENT>>> section")
    return prompt[start + len(MARKER_OPEN) : end].strip()


def graphify_result(doc: str) -> dict:
    """Return a Graphify-shaped result: {"nodes": [...], "edges": [...]}."""
    frozen = os.environ.get("GRAPHITY_GRAPHIFY_RESULT_JSON")
    if frozen:
        return json.loads(Path(frozen).read_text())

    # Graphity's sandbox denies all worker filesystem writes unless a write
    # root is configured (--worker-write-root / semantic.write_roots), so the
    # temp document must be created inside a tolerated directory. Surface a
    # clean, prompt-free error instead of a traceback when it is not.
    doc_file = None
    try:
        doc_file = tempfile.NamedTemporaryFile(
            "w", suffix=".md", delete=False, encoding="utf-8"
        )
        doc_file.write(doc)
        doc_file.close()
        backend = os.environ.get("GRAPHITY_GRAPHIFY_BACKEND", "openai")
        api_key = os.environ.get("GRAPHITY_GRAPHIFY_API_KEY", "")
        model = os.environ.get("GRAPHITY_GRAPHIFY_MODEL", "")
        try:
            from graphify.llm import extract_corpus_parallel  # type: ignore
        except ImportError:
            fail(
                "the graphifyy package is not installed; install the pinned "
                "revision (see skills/graphity/SKILL.md) or set "
                "GRAPHITY_GRAPHIFY_RESULT_JSON for offline validation"
            )
        result = extract_corpus_parallel(
            [Path(doc_file.name)],
            backend=backend,
            api_key=api_key,
            model=model,
            root=Path(doc_file.name).parent,
        )
    except SystemExit:
        raise
    except Exception as exc:
        hint = (
            "if this is a sandbox write denial, pass --worker-write-root "
            "<tmpdir> to graphity ingest"
            if isinstance(exc, PermissionError) or "Operation not permitted" in str(exc)
            else "check the graphify backend settings"
        )
        fail(f"graphify extraction failed: {exc}; {hint}")
    finally:
        if doc_file is not None and doc_file.name:
            try:
                os.unlink(doc_file.name)
            except OSError:
                pass
    if isinstance(result, str):
        return json.loads(result)
    if isinstance(result, dict):
        return result
    # graphify returns a tuple/dataclass of (nodes, edges, hyperedges, …);
    # serialise the first two for the translation layer.
    nodes, edges = result[0], result[1]
    return {"nodes": list(nodes), "edges": list(edges)}


def normalise_relation(raw: str) -> str:
    rel = re.sub(r"[\s-]+", "_", (raw or "").strip().lower())
    if rel in VOCAB and rel != "related_to":
        return rel
    if rel in {"defines", "define", "definition_of"}:
        return "defines"
    if rel in {"part_of", "contains", "has_part", "member_of"}:
        return "part_of"
    if rel in {"depends_on", "uses", "requires", "calls"}:
        return "depends_on"
    return "related_to"


def slice_quote(doc: str, node: dict) -> str:
    """Best verbatim quote for a node: recorded snippet, or the line at the
    node's source location. Empty when nothing in the document matches
    (the concept is then ungrounded and dropped)."""
    for key in ("quote", "snippet", "summary", "label", "name"):
        text = str(node.get(key) or "").strip()
        if text and text in doc:
            return text
    loc = node.get("location") or node.get("source") or {}
    if isinstance(loc, dict) and loc.get("line"):
        try:
            line = doc.splitlines()[int(loc["line"]) - 1].strip()
            if line:
                return line
        except (IndexError, ValueError):
            pass
    return ""


def translate(doc: str, result: dict) -> dict:
    nodes = result.get("nodes") or []
    edges = result.get("edges") or []
    concepts: dict[str, dict] = {}
    id_to_name: dict[str, str] = {}
    for n in nodes:
        name = str(n.get("name") or n.get("id") or "").strip()
        nid = str(n.get("id") or name).strip()
        if not name:
            continue
        id_to_name[nid] = name
        quote = slice_quote(doc, n)
        if not quote:
            continue  # ungrounded -> dropped (rejected)
        concepts[name] = {
            "name": name,
            "quote": quote,
            "relations": [],
        }
    for e in edges:
        source = id_to_name.get(str(e.get("source") or "").strip())
        target = id_to_name.get(str(e.get("target") or "").strip())
        if not source or not target or source not in concepts or target not in concepts:
            continue
        if source == target:
            continue
        concepts[source]["relations"].append(
            {"relation": normalise_relation(str(e.get("relation") or "")), "target": target}
        )
    return {"concepts": list(concepts.values())}


def main() -> None:
    # Graphity runs workers with a cleared environment. Configuration reaches
    # this script as `KEY=VALUE` argv entries (`--worker-arg KEY=VALUE`),
    # applied before anything reads the environment; a bare path names a
    # frozen Graphify result JSON for offline validation.
    frozen_arg = None
    for arg in sys.argv[1:]:
        m = re.match(r"^([A-Z_][A-Z0-9_]*)=(.*)$", arg, re.DOTALL)
        if m:
            os.environ[m.group(1)] = m.group(2)
        elif arg.endswith(".json"):
            frozen_arg = arg
    if frozen_arg and not os.environ.get("GRAPHITY_GRAPHIFY_RESULT_JSON"):
        os.environ["GRAPHITY_GRAPHIFY_RESULT_JSON"] = frozen_arg
    prompt = sys.stdin.read()
    doc = document_from_prompt(prompt)
    result = graphify_result(doc)
    out = translate(doc, result)
    print(json.dumps(out))


if __name__ == "__main__":
    main()
