#!/usr/bin/env python3
"""Score skill-architecture A/C benchmark runs.

Inputs
- `runs/` records from `run_skill_arch.py routing` (one JSON per task x seed).
- `_token_report.json` from `run_skill_arch.py tokens` (optional but expected).

Outputs a markdown report to stdout (and `--out` file): routing exact-set-match
accuracy vs the ground truth mirrored from the SKILL.md Intent Routing table,
micro precision/recall/F1 over chosen sets, parse failures, and the A/C token
reduction per task profile with the acceptance verdicts.

Run `python3 score_skill_arch.py --selftest` to validate the grader on a
synthetic fixture without spending any model calls.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent

_JSON_RE = re.compile(r"\{.*\}", re.DOTALL)


def extract_references(reply: str) -> tuple[list[str], str]:
    """Return (normalized module names, note) from a model reply.

    Normalization strips directories, quotes and whitespace; parse failure is
    reported, never silently dropped (a chat-formatted answer is a routing
    miss in practice, so it must be visible in the score).
    """
    m = _JSON_RE.search(reply)
    if not m:
        return [], "no JSON object found"
    try:
        obj = json.loads(m.group(0))
    except json.JSONDecodeError as exc:
        return [], f"invalid JSON: {exc}"
    refs = obj.get("references")
    if not isinstance(refs, list):
        return [], "JSON lacks a 'references' array"
    out = []
    for r in refs:
        if not isinstance(r, str):
            continue
        name = r.strip().strip("\"'`").rsplit("/", 1)[-1].lower()
        if name and not name.endswith(".md"):
            name += ".md"
        if name:
            out.append(name)
    return out, "ok"


def grade(chosen: list[str], truth: list[str], allowed_extra: list[str] | None = None) -> dict:
    c, t = set(chosen), set(truth)
    tp = len(c & t)
    precision = tp / len(c) if c else 0.0
    recall = tp / len(t) if t else 1.0
    f1 = (2 * precision * recall / (precision + recall)) if (precision + recall) else 0.0
    allowed = t | set(allowed_extra or [])
    # "acceptable": the truth set is fully selected and every extra module is
    # an explicitly policy-justified addition for that intent (allowed_extra).
    # This mirrors the skill's own contract (Execution Policy mandates
    # freshness checks), while "exact" stays the strict diagnostic.
    acceptable = t <= c <= allowed
    return {
        "exact": c == t,
        "acceptable": acceptable,
        "precision": round(precision, 4),
        "recall": round(recall, 4),
        "f1": round(f1, 4),
        "extra": sorted(c - t),
        "missing": sorted(t - c),
    }


def load_runs(runs_dir: Path, cfg: dict) -> list[dict]:
    spec = {t["id"]: t for t in cfg["routing_tasks"]}
    rows = []
    for f in sorted(runs_dir.glob("*__s*.json")):
        rec = json.loads(f.read_text(encoding="utf-8"))
        task = rec.get("task", f.name.split("__")[0])
        spec_t = spec.get(task)
        if spec_t is None:
            continue
        truth = spec_t["truth"]
        chosen, note = extract_references(rec.get("reply", "") or "")
        g = grade(chosen, truth, spec_t.get("allowed_extra"))
        rows.append({
            "task": task,
            "seed": rec.get("seed"),
            "status": rec.get("status"),
            "chosen": chosen,
            "truth": truth,
            "note": note,
            **g,
        })
    return rows


def cmd_score(args: argparse.Namespace) -> int:
    cfg = json.loads((args.tasks).read_text(encoding="utf-8"))
    runs_dir = args.runs or (HERE / "runs")
    rows = load_runs(runs_dir, cfg)
    if not rows:
        print("no routing runs found — run run_skill_arch.py routing first", file=sys.stderr)
        return 1

    n = len(rows)
    exact = sum(1 for r in rows if r["exact"] and r["status"] == "ok")
    acceptable = sum(1 for r in rows if r["acceptable"] and r["status"] == "ok")
    ok_rows = [r for r in rows if r["status"] == "ok"]
    parse_fail = sum(1 for r in rows if r["status"] == "ok" and r["note"] != "ok")
    micro_p = sum(r["precision"] for r in ok_rows) / len(ok_rows) if ok_rows else 0.0
    micro_r = sum(r["recall"] for r in ok_rows) / len(ok_rows) if ok_rows else 0.0
    micro_f1 = sum(r["f1"] for r in ok_rows) / len(ok_rows) if ok_rows else 0.0
    accuracy = exact / n if n else 0.0
    acc_acc = acceptable / n if n else 0.0

    lines: list[str] = []
    lines.append("# Skill architecture A/C — evaluation report")
    lines.append("")
    if args.note:
        lines.append(f"> {args.note}")
        lines.append("")
    lines.append("## Routing accuracy (architecture C)")
    lines.append("")
    lines.append(f"- runs scored: {n} (backend records in `runs/`)")
    lines.append(
        f"- **acceptable-routing accuracy: {acceptable}/{n} = {acc_acc:.1%}** "
        "(truth set fully selected, extras only from the task's policy-justified "
        "`allowed_extra` list) — acceptance criterion: >= 95%"
    )
    lines.append(
        f"- strict exact set-match: {exact}/{n} = {accuracy:.1%} (diagnostic; over-selection is visible here)"
    )
    lines.append(f"- micro precision: {micro_p:.1%} | recall: {micro_r:.1%} | F1: {micro_f1:.1%}")
    lines.append(f"- unparseable replies: {parse_fail}")
    lines.append("")
    lines.append("| task | seed | chosen | truth | exact | acceptable | P | R | note |")
    lines.append("|---|---|---|---|---|---|---|---|---|")
    for r in sorted(rows, key=lambda x: (x["task"], x["seed"] or 0)):
        lines.append(
            f"| {r['task']} | {r['seed']} | {', '.join(r['chosen']) or '—'} "
            f"| {', '.join(r['truth'])} | {'yes' if r['exact'] else 'no'} "
            f"| {'yes' if r['acceptable'] else 'no'} "
            f"| {r['precision']:.2f} | {r['recall']:.2f} | {r['note']} |"
        )

    token_report = args.token_report or (HERE / "_token_report.json")
    if token_report.exists():
        tr = json.loads(token_report.read_text(encoding="utf-8"))
        tok = "tokens" if "tokens" in tr.get("arch_c_skill", {}) else "bytes"
        lines.append("")
        lines.append("## Instruction context: A vs C")
        lines.append("")
        lines.append(f"- tokenizer: `{tr['tokenizer']}`; baseline ref: `{tr['baseline_ref']}`")
        lines.append(
            f"- architecture A (whole old SKILL.md): **{tr['arch_a_skill'].get(tok)} {tok}**"
        )
        lines.append(
            f"- architecture C core (new SKILL.md): {tr['arch_c_skill'].get(tok)} {tok}"
        )
        lines.append("")
        lines.append("| profile | routed modules | A (" + tok + ") | C (" + tok + ") | reduction | verdict (>=50%) |")
        lines.append("|---|---|---|---|---|---|")
        for p in tr["profiles"]:
            r = p["reduction"].get(tok, 0)
            lines.append(
                f"| {p['id']} | {', '.join(p['modules'])} | {p['arch_a'].get(tok)} "
                f"| {p['arch_c'].get(tok)} | {r:.1%} | {'PASS' if p['meets_token_target'] else 'FAIL'} |"
            )
    else:
        lines.append("")
        lines.append("## Instruction context: A vs C")
        lines.append("")
        lines.append("no `_token_report.json` found — run `run_skill_arch.py tokens` first")

    text = "\n".join(lines) + "\n"
    print(text)
    if args.out:
        args.out.write_text(text, encoding="utf-8")
    return 0


def _selftest() -> int:
    sample = 'Sure! {"references": ["references/query.md", "freshness"]} hope that helps'
    chosen, note = extract_references(sample)
    assert note == "ok", note
    assert chosen == ["query.md", "freshness.md"], chosen
    g = grade(chosen, ["query.md", "freshness.md"])
    assert g["exact"] and g["acceptable"] and g["precision"] == 1.0 and g["recall"] == 1.0, g
    g2 = grade(["query.md"], ["query.md", "freshness.md"])
    assert not g2["exact"] and g2["precision"] == 1.0 and g2["recall"] == 0.5, g2
    g3 = grade(["query.md", "admin.md"], ["query.md"])
    assert not g3["exact"] and g3["precision"] == 0.5 and g3["recall"] == 1.0, g3
    g4 = grade(["query.md", "freshness.md"], ["query.md"], ["freshness.md"])
    assert g4["acceptable"] and not g4["exact"], g4
    g5 = grade(["query.md", "admin.md"], ["query.md"], ["freshness.md"])
    assert not g5["acceptable"], g5
    chosen4, note4 = extract_references("I would read the docs first.")
    assert chosen4 == [] and note4 == "no JSON object found", (chosen4, note4)
    chosen5, note5 = extract_references('{"references": "query.md"}')
    assert chosen5 == [] and note5 == "JSON lacks a 'references' array", (chosen5, note5)
    print("selftest ok")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--runs", type=Path, default=None)
    ap.add_argument("--tasks", type=Path, default=HERE / "skill_arch_tasks.json")
    ap.add_argument("--token-report", type=Path, default=None)
    ap.add_argument("--out", type=Path, default=None)
    ap.add_argument("--note", default=None, help="provenance note quoted at the top of the report")
    ap.add_argument("--selftest", action="store_true")
    args = ap.parse_args(argv)
    if args.selftest:
        return _selftest()
    return cmd_score(args)


if __name__ == "__main__":
    raise SystemExit(main())
