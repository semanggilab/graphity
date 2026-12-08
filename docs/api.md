# Graphity REST API reference

Versioned REST surface over the same core as the Graphity CLI and MCP server
(T3.07). The binary is `graphity-api`; the OpenAPI 3.1 document is served at
`/api/v1/openapi.json` and mirrors this page.

## Version policy

- The current stable prefix is **`/api/v1`**. Version bumps are reserved for
  breaking changes; additive changes (new optional request fields, new
  endpoints, new response fields) land inside `/api/v1` without a bump.
- Clients must ignore unknown response fields — that is what makes additive
  changes non-breaking.
- When an endpoint is deprecated, responses carry a `Deprecation` header and
  the documentation announces a `Sunset` date for at least one minor cycle
  before removal. Removal happens only at a new major prefix (`/api/v2`).
- The CLI, MCP and API share one service implementation; behaviour
  differences are bugs, not features.

## Authentication (T3.08)

Every `/api/v1` request except `GET /api/v1/openapi.json` requires
`Authorization: Bearer <token>`.

Tokens live in a JSON file passed with `--auth-tokens`:

```json
{"tokens":[
  {"token":"long-random-secret","workspaces":["*"]},
  {"token":"ops-readonly","workspaces":["health-is"]}
]}
```

- `workspaces` lists workspace **ids or slugs** the token may touch; `["*"]`
  is a wildcard. The check runs against the resolved workspace before any
  handler executes: an out-of-scope workspace is a `403` — never an empty
  result.
- Missing or unknown tokens are `401`s.
- The server **refuses to start** without `--auth-tokens`; there is no
  unauthenticated mode.
- Treat tokens as secrets: pass them via secret managers or restricted file
  permissions, never on command lines or in logs (Graphity logs carry
  identifiers only).

## TLS deployment guidance

- The server speaks plain HTTP and binds loopback by default
  (`127.0.0.1:8181`). That is the intended T3 deployment: local clients only.
- For remote access, put a reverse proxy (nginx, Caddy, or a cloud load
  balancer) in front that terminates TLS: proxy HTTPS on the outside,
  proxy_pass to `127.0.0.1:8181` on the inside. Do not expose the raw port.
- Set the proxy to require TLS 1.2+ and to forward the `Authorization`
  header unchanged — the API performs its own token and scope checks; the
  proxy must not strip them.
- Keep the token file readable only by the service account
  (`chmod 600`); backups inherit the same sensitivity.

## Request limits (T3.08)

| Limit | Value | Behaviour when exceeded |
|---|---|---|
| Header block | 16 KiB | `400 invalid_request` |
| Request body | 1 MiB | `413 payload_too_large` |
| Query text | 4096 chars | `400 invalid_request` |
| `limit` / `max_depth` | 1–100 / 0–3 | `400 invalid_request` |
| Concurrent connections | 32 | `503` until a slot frees |
| Per-token requests | `--rate-limit N` per 60 s (default 600; `0` disables) | `429 too_many_requests` |

## Error envelope

Every non-2xx response uses one stable shape:

```json
{"error": {"code": "invalid_request", "message": "human-readable detail"}}
```

Codes: `invalid_request` (400), `unauthorized` (401), `forbidden` (403),
`not_found` (404), `method_not_allowed` (405), `payload_too_large` (413),
`too_many_requests` (429), `internal` (500). Exit-code thinking carries over:
user mistakes are 4xx, everything else is `internal`.

## Idempotency for job submission

`POST /api/v1/workspaces/{workspace}/build` accepts an `Idempotency-Key`
header. The same key returns the same running job instead of starting a
second one — safe retries.

## Endpoints

| Method | Path | Auth | Description |
|---|---|---|---|
| GET | `/healthz` | none | Liveness probe |
| GET | `/api/v1/openapi.json` | none | OpenAPI 3.1 document |
| GET | `/api/v1/workspaces` | token (scoped) | Workspaces visible to the token |
| GET | `/api/v1/workspaces/{workspace}/projects` | token (scoped) | Projects of one workspace |
| POST | `/api/v1/workspaces/{workspace}/query` | token (scoped) | Bounded search: query, project/source filters, limit, max_depth, cursor, verify_freshness |
| POST | `/api/v1/workspaces/{workspace}/build` | token (scoped) | Start an indexing job (202, `Idempotency-Key` honoured) |
| GET | `/api/v1/jobs/{job_id}` | token | Job status: `running` / `succeeded` / `failed` |
| GET | `/api/v1/workspaces/{workspace}/stats` | token (scoped) | Node/edge counts of the workspace graph |

`{workspace}` accepts a workspace id or slug; unknown or out-of-scope
workspaces fail closed.

## Example

```console
$ curl -s -H 'Authorization: Bearer ops-readonly' \
    -H 'Content-Type: application/json' \
    -d '{"query":"retry policy","limit":10}' \
    http://127.0.0.1:8181/api/v1/workspaces/health-is/query
{"workspace_id":"...","generation":17,"freshness":"current","partial":false,
 "results":[...],"next_cursor":null,"warnings":[]}
```

## Operational notes

- The job registry is in-process: restarting `graphity-api` loses running
  job handles. Job results themselves live in the workspace graph DB.
- `graphity-api` serves read APIs plus indexing jobs; destructive workspace
  management (create/remove sources) stays a CLI operation today.

## Rust SDK (T3.09)

The official client is the `graphity-sdk` crate (workspace member `crates/graphity-sdk`):

```rust
use graphity_sdk::{GraphityClient, QueryParams};

let client = GraphityClient::connect("127.0.0.1", 8181, "ops-readonly")?;
let page = client.query("health-is", QueryParams::new("retry policy"))?;
let job = client.build("health-is", "srcdemo", true, Some("retry-1"))?;
let status = client.wait_job(&job.job_id, std::time::Duration::from_secs(60))?;
```

- Typed errors: every non-2xx is `SdkError::Api { status, code, message }`
  with the stable envelope code — branch on codes, never on strings.
- Additive compatibility: the client ignores unknown response fields, so
  server changes that only add fields never break released SDKs
  (`tests/t3_10a_compat.rs` pins this).
- Runnable example: `cargo run -p graphity-sdk --example query` with
  `GRAPHITY_API_ADDR`, `GRAPHITY_API_TOKEN`, `GRAPHITY_WORKSPACE` and
  `GRAPHITY_QUERY` set; exit codes mirror the CLI contract (4 = partial,
  3 = unauthorized, 2 = user error, 70 = connection).
