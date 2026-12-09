# Install the Graphity AI Skill

This package includes a skill for Codex, Claude Code, Kilo Code and OpenCode.
The skill uses the Graphity CLI by default and can use a configured MCP server
when requested.

## Install

```bash
graphity install --skill --location global
```

Select clients with `--agent codex,claude,kilo,opencode,agents`, choose `--location
local` for a project, or add `--dry-run` to preview the destinations. Existing
customized skill files are preserved. Configure MCP separately in your client
when you want to use MCP instead of the CLI. To install via MCP, launch
`graphity-mcp --graphity` with `GRAPHITY_MCP_ALLOW_SKILL_INSTALL=1` in the
server environment and call `install_skill` with an `agent` value of `codex`,
`claude`, `kilo`, `opencode`, or `agents`. The `agents` target uses
`.agents/skills/graphity` under the project or user home. Set `dry_run` to `true` to preview the path.
The destination is under the server user's home directory.

## Verify

Start a new Codex session and ask:

```text
Use $graphity to index this repository, generate a graph, and summarize candidate business logic for review.
```

The skill should guide the agent to:

- run `graphity init/index/check/logic`
- generate graph HTML or JSON
- prefer `graphity search "<query>" --format html` for human-readable local subgraphs
- run `graphity dead-code` only as a confidence-ranked candidate report
- keep AI-generated business logic as candidates
- avoid asking for code or document annotations
- report real command outputs and sidecar status

## Important Boundary

The skill does not make AI output authoritative. It instructs agents to treat:

- deterministic graph rows as facts
- AI-generated business descriptions as candidates
- human-reviewed items as confirmed

For dead-code analysis, the skill also tells agents:

- `high`, `medium`, and `low` are confidence buckets, not delete instructions.
- `--include-tests` means orphan test facts are reported; test helper functions
  are not production dead-code findings.
- Agents must inspect search/focus graph evidence before suggesting removal.
  They must not ask users to add `@used` or other annotations to code, tests,
  or docs.
