# Port / Rewrite Workflow

The suite for reproducing one implementation in another language/stack (e.g.
Java→Go) with measurable fidelity. Index BOTH repos first (`index` +
`schema-index` in each, `indexing.md`), then compare their `graph.db` files.

## 1. Understand a feature before rewriting

Pull everything an agent needs in one self-contained pack (symbols, behavior
facts, internal/external edges, constants, data contract, test suggestions):

```bash
graphity --repo-root /path/to/source feature-pack --path <dir/prefix> --text
graphity --repo-root /path/to/source feature-pack --requirement REQ-XYZ        # JSON for agent consumption
```

## 2. Behavior facts / purity / constants / contract

Recover what the graph alone does not show (`code-intelligence.md`):

```bash
graphity --repo-root /path/to/source facts <symbol-or-path>
graphity --repo-root /path/to/source purity
graphity --repo-root /path/to/source constants            # every literal + all occurrences
graphity --repo-root /path/to/source contract             # CREATE TABLE schema + obj['key'] ?? default
graphity --repo-root /path/to/source suggest-tests <symbol>
```

## 3. Port-coverage ledger

Which source symbols are ported / missing / target-only. Use `--ignore-case`
for Java→Go (PascalCase) and a `--port-map` YAML to count renamed symbols
(template: `assets/templates/port-map.yaml`):

```bash
graphity port-coverage \
  --source-db /path/to/java/.graphity/graph.db \
  --target-db /path/to/go/.graphity/graph.db \
  --ignore-case --port-map /path/to/go/docs/port-map.yaml --json
```

Scope the **source denominator** to one slice when porting a microservice out
of a monolith — `--source-include`/`--source-exclude` are path globs applied to
the **source side only** (the target's `extra` list is untouched), so coverage
% reflects just that slice's progress instead of the whole monolith:

```bash
# measure only the craft microservice's port progress
graphity port-coverage --source-db java/.graphity/graph.db --target-db go/.graphity/graph.db \
  --ignore-case --source-include '**/rcmtm-cloud-craft/**' --source-exclude '**/generated/**' --json
```

(`--exclude` differs: it drops paths from *both* sides. Use
`--source-include`/`--source-exclude` for denominator scoping, `--exclude` for
noise that exists in both trees.)

`port-map.yaml` shape:

```yaml
aliases:
  selectCraftTree: SelectCraftTree
  getCraftRecommendsByCloth: RecommendsByCloth
```

## 4. Business-graph equivalence

Quantify that a target slice equivalently replaces a source slice (node counts
by kind/family, internal edges, name coverage, AND table/column coverage from
`schema-index`). JSON is meant to be fed to an AI to walk sub-graphs and prove
equivalence with numbers:

```bash
graphity graph-equiv \
  --source-db /path/to/java/.graphity/graph.db \
  --target-db /path/to/go/.graphity/graph.db \
  --source-scope "rcmtm-cloud-craft/**" --target-scope "internal/**" --json
```

Read `tables.matched_tables` / `missing_tables` / `per_table[].coverage` to
report schema fidelity. Declare any non-modeled columns as explicit fidelity
gaps rather than silently dropping them.

## 5. Spiral to convergence

After porting a slice, re-index the target and re-run `port-coverage` /
`graph-equiv` to show progress. When the tool itself misreports something
during a real port, fix Graphity, rebuild
(`cargo install --path crates/graphity-cli --force`), re-index, and re-compare.

Name matches, node/edge counts and heuristic relations are not proof of
business equivalence; keep the evidence contract from Core Rules.
