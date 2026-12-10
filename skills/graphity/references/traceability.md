# Traceability and Drift

Requirement-scoped retrieval keeps code, docs and requirements connected with
evidence:

```bash
graphity --repo-root /path/to/repo slice REQ-EXAMPLE-001
graphity --repo-root /path/to/repo context REQ-EXAMPLE-001 --json
graphity --repo-root /path/to/repo business-doc            # render confirmed candidates + evidence
graphity --repo-root /path/to/repo feature-pack --requirement REQ-XYZ
```

- MCP `check_drift` flags divergence after docs, requirements, tests or
  public-API changes (`mcp.md`).
- Requirement links confirmed by humans live in Graphity-owned files
  (`.graphity/requirements.yaml`); AI-proposed links are candidates until
  accepted (`business-candidates.md`).
- Reported coverage is evidence-based, never proof of implementation or of a
  passing test; label gaps, truncation and stale scope explicitly.
