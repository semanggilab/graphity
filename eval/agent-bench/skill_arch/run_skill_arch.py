#!/usr/bin/env python3
"""Run the skill-architecture A/C benchmark (eval/agent-bench companion).

Two subcommands:

`tokens`  Deterministic, zero model calls. Counts the always-loaded
          instruction context for architecture A (the pre-modular
          `SKILL.md` at `--baseline-ref`) vs architecture C (the slim
          routing core plus exactly the reference modules each task
          profile routes to), using an external tokenizer when available
          (gpt-tokenizer via NODE_PATH) and an exact byte count always.
          Emits `_token_report.json`.

`routing` For each routing task x seed, asks a headless backend to choose
          reference modules given ONLY the new SKILL.md, and saves one
          JSON record per run under `runs/`. Scoring lives in
          `score_skill_arch.py` so runs can be re-graded without
          re-spending model calls.

The ground truth in `skill_arch_tasks.json` mirrors the Intent Routing
table committed in `skills/graphity/SKILL.md`; it is not derived from a
model's opinion.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
SKILL = REPO / "skills" / "graphity"

NODE_TOKENIZER = (
    "const g=require('gpt-tokenizer');"
    "const s=require('fs').readFileSync(process.argv[1],'utf8');"
    "process.stdout.write(String(g.encode(s).length));"
)


def _run(cmd: list[str], timeout: int, cwd: Path | None = None) -> tuple[int, str, str]:
    proc = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, cwd=cwd)
    return proc.returncode, proc.stdout, proc.stderr


def load_cfg(path: Path) -> dict:
    with path.open(encoding="utf-8") as fh:
        return json.load(fh)


def git_show(ref: str, rel: str) -> str:
    code, out, err = _run(["git", "-C", str(REPO), "show", f"{ref}:{rel}"], 30)
    if code != 0:
        raise SystemExit(f"git show failed for {ref}:{rel}: {err.strip()}")
    return out


# ---------------------------------------------------------------- tokens


def count_tokens(path_or_text: str, *, is_path: bool, tokenizer: str) -> dict:
    report = {"bytes": 0, "chars": 0}
    import tempfile

    tmp = None
    try:
        if is_path:
            path = Path(path_or_text)
            text = path.read_text(encoding="utf-8")
            target = str(path)
        else:
            text = path_or_text
            target = None
        report["bytes"] = len(text.encode("utf-8"))
        report["chars"] = len(text)
        if tokenizer == "none":
            return report
        if tokenizer != "node":
            raise SystemExit(f"unknown tokenizer '{tokenizer}' (use: node|none)")
        if target is None:
            tf = tempfile.NamedTemporaryFile("w", suffix=".md", delete=False)
            tf.write(text)
            tf.close()
            target = tf.name
            tmp = target
        code, out, err = _run(["node", "-e", NODE_TOKENIZER, target], 60)
        if code != 0:
            report["tokenizer_error"] = (err or out).strip()[:200]
        else:
            report["tokens"] = int(out.strip())
        return report
    finally:
        if tmp:
            Path(tmp).unlink(missing_ok=True)


def cmd_tokens(args: argparse.Namespace) -> int:
    cfg = load_cfg(args.tasks)
    baseline_ref = args.baseline_ref or cfg["defaults"]["baseline_ref"]
    tokenizer = args.tokenizer

    old_skill = git_show(baseline_ref, "skills/graphity/SKILL.md")
    new_skill = (SKILL / "SKILL.md").read_text(encoding="utf-8")

    # Shared per-task overhead identical in both arms (the user request +
    # harness wrapper); measured on a fixed placeholder so the A/C delta
    # isolates the instruction packaging.
    overhead = "user request placeholder" * 4

    module_tokens: dict[str, dict] = {}
    for md in sorted((SKILL / "references").glob("*.md")):
        module_tokens[md.name] = count_tokens(str(md), is_path=True, tokenizer=tokenizer)

    old_counts = count_tokens(old_skill, is_path=False, tokenizer=tokenizer)
    new_counts = count_tokens(new_skill, is_path=False, tokenizer=tokenizer)
    oh_counts = count_tokens(overhead, is_path=False, tokenizer=tokenizer)

    def total(parts: list[dict]) -> dict:
        out = {}
        for key in ("bytes", "chars", "tokens"):
            vals = [p[key] for p in parts if key in p]
            if vals:
                out[key] = sum(vals)
        return out

    profiles = []
    for prof in cfg["token_profiles"]:
        missing = [m for m in prof["modules"] if m not in module_tokens]
        if missing:
            raise SystemExit(f"profile {prof['id']}: unknown modules {missing}")
        a = total([old_counts, oh_counts])
        c = total(
            [new_counts] + [module_tokens[m] for m in prof["modules"]] + [oh_counts]
        )
        reduction = {}
        for key in ("tokens", "bytes"):
            if key in a and key in c and a[key]:
                reduction[key] = round(1 - c[key] / a[key], 4)
        profiles.append(
            {
                "id": prof["id"],
                "modules": prof["modules"],
                "arch_a": a,
                "arch_c": c,
                "reduction": reduction,
                "meets_token_target": reduction.get("tokens", 0) >= 0.50
                or reduction.get("bytes", 0) >= 0.50,
            }
        )

    report = {
        "baseline_ref": baseline_ref,
        "tokenizer": tokenizer,
        "arch_a_skill": old_counts,
        "arch_c_skill": new_counts,
        "arch_c_modules": module_tokens,
        "shared_overhead": oh_counts,
        "profiles": profiles,
    }
    out = args.out or (HERE / "_token_report.json")
    out.write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")

    tok = "tokens" if "tokens" in new_counts else "bytes"
    print(f"tokenizer={tokenizer}  baseline_ref={baseline_ref}", file=sys.stderr)
    print(f"A (old SKILL.md):      {old_counts.get(tok)} {tok}", file=sys.stderr)
    print(f"C (new SKILL.md):      {new_counts.get(tok)} {tok}", file=sys.stderr)
    for p in profiles:
        r = p["reduction"].get(tok, 0)
        flag = "PASS" if p["meets_token_target"] else "FAIL"
        print(
            f"{p['id']:<24} A={p['arch_a'].get(tok):>6}  C={p['arch_c'].get(tok):>6}  "
            f"cut={r:6.1%}  modules={len(p['modules'])}  [{flag}]",
            file=sys.stderr,
        )
    return 0


# --------------------------------------------------------------- routing


def build_prompt(template: str, skill: str, task: str) -> str:
    return template.replace("{skill}", skill).replace("{task}", task)


def call_claude(prompt: str, model: str, timeout: int) -> dict:
    cmd = ["claude", "-p", prompt, "--output-format", "json"]
    if model:
        cmd += ["--model", model]
    code, out, err = _run(cmd, timeout)
    if code != 0:
        return {"ok": False, "error": f"exit={code}", "stderr": err[-400:]}
    try:
        payload = json.loads(out)
    except json.JSONDecodeError:
        return {"ok": False, "error": "non-JSON claude output", "raw": out[-400:]}
    usage = payload.get("usage") or {}
    models = sorted((payload.get("modelUsage") or {}).keys())
    return {
        "ok": True,
        "text": payload.get("result", ""),
        "input_tokens": usage.get("input_tokens"),
        "cache_read_input_tokens": usage.get("cache_read_input_tokens"),
        "cache_creation_input_tokens": usage.get("cache_creation_input_tokens"),
        "output_tokens": usage.get("output_tokens"),
        "cost_usd": payload.get("total_cost_usd"),
        "models": models,
        "duration_api_ms": payload.get("duration_api_ms"),
    }


def call_codex(prompt: str, model: str, timeout: int) -> dict:
    cmd = ["codex", "exec", "--sandbox", "read-only"]
    if model:
        cmd += ["-m", model]
    cmd.append(prompt)
    code, out, err = _run(cmd, timeout)
    if code != 0:
        return {"ok": False, "error": f"exit={code}", "stderr": err[-400:]}
    return {"ok": True, "text": out, "models": [model or "codex-default"]}


def call_cursor_agent(prompt: str, model: str, timeout: int) -> dict:
    """Same driver as run.py; parse the final assistant message from stream-json."""
    cmd = ["cursor-agent", "-p", prompt, "--output-format", "stream-json", "--force"]
    if model:
        cmd += ["--model", model]
    code, out, err = _run(cmd, timeout)
    if code != 0:
        return {"ok": False, "error": f"exit={code}", "stderr": err[-400:]}
    text = ""
    usage = {}
    for line in out.splitlines():
        try:
            evt = json.loads(line)
        except json.JSONDecodeError:
            continue
        if evt.get("type") == "result":
            text = evt.get("result", text)
            usage = evt.get("usage", usage) or usage
    return {"ok": True, "text": text, "usage": usage, "models": [model or "cursor-default"]}


BACKENDS = {"claude": call_claude, "codex": call_codex, "cursor-agent": call_cursor_agent}


def one_routing_run(task: dict, seed: int, *, skill_text: str, template: str,
                    backend: str, model: str, timeout: int, out_dir: Path) -> dict:
    prompt = build_prompt(template, skill_text, task["prompt"])
    started = time.monotonic()
    res = BACKENDS[backend](prompt, model, timeout)
    wall = round(time.monotonic() - started, 1)
    record = {
        "task": task["id"],
        "seed": seed,
        "backend": backend,
        "status": "ok" if res.get("ok") else f"error:{res.get('error')}",
        "wall_secs": wall,
        "reply": res.get("text", ""),
        "models": res.get("models", []),
        "cost_usd": res.get("cost_usd"),
    }
    for key in ("input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens"):
        if res.get(key) is not None:
            record[key] = res[key]
    (out_dir / f"{task['id']}__s{seed}.json").write_text(
        json.dumps(record, indent=2, ensure_ascii=False), encoding="utf-8"
    )
    return record


def cmd_routing(args: argparse.Namespace) -> int:
    cfg = load_cfg(args.tasks)
    backend = args.backend or cfg["defaults"]["backend"]
    if backend not in BACKENDS:
        raise SystemExit(f"unknown backend '{backend}'; available: {sorted(BACKENDS)}")
    model = args.model or cfg["defaults"].get("model", "")
    seeds = args.seeds if args.seeds is not None else int(cfg["defaults"].get("seeds", 3))
    timeout = args.timeout or int(cfg["defaults"].get("timeout_secs", 120))
    conc = args.concurrency if args.concurrency is not None else int(cfg["defaults"].get("concurrency", 4))
    template = cfg["routing_prompt_template"]
    skill_text = (SKILL / "SKILL.md").read_text(encoding="utf-8")

    tasks = cfg["routing_tasks"]
    if args.only:
        want = {t.strip() for t in args.only.split(",")}
        tasks = [t for t in tasks if t["id"] in want]
    out_dir = args.out or (HERE / "runs")
    out_dir.mkdir(parents=True, exist_ok=True)

    jobs = [(t, s) for t in tasks for s in range(1, seeds + 1)]
    print(
        f"backend={backend} model={model or '(default)'} tasks={len(tasks)} seeds={seeds} "
        f"=> {len(jobs)} run(s), concurrency={conc}",
        file=sys.stderr,
    )
    total_cost = 0.0
    failures = 0

    def work(job):
        t, s = job
        return one_routing_run(
            t, s, skill_text=skill_text, template=template, backend=backend,
            model=model, timeout=timeout, out_dir=out_dir,
        )

    with ThreadPoolExecutor(max_workers=conc) as pool:
        futures = {pool.submit(work, job): job for job in jobs}
        for n, fut in enumerate(as_completed(futures), 1):
            rec = fut.result()
            if rec["status"] != "ok":
                failures += 1
            total_cost += rec.get("cost_usd") or 0.0
            print(f"[{n}/{len(jobs)}] {rec['task']} s{rec['seed']}: {rec['status']} ({rec['wall_secs']}s)", file=sys.stderr)

    print(f"\ndone: {len(jobs)} runs, {failures} failed, reported cost ${total_cost:.2f}", file=sys.stderr)
    return 0 if failures == 0 else 1


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    sub = ap.add_subparsers(dest="cmd", required=True)

    tp = sub.add_parser("tokens", help="deterministic A/C instruction-token accounting")
    tp.add_argument("--tasks", type=Path, default=HERE / "skill_arch_tasks.json")
    tp.add_argument("--baseline-ref", default=None, help="git ref of architecture A (default: tasks.json)")
    tp.add_argument("--tokenizer", default="node", choices=["node", "none"],
                    help="node = gpt-tokenizer via NODE_PATH (fallback error recorded); none = bytes only")
    tp.add_argument("--out", type=Path, default=None)

    rp = sub.add_parser("routing", help="model-in-the-loop routing accuracy runs")
    rp.add_argument("--tasks", type=Path, default=HERE / "skill_arch_tasks.json")
    rp.add_argument("--backend", default=None, choices=sorted(BACKENDS))
    rp.add_argument("--model", default=None)
    rp.add_argument("--seeds", type=int, default=None)
    rp.add_argument("--timeout", type=int, default=None)
    rp.add_argument("--concurrency", type=int, default=None)
    rp.add_argument("--only", default=None, help="comma-separated routing task ids")
    rp.add_argument("--out", type=Path, default=None)

    args = ap.parse_args(argv)
    if args.cmd == "tokens":
        return cmd_tokens(args)
    return cmd_routing(args)


if __name__ == "__main__":
    raise SystemExit(main())
