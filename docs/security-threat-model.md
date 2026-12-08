# Security threat model and hardening controls (T3.02 / R20)

Status: draft control inventory; T3.02 and the Graphity 1.0 release gate are
not complete. This document maps
the threats in `docs/spec/06-security-operations.md` to the concrete controls
shipped in the repository, records the release supply-chain steps, and states
the IP-protection position. It makes no IP-protection score or guarantee claim.
The required 14-path IP assessment and owner-approved policy remain release
gates; they have not been demonstrated by this inventory.

## 1. Threat → control mapping

| Threat | Control(s) in this repository | Evidence / tests |
|---|---|---|
| Cross-workspace leak | One graph database per workspace; every query resolves through `graphity-store` scoped selectors; unknown/foreign scopes fail closed | `crates/graphity-store/src/scoped.rs` + `t1_03` migration tests; `t1_11b_workspace.rs`; API layer adds scoped tokens (T3.08) |
| Path traversal / symlink | `confine_under_root` for config storage paths; `source_scan` never follows symlinks; `read_confined` (device/inode identity); backup/restore refuse symlinked bundles and destinations | `crates/graphity-engine/tests/t3_02a_security.rs` (storage escape, docs symlink), `crates/graphity-store/tests/t3_02a_hardening.rs` (symlink restore), `source_scan.rs` unit tests |
| Prompt injection | Document content is fenced data in the semantic prompt; replies are schema-validated; nothing in a reply is executed; provider negotiation is JSON-lines with fail-closed op dispatch | `semantic_adapter.rs` prompt + validation; `provider_protocol.rs`; `t3_01a`/`t3_01b` provider suites |
| Sensitive source disclosure | Secrets in diagnostics are redacted before output; provider stderr is redacted; MCP errors are path+secret redacted; cloud egress requires explicit external opt-in per workspace policy | `crates/graphity-engine/src/redact.rs` (unit suite), `command_provider.rs`, `graphity-mcp/src/server.rs`, `t3_02a_security.rs` end-to-end |
| Malicious documents | Bounded parsers: input caps, output caps, wall-clock timeouts, process groups, cleared environment for every spawned worker | `command_provider.rs` caps; `provider_manifest.rs` validated bounds; `office_extract`/`media_extract` limits (T2.01/T2.02) |
| DB corruption | Single-writer bulk transactions (all-or-nothing ingest), consistent `VACUUM INTO` backups under writer locks, checksummed bundles, restore only into fresh homes, retention keeping N verified bundles | `store::backup` (T1.12), `apply_backup_retention` (T3.03), `t1_12a_backup.rs`, `t3_03a_backup_observability.rs` restore drill |
| Supply chain | Pinned toolchain (`rust-toolchain.toml`), committed `Cargo.lock`, `--locked` everywhere, `cargo deny` (licenses/advisories/bans) and `cargo audit` in the gate and CI, SBOM generation from the locked graph | `scripts/sbom.sh`, `deny.toml`, gate `cargo-deny`/`cargo-audit` steps, `docs/audit/evidence/gates/*` |
| Signed releases | `scripts/release_manifest.sh` emits `SHA256SUMS` over release artifacts and signs them with minisign or gpg when a tool+key exist; unsigned manifests are recorded as unsigned, never faked | `scripts/release_manifest.sh`; packaging workflows under `.github/workflows` record the produced manifest |
| Provider over-privilege | Versioned provider manifests declare permissions; unknown capabilities/fields are rejected and providers declaring themselves external require policy opt-in. Network and filesystem declarations are not sandbox-enforced | `provider_manifest.rs`, `t3_01b_providers.rs` permission tests |
| Unauthorized local access | Workspace homes, bundles and restored homes are created 0700/0600 | `t3_02a_hardening.rs` permission assertions |

## 2. Residual risks (explicit)

- Redaction is pattern-based: credential shapes not in the list can pass into
  diagnostics. It reduces but does not eliminate disclosure risk.
- Provider network and filesystem permissions are declarations, not enforced
  sandbox boundaries. A worker can have ambient access regardless of a
  `network: false` or `filesystem: none` declaration. Host-level isolation
  is required, and enforcement and adverse tests remain outstanding.
- Local SQLite files are owner-readable only by creation mode; operators on
  shared hosts must still restrict host accounts.

## 3. IP protection position

Graphity keeps source originals authoritative on the operator's machine and
indexes them locally. Providers that declare themselves external require an
explicit policy, but an unsandboxed worker can bypass that declaration. This
is **not** a guarantee that indexed content cannot be
extracted by a local operator, an external provider the operator opts into, or
a compromised host. No resistance score is claimed here. The required
assessment must establish
at least 7/10 for each of the 14 paths and each supported configuration before
the affected release profile can pass its IP gate.

## 4. Release checklist (supply chain)

1. `cargo build --release --locked` from a clean archive of the release commit.
2. `scripts/sbom.sh` → `reports/sbom.json` (+ `cargo deny check licenses`).
3. Package artifacts (`scripts/release_*.sh`), then
   `scripts/release_manifest.sh <artifact-dir>` → `SHA256SUMS` (+ signature).
4. Gate: `scripts/verify_gate.sh` (fmt/clippy/tests/deny/audit) on the exact
   commit; CI must be green on the same commit.
5. Installer (T3.06) verifies checksums against `SHA256SUMS` before install and
   backs up the previous schema before upgrade.
