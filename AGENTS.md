# AGENTS.md

## Collaboration conventions

- Git commit messages are written in English (owner decision, replacing the earlier Chinese convention). Use Conventional Commits and add the task ID when the change belongs to a task.
- Development is test-driven: new behavior must first have a failing test, then the minimal code to make it pass.
- Acceptance is based on real command output; never replace test results with unverified verbal conclusions.
- Name matches, node/edge counts and heuristic relations are not proof of business equivalence or migration completeness. Exported relations keep their source, confidence and evidence; truncated, missing and unresolved scope must be clearly labeled.
- This repository is Graphity (remote semanggilab/graphity). Whether it is public is for the owner to confirm; treat it as "possibly public". The upstream GroundGraph conventions about "migration work packages / customer delivery / public repository" no longer apply. Customer source code, credentials, the private specification (`docs/`) and runtime data (`~/.graphity/`) must still never be committed to this repository.
- Heuristic relations must be candidates; unresolved, truncated and stale snapshots must not be disguised as established facts or proof of completion. Identity (including overloads), assertions, provenance and verification status must be updated consistently.
- Visualization only projects authoritative data; it does not create separate SQL export rules or recompute approval results. Filters and capacity limits must be visible.
