# Graphity Code Evidence Workbench

Inspect a symbol's upstream and downstream, its relation evidence and its migration destination. Uses native DOM / SVG, with no runtime npm dependency, CDN, WebGL or `eval`.

```sh
cargo build --locked -p graphity-cli
./target/debug/graphity --repo-root /path/to/repo graph --format web --out /tmp/graph.html
```

`graph.html` is a single file that opens offline. `--format html` uses the same page and keeps the curated view's filters; `--format web` exports every node by default (including isolated nodes). Passing `--view`, `--focus` or `--max-nodes` uses the same curated filtering pipeline instead of silently ignoring the flags.

The page supports:

- Searching by name, path or full ID and filtering by kind; the list loads in batches and never drops isolated nodes from the data.
- Tracing 1–3 levels upstream, downstream or both from a selected symbol. At most 25 nodes are drawn at once; truncation and turned-off relation kinds are shown explicitly. Large graphs scroll, and “Fit width” scales to the container.
- Clicking a relation to see each raw assertion's source, status, confidence, evidence and resolver. Several pieces of evidence for the same endpoints and relation are kept side by side.
- Loading `feature-pack.json`, `trace --json` or `graph --format json`. Out-of-scope endpoints, export limitations and relations without evidence are listed under “To verify”.
- Opening `migration.json` together with the JSON report from `migration.py check`. A report only shows a valid check status when its SHA-256 matches the raw bytes of the mapping file; old reports without a hash, changed versions and unavailable verification are never let through.
- A mapping table showing many-to-many source symbols, target files, disposition reasons, regression checks and expected sources. It is a read-only review UI and never runs commands from the manifest.
- Exporting the current graph scope for review, keeping the evidence and scope limitations.

Mapping status, graph structure and human declarations in the page never prove business equivalence. `ready_for_review` is only the result of a local evidence gate, not a trusted approval signature. Source snippets are a snapshot from export time; after changing source files, re-index and export again.

Development preview:

```sh
python3 -m http.server 8788 --bind 127.0.0.1 --directory webui
# http://127.0.0.1:8788/
```

No example is loaded at startup; click “Browse the built-in example”. `?data=./data/example.json` only allows same-origin files. Keep customer data in your own delivery directory and read it through the file picker; never commit it to the repository.

`webui/` is the single page source. `scripts/sync_webui_assets.sh` copies the four assets into the CLI crate for Cargo packaging; `--check` and the Rust tests detect drift between the copies. The old Python SQL exporter and the two separate pages have been removed.

Verification:

```sh
cd webui
npm ci
npm test
npx playwright install chromium
npm run test:browser
npm audit --audit-level=high
```

The browser tests use synthetic data and verify local tracing, isolated nodes, multiple pieces of evidence, a bad file leaving the previous state intact, report binding/staleness and the mobile-width layout; screenshots go to the git-ignored `webui/shots/`.
