# AI Business-Logic Candidates

Evidence-then-confirm workflow: the AI proposes, the human decides.

1. Produce an evidence pack:

```bash
graphity --repo-root /path/to/repo propose --pretty --out /tmp/groundgraph-evidence.json
# (alias: `connect propose` in older builds)
```

2. As the agent, read the pack and produce business-logic candidates in the
   user's language: concise description, evidence files/symbols/tests,
   confidence + rationale, risks/open questions — no claims of confirmation.
3. Save to `.graphity/candidates/business_logic.yaml` only when the user asks.
   Do not edit target source files.
4. Present candidates in natural language; ask the user to confirm / reject /
   needs-changes / pending.
5. Apply decisions, then re-index and re-render:

```bash
graphity --repo-root /path/to/repo candidate review <id> --accept --note "confirmed by user"
graphity --repo-root /path/to/repo index
graphity --repo-root /path/to/repo logic
graphity --repo-root /path/to/repo graph --format html --view business
```

Rules:

- Treat AI business logic as `candidate` until a human accepts it; confirmed
  relationships live only in Graphity-owned files (`.graphity/links.yaml`,
  `.graphity/requirements.yaml`, `.graphity/candidates/`).
- Candidates are exposed via MCP `context_pack` / `explain_symbol`; there are
  no separate candidate tools (`mcp.md`).
- Confirmed results render via `business-doc` (`traceability.md`).
