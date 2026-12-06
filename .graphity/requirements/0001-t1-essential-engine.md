# REQ-GRAPHITY-R01 Audit upstream dan foundation

Stage T1 (v0.1.0), module T1.01, verification V01.

Acceptance: Pinned commit builds; license inventory and adapter feasibility recorded.

# REQ-GRAPHITY-R02 Workspace registry dan source management

Stage T1 (v0.1.0), module T1.02, verification V02.

Acceptance: Two workspaces isolated; rename preserves ID; external roots registered.

## docs
- docs/graphity-overview.md
- docs/graphity-workspace.md

# REQ-GRAPHITY-R03 Canonical identity dan SQLite storage

Stage T1 (v0.1.0), module T1.03, verification V03.

Acceptance: Same relative path in two repos produces distinct IDs; atomic graph writes.

## docs
- docs/graphity-overview.md

# REQ-GRAPHITY-R04 File-level incremental indexing

Stage T1 (v0.1.0), module T1.04, verification V04.

Acceptance: Add modify delete rename and no-op fixtures equal clean rebuild.

## docs
- docs/graphity-workspace.md

# REQ-GRAPHITY-R05 Text and structured extraction

Stage T1 (v0.1.0), module T1.05, verification V05.

Acceptance: Markdown and configured structured formats yield anchored facts.

## docs
- docs/graphity-workspace.md

# REQ-GRAPHITY-R06 Graphify semantic adapter

Stage T1 (v0.1.0), module T1.06, verification V06.

Acceptance: Mock provider returns validated concepts; no graph.json; cache hit no call.

## docs
- docs/graphity-workspace.md

# REQ-GRAPHITY-R07 Section-level incremental extraction

Stage T1 (v0.1.0), module T1.07, verification V07.

Acceptance: One section edit reextracts only changed/invalidated sections.

## docs
- docs/graphity-workspace.md

# REQ-GRAPHITY-R08 Adaptive extraction controller

Stage T1 (v0.1.0), module T1.08, verification V08.

Acceptance: Structural mode makes zero model calls; budget exhaustion reports partial.

## docs
- docs/graphity-workspace.md

# REQ-GRAPHITY-R09 Advanced knowledge relationship resolver

Stage T1 (v0.1.0), module T1.09, verification V09.

Acceptance: Cross-repo and cross-project fixture resolves explicit links and flags ambiguity.

# REQ-GRAPHITY-R10 Evidence reconciliation and contradiction detection

Stage T1 (v0.1.0), module T1.10, verification V10.

Acceptance: Multi-evidence deletion preserves valid edge; conflicting values flagged.

## docs
- docs/graphity-overview.md

# REQ-GRAPHITY-R11 Query engine CLI MCP

Stage T1 (v0.1.0), module T1.11, verification V11.

Acceptance: Workspace-only query spans authorized projects; filters and limits respected.

## docs
- docs/graphity-workspace.md
- docs/graphity-mcp.md

# REQ-GRAPHITY-R12 Testing packaging and onboarding

Stage T1 (v0.1.0), module T1.12, verification V12.

Acceptance: Real project pilot passes release gate; backup restore and branch switch tested.

## docs
- docs/graphity-workspace.md
