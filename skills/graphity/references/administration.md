# Administration: Statistics, Backup, Housekeeping

## Command statistics

Every command run auto-appends a record to `.graphity/stats.jsonl`
(invocations, total/avg/max duration, failures, per-command metrics such as
nodes/columns/coverage). Summarize with:

```bash
graphity --repo-root /path/to/repo stats
graphity --repo-root /path/to/repo stats --json
graphity --repo-root /path/to/repo stats --reset
```

## Workspace backup and restore

```bash
graphity backup --workspace <ws> <new-dir>
graphity restore <bundle> <new-home>
```

- Restore into a new location, then check freshness before use
  (`freshness.md`).
- Treat bundles as sensitive (`workspace.md`).

## REST, SDK and other integrations

For REST API, SDK, provider configuration, installation and integration,
consult `docs/README.md` and the installed command's `--help` before choosing
a workflow.
