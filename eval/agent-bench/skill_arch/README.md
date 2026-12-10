# Skill-architecture A/C benchmark

Evaluates the two candidate packagings of the Graphity agent skill named in the
2026-12-10 architecture review, with the acceptance criteria proposed there:

- **Architecture A** — the pre-modular single comprehensive `SKILL.md`
  (401 lines), fully loaded on every activation. Available at git ref
  `6b0f476~1` (parent of the modular-skill commit).
- **Architecture C** — the modular single skill: slim routing core
  (`skills/graphity/SKILL.md`) plus 18 on-demand `references/*.md` modules
  (progressive disclosure).

Acceptance criteria (from the review):

| indicator | target | scope |
|---|---|---|
| routing / workflow-selection accuracy | >= 95% | architecture C |
| instruction-context reduction vs A | >= 50% | simple tasks (1–2 routed modules) |

Splitting further into `graphity-porting` / `graphity-assurance` skills is
**deferred** until there is evidence of genuinely independent workflows
(see `docs/adr/0005-modular-skill-architecture.md`).

## What is measured, and how

1. **Instruction-context consumption (`tokens`)** — deterministic, zero model
   calls. Counts architecture A's always-loaded context (the whole old
   `SKILL.md`) against architecture C's context per task profile (new
   `SKILL.md` + exactly the modules its routing table selects), plus an
   identical small shared overhead in both arms. Tokenizer: `gpt-tokenizer`
   (cl100k) via `NODE_PATH` when available; exact UTF-8 byte counts always.
   The **reduction ratio** is the acceptance quantity, so the tokenizer proxy
   only shifts absolute numbers, not the A/C comparison.
2. **Routing accuracy (`routing`)** — for each of 18 user-style requests ×
   seeds, a headless backend receives ONLY the new `SKILL.md` and must name
   the reference modules to read (the skill's Level-2→Level-3 decision).
   Ground truth mirrors the committed Intent Routing table — never a model's
   opinion. Two tiers are reported:
   - **acceptable** (acceptance metric): truth set fully selected, and any
     extras come from the task's policy-justified `allowed_extra` list
     (e.g. `freshness.md` alongside query intents, because the Execution
     Policy itself mandates freshness checks);
   - **strict exact set-match** (diagnostic): over-selection is visible here.

   Parse failures are scored as misses, never dropped.

## Running

```bash
# 1) deterministic token accounting (no model calls)
NODE_PATH=/path/to/gpt-tokenizer/node_modules \
  python3 run_skill_arch.py tokens            # writes _token_report.json

# 2) routing runs (spends model calls; ~$5 for 54 runs on claude-haiku)
python3 run_skill_arch.py routing --backend claude --seeds 3 --concurrency 4
#   backends: claude | codex | cursor-agent (claude and codex need their CLI logins)

# 3) score and render the report
python3 score_skill_arch.py --out _eval_report.md --note '...provenance...'
python3 score_skill_arch.py --selftest
```

Run records are kept verbatim under `runs_iter*/` as raw evidence.

## Results (2026-12-10)

### Instruction-context reduction — PASS for simple tasks

Architecture A = **5,685 tokens**; architecture C core = **1,796 tokens**.
Per profile (`_token_report.json` for full numbers):

| profile | modules | A (tokens) | C (tokens) | reduction | verdict (>=50%) |
|---|---|---|---|---|---|
| p1_locate_symbol | query.md | 5,697 | 2,425 | 57.4% | PASS |
| p2_freshness_check | freshness.md | 5,697 | 2,045 | 64.1% | PASS |
| p3_context_before_edit | context-retrieval + impact | 5,697 | 2,208 | 61.2% | PASS |
| p4_understand_codebase | workspace + indexing + query | 5,697 | 3,408 | 40.2% | **FAIL** |
| p5_document_ingest | document-intelligence + workspace | 5,697 | 2,463 | 56.8% | PASS |
| p6_port_slice | porting.md | 5,697 | 2,710 | 52.4% | PASS |
| p7_semantic_setup | semantic-extraction.md | 5,697 | 2,699 | 52.6% | PASS |

Every simple (1–2 module) workflow clears the 50% bar with 52–65% cuts. The
one miss is the heaviest composite (three-module onboarding) at 40.2% —
expected: it loads half of the domain surface by design. The review scoped the
50% criterion to *simple* tasks, which all pass. Even so, C's worst profile
still beats A by 2,289 tokens.

### Routing accuracy — 98.1% after two documented iterations, fresh v3 run pending

Iteration history (all measured, records kept in `runs_iter1/`, `runs_iter2/`):

| iteration | artifact change | backend | acceptable | strict exact | micro P / R / F1 |
|---|---|---|---|---|---|
| v1 | initial routing table | claude-haiku | 32/54 = 59.3% | 26/54 = 48.1% | 74% / 100% / 83% |
| v2 | + selection-rules paragraph ("smallest set"; freshness is policy, not a module) | claude-haiku | 50/54 = 92.6% | 50/54 = 92.6% | 97% / 99% / 98% |
| v3 | routing-table row-8 fix: document ingest routes to `document-intelligence.md` + `workspace.md` (the cross-pointer already existed inside `document-intelligence.md` itself — the eval surfaced a real table/module inconsistency) | (same runs re-graded under the corrected truth) | **53/54 = 98.1%** | 53/54 = 98.1% | 100% / 99% / 99.6% |

The v3 number grades the v2 *replies* under the corrected route definition —
legitimate because every intent except r08 was answered against unchanged
instructions, and r08's model replies already matched the corrected route
without seeing it. What is **not** yet evidenced is a fresh run against the
final `SKILL.md` (v3 artifact): both `claude` and `codex` CLI logins hit
provider weekly limits on 2026-12-10 (reset 2026-12-14). Re-run step (2) and
(3) above; expect ~$5 and ~2 minutes. The remaining known miss is r01 seed 2
(`query.md` omitted on onboarding, 1/3 seeds) — a table-wording tension, not
hedging.

### Threats to validity (read before quoting these numbers)

- Routing evaluates the routing *decision* only (Level-2→Level-3), not
  end-to-end task success with tools; agent-bench's grep-vs-graphity tasks
  (`../tasks.json`) remain the behavioral benchmark.
- The routing ground truth mirrors the committed table by construction;
  it can only certify consistency with the table, not that the table itself
  routes to the *best* modules. The r08 finding shows the eval does catch
  table↔module inconsistencies, which is the failure mode that matters here.
- Token counts use a GPT-family tokenizer as a proxy (Claude's tokenizer is
  not public); ratios are robust, absolutes are approximate.
- N = 54 (18 intents × 3 seeds), one backend, one model version. Re-run with
  `--seeds` and both backends before treating 98.1% as stable.
- Prompt-injection risk: routing runs embed SKILL.md content in the prompt;
  that content is repository-controlled and contains no untrusted input.
