# ADR-0005: Modular single skill; specialized skills split only on evidence

- Status: Accepted (owner-directed via the 2026-12-10 skill-architecture
  review; measurement harness: `eval/agent-bench/skill_arch/`)
- Date: 2026-12-10

## Context

The agent skill (`skills/graphity/SKILL.md`) had grown into a 401-line
monolith covering every engine domain, so every activation paid the full
instruction cost regardless of the task. The 2026-12-10 review compared three
packagings: (A) single comprehensive skill, (B) eight independent skills, (C)
one modular skill with on-demand reference modules. All Graphity capabilities
share one engine, one database lifecycle, one scope model and one evidence
contract, which makes per-command skill boundaries artificial (a single port
workflow spans five of the eight proposed skills).

## Decision

1. **Architecture C**: one skill (`graphity`) whose `SKILL.md` is a
   ~140-line router (core rules, runtime/scope resolution, intent routing,
   execution policy, reporting) with all per-domain instructions in 18
   `references/*.md` modules and documented config shapes in
   `assets/templates/`. `graphity install --skill` ships the whole tree.
2. **No further split now.** Splitting `graphity-porting` /
   `graphity-assurance` into independent skills is deferred until there is
   evidence that those workflows are genuinely independent, namely ALL of:
   - repeated real-world use of the workflow in isolation (not as one step of
     a larger Graphity session);
   - instruction needs that diverge from the core (content the core never
     needs, or conflicts with it);
   - measured activation/routing cost that the modular references cannot
     express (checked with `eval/agent-bench/skill_arch`).
   "A command exists" is not evidence. No skill-per-command.
3. **Measured acceptance (2026-12-10)**: instruction-context reduction 52–64%
   for simple (1–2 module) workflows vs architecture A (target >= 50%, all
   pass); routing accuracy 98.1% (53/54) under the final route definitions on
   claude-haiku, with a fresh re-run against the final artifact pending
   provider quota. Numbers, method and validity limits:
   `eval/agent-bench/skill_arch/README.md`.

## Consequences

- Agents pay only the routed instruction cost; the core contract (evidence,
  non-invasiveness, isolation, freshness, "Graph First, Source Verified")
  stays in one place, so governance cannot drift between skills.
- Routing depends on the intent table staying in sync with the modules'
  own cross-pointers; `skill_arch` eval guards this (it caught the
  document-ingest under-route).
- Engine, CLI, database and MCP behaviour are unchanged; the MCP packaging
  contract test still pins `SKILL.md` to the live launch command and tools.
- If the evidence bar above is met later, a specialized skill must duplicate
  the core rules or reference them explicitly — duplication is the price of
  the split and is part of why the bar is deliberately high.
