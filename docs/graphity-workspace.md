# Graphity workspace guide

How to register, ingest, query and back up a Graphity workspace. Commands use
the `graphity` binary.

## Onboarding

`$GRAPHITY_HOME` defaults to `~/.graphity` and must be private to the current
user.

```sh
graphity workspace create my-workspace
graphity project add --workspace my-workspace my-project
graphity source add --workspace my-workspace --project my-project \
  --name docs --path /absolute/path/to/docs --kind documentation
graphity ingest --workspace my-workspace --source docs --mode structural
graphity query --workspace my-workspace --verify-freshness "search terms"
```

Omit `--project` when adding a source to share it within the workspace.

## Ingest

`ingest --workspace <ws> --source <source> [--json]` incrementally indexes text
and structured documents (Markdown, text, HTML, JSON, YAML, TOML, XML, SQL),
PDF/DOCX/PPTX/XLSX files (see [graphity-office-media.md](graphity-office-media.md))
and supported code files into source-scoped structural symbols. Code extraction uses
tree-sitter and never runs the indexed code; complete call/import resolution is
not provided yet.

Extraction runs in parallel (`--jobs` / `GRAPHITY_JOBS`) before the writer
lock is taken; commits are serialized per workspace and never block readers.
The full pipeline — delta planning, dependency invalidation, chunked atomic
commits, concurrency knobs and failure semantics — is documented in
[graphity-ingest.md](graphity-ingest.md).

- A second run with no changes extracts nothing and publishes no generation.
- Symlinks are not followed, oversized files are skipped, and a file that
  changes between scan and extraction stays stale and is retried.
- Declarations that cannot be told apart by their extracted signatures stay
  stale and are reported as failed rather than given unstable identities.

| Mode | Model use |
|---|---|
| `structural` | Never calls a model. |
| `semantic` | Sends sections to the configured worker. |
| `adaptive` (default) | Sends only prose-like sections. |
| `deep` | Two independent passes; keeps what both confirm. |

`--max-calls N` is the per-run model budget. When it is exhausted the remaining
sections are reported as `deferred`, the file stays stale and the run exits
non-zero (`"partial": true` with `--json`); the next run does only the remaining
work. Transient worker failures retry with exponential backoff (3 attempts).

### Semantic worker

`--semantic-worker /abs/path --worker-arg ...` runs a local worker: prompt on
stdin, JSON on stdout, empty environment, hard timeout, output cap. Results are
grounded `Concept` candidates, never facts. A worker declared
`--worker-external` is refused unless `--allow-external` is given. Only generic
command workers are supported; Graphify has not been audited.

## Query

```text
graphity query --workspace <ws> [--project <p>] [--source <s>]
  [--limit N] [--max-depth N] [--cursor <c>] [--verify-freshness] <query>
```

Output is JSON. Results and traversal are bounded, evidence IDs are
scope-filtered, and cursors are bound to the query scope and graph generation.

Freshness is `unknown` by default (`stale` when a known change is detected) and
the response is partial, so the command exits `4`. `--verify-freshness` compares
source file hashes with the indexed manifest, reading at most 1,000 files, 16 MiB
total, 2 MiB per file and 10,000 directory entries across at most eight sources;
it never extracts or calls a model. Unsupported files, symlinks, errors,
incomplete indexing and exceeded limits leave coverage unknown. For ordinary
repositories with an in-root `.git`, ingest records the Git revision and branch
and query reports `stale` if they change. A `current` result describes file
content when observed, not semantic completeness or proof of a claim or test.

## Backup and recovery

With writers stopped where practical:

```sh
graphity backup --workspace my-workspace /new/bundle-dir
graphity restore /new/bundle-dir /new/home-dir

# Encrypted at rest: passphrase from an environment variable, never argv.
export GRAPHITY_BACKUP_PASSPHRASE='...'
graphity backup --workspace my-workspace --passphrase-env GRAPHITY_BACKUP_PASSPHRASE /new/bundle-dir
graphity restore /new/bundle-dir --passphrase-env GRAPHITY_BACKUP_PASSPHRASE /new/home-dir
```

- The destination must not exist; the bundle is created with owner-only
  permissions. Backup takes SQLite writer locks and fails if it cannot get them.
  It excludes source files and other workspaces.
- With `--passphrase-env`, the bundle stores only age ciphertext (scrypt +
  ChaCha20-Poly1305) and no plaintext database; the restore re-verifies the
  plaintext checksums after decryption, and a wrong passphrase leaves no
  destination behind. Losing the passphrase loses the bundle.
- Restore validates checksums, SQLite integrity, foreign keys and workspace
  identity, and never overwrites an existing directory or swaps the original.
  Checksums detect accidental change; they do not authenticate a bundle.
- Set `GRAPHITY_HOME` to the restored directory and check source paths and
  freshness before use. Treat bundles as sensitive; permissions are not
  encryption. Each SQLite file in a bundle is limited to 4 GiB.
- Backup/restore accepts complete graph schemas 7 through 11. For an upgrade,
  back up with a compatible binary, restore into a separate directory, run
  `ingest` there with the newer binary and verify before any replacement. If a
  crash interrupts either command, remove only the incomplete destination.

## MCP

`graphity-mcp --graphity` exposes the same query service; see
[graphity-mcp.md](graphity-mcp.md). Updates are disabled unless
`GRAPHITY_MCP_ALLOW_WRITE=1` and `GRAPHITY_MCP_WRITE_WORKSPACES` (comma-separated
workspace UUIDs) are set.

## Legacy repository mode

The inherited commands (`init`, `index`, `search`, `check`, `trace`, `impact`,
`dead-code`, …) work on a single repository, read `.graphity.yaml` and write
`.graphity/`. They are not workspace-scoped and are scheduled for migration;
do not mix them with workspace data.
