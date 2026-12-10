# Troubleshooting

## Runtime resolution

- Use `graphity` if it is on PATH: `command -v graphity`.
- The repository ships a source-of-truth build; the canonical install lands in
  `~/.cargo/bin/graphity` via `cargo install --path crates/graphity-cli
  --force` (from the Graphity checkout).
- Inside the Graphity source checkout you can also run:
  `cargo run --quiet -p graphity-cli --bin graphity -- <subcommand>` or the
  release binary directly: `./target/release/graphity <subcommand>`.
- `--repo-root` may be passed globally (before the subcommand) or
  per-subcommand (after it); both work:
  `graphity --repo-root /path/to/repo index` ≡
  `graphity index --repo-root /path/to/repo`.
- If output mentions unknown flags or missing subcommands, verify the
  installed version against the checkout and re-install.

## Common symptoms

| Symptom | Check |
|---|---|
| Exit code 4 on query | partial/stale coverage — re-index, then `--verify-freshness` (`freshness.md`) |
| `resolver=dart_analyzer` missing | Dart analyzer sidecar absent; report the fallback reason instead of guessing |
| Ingest exited non-zero with stale files | `--max-calls` budget exhausted or worker failure (`semantic-extraction.md`); the run is partial |
| Empty or odd search results | run `check` (`freshness.md`); confirm `init` detected the right languages (`indexing.md`) |
| MCP tools missing | workspace tools need `graphity-mcp --graphity`; repo tools need `--repo-root` (`mcp.md`) |
| `update_graph` refused | server needs `GRAPHITY_MCP_ALLOW_WRITE=1` + `GRAPHITY_MCP_WRITE_WORKSPACES` (`mcp.md`) |

Exit-code contract: `docs/cli-exit-codes.md`. When escalating to the user,
report real outputs and which sidecars/indexers/workers were skipped.
