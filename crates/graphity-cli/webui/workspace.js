(() => {
  "use strict";
  const M = globalThis.GroundGraphModel,
    $ = (id) => document.getElementById(id);
  const state = {
    model: null,
    selected: null,
    edge: null,
    tab: "explore",
    kinds: new Set(),
    limit: 100,
    scope: null,
    manifest: null,
    manifestText: "",
    report: null,
    binding: "unbound",
    generation: 0,
    gapLimit: 100,
    mapLimit: 100,
  };
  const names = {
    mapped: "Mapped",
    platform: "Handled by platform",
    excluded: "Explicitly excluded",
    unresolved: "Unresolved",
  };
  const el = (tag, text, cls) => {
    const n = document.createElement(tag);
    if (text !== undefined) n.textContent = String(text);
    if (cls) n.className = cls;
    return n;
  };
  const button = (text, action, cls) => {
    const b = el("button", text, cls);
    b.type = "button";
    b.onclick = action;
    return b;
  };
  const path = (n) =>
    n.path ? `${n.path}${n.line ? ":" + n.line : ""}` : n.id;
  const set = (id, text) => ($(id).textContent = text);
  const error = (e) => {
    $("error").replaceChildren(
      el("span", e.message ?? e),
      button("Close", () => ($("error").hidden = true)),
    );
    $("error").hidden = false;
  };
  const action =
    (fn) =>
    (...args) =>
      Promise.resolve()
        .then(() => fn(...args))
        .catch(error);
  const known = (e) =>
    e.assertions.some(
      (a) =>
        ["fact", "declared"].includes(a.certainty) &&
        a.status === "confirmed" &&
        a.confidence === 1 &&
        a.source,
    );
  function tab(name) {
    state.tab = name;
    document.querySelectorAll("[data-tab]").forEach((b) => {
      b.classList.toggle("active", b.dataset.tab === name);
      b.setAttribute("aria-pressed", String(b.dataset.tab === name));
    });
    for (const id of ["explore", "calls", "migration", "gaps"])
      $(id).hidden = id !== name || (id === "explore" && !state.model);
    $("empty").hidden = !!state.model || name !== "explore";
  }
  function setGraph(raw, label) {
    state.model = M.normalize(raw);
    state.gapLimit = 100;
    state.callLimit = 100;
    state.selected = null;
    state.edge = null;
    state.limit = 100;
    const kinds = [...new Set(state.model.nodes.map((n) => n.kind))].sort();
    $("kind").replaceChildren(
      new Option("All kinds", ""),
      ...kinds.map((k) => new Option(k, k)),
    );
    const relations = [...new Set(state.model.edges.map((e) => e.kind))].sort();
    state.kinds = new Set(
      relations.filter((k) => !["contains", "imports", "defines"].includes(k)),
    );
    $("relation-options").replaceChildren(
      ...relations.map((k) => {
        const l = el("label"),
          i = document.createElement("input");
        i.type = "checkbox";
        i.checked = state.kinds.has(k);
        i.onchange = () => {
          i.checked ? state.kinds.add(k) : state.kinds.delete(k);
          renderScope();
        };
        l.append(i, document.createTextNode(k));
        return l;
      }),
    );
    for (const e of state.model.edges)
      if (!e.assertions.some((a) => a.source || a.indexer || a.source_file))
        state.model.diagnostics.push({
          message: `Relationship has no provenance: ${e.kind}`,
          target: e.from,
          edge: e,
        });
    set("repo", state.model.repo);
    set("snapshot", label);
    set(
      "totals",
      `${state.model.nodes.length} symbols · ${state.model.edges.length} relation kinds`,
    );
    set("gap-count", state.model.diagnostics.length);
    $("search").value = "";
    $("export").disabled = false;
    // Prefer a business entry when available; otherwise show a callable with dependencies.
    const entry =
      state.model.nodes.find((n) => n.kind === "http_route") ??
      state.model.nodes.find((n) =>
        state.model.adjacency.get(n.id).some((e) => e.kind === "calls"),
      ) ??
      state.model.nodes[0];
    state.selected = entry?.id ?? null;
    renderList();
    renderScope();
    renderDiagnostics();
    renderCalls();
    tab("explore");
  }
  function select(id) {
    if (!state.model?.byId.has(id)) {
      error(new Error("This source symbol is not in the current graph snapshot; load the matching feature-pack."));
      return;
    }
    state.selected = id;
    state.edge = null;
    renderList();
    renderScope();
    tab("explore");
  }
  function renderList() {
    if (!state.model) return;
    const nodes = M.filteredNodes(
      state.model,
      $("search").value,
      $("kind").value,
    );
    set("list-total", nodes.length);
    $("node-list").replaceChildren(
      ...nodes.slice(0, state.limit).map((n) => {
        const b = button("", () => select(n.id), "tree-item");
        b.append(el("strong", n.name), el("small", `${n.kind} · ${path(n)}`));
        b.title = n.id;
        b.setAttribute("aria-current", String(n.id === state.selected));
        return b;
      }),
    );
    if (!nodes.length)
      $("node-list").append(
        el("p", "No matches. Try searching by path or full ID.", "muted"),
      );
    $("more").hidden = nodes.length <= state.limit;
    set(
      "more",
      `Show 100 more (${Math.min(nodes.length, state.limit)} / ${nodes.length})`,
    );
  }
  function renderScope() {
    if (!state.model) return;
    const n = state.model.byId.get(state.selected);
    set("selected-name", n?.name ?? "No symbols in the snapshot");
    set("selected-kind", n?.kind ?? "EMPTY SNAPSHOT");
    set("selected-path", n ? path(n) : "");
    $("copy-location").disabled = !n;
    set(
      "relation-count",
      `${state.kinds.size}/${$("relation-options").children.length}`,
    );
    state.scope = M.neighborhood(
      state.model,
      state.selected,
      $("direction").value,
      Number($("depth").value),
      state.kinds,
      25,
    );
    const s = state.scope;
    set(
      "scope",
      `${s.nodes.length} nodes · ${s.edges.length} relation kinds · at most 25 nodes shown`,
    );
    const hiddenKinds = [
      ...$("relation-options").querySelectorAll("input"),
    ].filter((i) => !i.checked).length;
    $("scope-warning").hidden = !(
      s.omittedNodes ||
      s.omittedEdges ||
      hiddenKinds
    );
    set(
      "scope-warning",
      [
        s.omittedNodes || s.omittedEdges
          ? `This scope has ${s.omittedNodes} more nodes and ${s.omittedEdges} relation kinds not drawn. Reduce the depth or select a more specific symbol.`
          : "",
        hiddenKinds
          ? `${hiddenKinds} relation kinds are turned off; enable them under “Relation kinds”.`
          : "",
      ]
        .filter(Boolean)
        .join(" "),
    );
    renderGraph();
    renderEdges();
    renderInspector();
  }
  function renderGraph() {
    const { nodes, edges, distances } = state.scope;
    $("graph").replaceChildren();
    if (!nodes.length) return;
    const incoming = M.neighborhood(
      state.model,
      state.selected,
      "in",
      Number($("depth").value),
      state.kinds,
      Number.MAX_SAFE_INTEGER,
    ).distances;
    const groups = new Map();
    for (const n of nodes) {
      const d = distances.get(n.id);
      const col = n.id === state.selected ? 0 : incoming.has(n.id) ? -d : d;
      if (!groups.has(col)) groups.set(col, []);
      groups.get(col).push(n);
    }
    const columns = [...groups.keys()].sort((a, b) => a - b),
      maxRows = Math.max(...[...groups.values()].map((g) => g.length)),
      height = Math.max(300, 80 + maxRows * 90),
      width = Math.max(600, columns.length * 250 + 40),
      positions = new Map();
    columns.forEach((col, i) =>
      groups.get(col).forEach((n, j) =>
        positions.set(n.id, {
          x: 25 + (i * (width - 50)) / columns.length,
          y: (height - groups.get(col).length * 90) / 2 + j * 90 + 18,
        }),
      ),
    );
    const svgNS = "http://www.w3.org/2000/svg",
      svgEl = (tag, attrs = {}) => {
        const e = document.createElementNS(svgNS, tag);
        for (const [k, v] of Object.entries(attrs))
          e.setAttribute(k, String(v));
        return e;
      };
    const svg = svgEl("svg", {
      viewBox: `0 0 ${width} ${height}`,
      role: "img",
      "aria-label": `Dependencies centred on ${state.model.byId.get(state.selected).name}`,
    });
    const title = svgEl("title");
    title.textContent = "Directed dependency graph; click a node to focus, click an edge to see its evidence.";
    svg.append(title);
    svg.style.minWidth = width + "px";
    const defs = svgEl("defs"),
      marker = svgEl("marker", {
        id: "arrow",
        viewBox: "0 0 10 10",
        refX: 9,
        refY: 5,
        markerWidth: 6,
        markerHeight: 6,
        orient: "auto-start-reverse",
      });
    marker.append(
      svgEl("path", { d: "M 0 0 L 10 5 L 0 10 z", fill: "#7893a4" }),
    );
    defs.append(marker);
    svg.append(defs);
    for (const e of edges) {
      const a = positions.get(e.from),
        b = positions.get(e.to);
      let d;
      if (e.from === e.to) {
        d = `M ${a.x + 145} ${a.y} C ${a.x + 160} ${a.y - 35},${a.x + 65} ${a.y - 35},${a.x + 80} ${a.y}`;
      } else {
        const right = b.x >= a.x,
          ax = a.x + (right ? 205 : 0),
          bx = b.x + (right ? 0 : 205),
          ay = a.y + 28,
          by = b.y + 28;
        d = `M ${ax} ${ay} C ${(ax + bx) / 2} ${ay},${(ax + bx) / 2} ${by},${bx} ${by}`;
      }
      const line = svgEl("path", {
        d,
        fill: "none",
        stroke: state.edge === e.id ? "#087b78" : "#8ea6b6",
        "stroke-width": state.edge === e.id ? 2.5 : 1.4,
        "marker-end": "url(#arrow)",
        "stroke-dasharray": known(e) ? "none" : "5 4",
      });
      const t = svgEl("title");
      t.textContent = `${e.kind} · ${e.assertions.length} assertions`;
      line.append(t);
      svg.append(line);
      const hit = svgEl("path", {
        d,
        fill: "none",
        stroke: "transparent",
        "stroke-width": 13,
        style: "cursor:pointer",
      });
      hit.onclick = () => inspectEdge(e);
      svg.append(hit);
    }
    for (const n of nodes) {
      const p = positions.get(n.id),
        selected = n.id === state.selected,
        g = svgEl("g", {
          transform: `translate(${p.x} ${p.y})`,
          class: "node-card",
          tabindex: 0,
          role: "button",
          "aria-label": `${n.name}，${n.kind}`,
        });
      g.append(
        svgEl("rect", {
          width: 205,
          height: 58,
          rx: 5,
          fill: selected ? "#e5f2f0" : "#ffffff",
          stroke: selected ? "#087b78" : "#c6d4df",
          "stroke-width": selected ? 1.7 : 1,
        }),
      );
      const small = svgEl("text", {
          x: 12,
          y: 18,
          fill: selected ? "#087b78" : "#718498",
          "font-size": 9,
        }),
        label = svgEl("text", {
          x: 12,
          y: 39,
          fill: "#203249",
          "font-size": 12,
          "font-weight": 550,
        });
      small.textContent = n.kind;
      label.textContent =
        n.name.length > 25 ? n.name.slice(0, 24) + "…" : n.name;
      const t = svgEl("title");
      t.textContent = `${n.name}\n${path(n)}`;
      g.append(small, label, t);
      g.onclick = () => select(n.id);
      g.onkeydown = (e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          select(n.id);
        }
      };
      svg.append(g);
    }
    $("graph").append(svg);
  }
  function inspectEdge(e) {
    state.edge = e.id;
    renderGraph();
    renderEdges();
    renderInspector();
  }
  function renderEdges() {
    const rows = state.scope.edges.map((e) => {
      const tr = el("tr");
      tr.classList.toggle("selected", e.id === state.edge);
      const from = el("td"),
        rel = el("td"),
        to = el("td"),
        proof = el("td");
      from.append(
        button(state.model.byId.get(e.from).name, () => select(e.from)),
      );
      to.append(button(state.model.byId.get(e.to).name, () => select(e.to)));
      rel.append(button(e.kind, () => inspectEdge(e)));
      proof.append(
        button(
          `${e.assertions.length} · ${known(e) ? "has fact/declaration" : "to verify"}`,
          () => inspectEdge(e),
        ),
      );
      tr.append(from, rel, to, proof);
      return tr;
    });
    $("edge-list").replaceChildren(...rows);
    if (!rows.length) {
      const td = el(
        "td",
        "No relations in the current filter. This may be an isolated node, a filter result, or a dependency that is not resolved yet.",
      );
      td.colSpan = 4;
      const tr = el("tr");
      tr.append(td);
      $("edge-list").append(tr);
    }
  }
  function fields(items) {
    const dl = el("dl");
    for (const [k, v] of items) {
      if (v === undefined || v === null || v === "") continue;
      dl.append(el("dt", k), el("dd", v));
    }
    return dl;
  }
  function renderInspector() {
    const root = $("inspector");
    root.replaceChildren();
    const n = state.model.byId.get(state.selected);
    if (!n) return;
    const edge = state.scope.edges.find((e) => e.id === state.edge);
    if (edge) {
      root.append(
        el("h3", edge.kind),
        el(
          "p",
          `${state.model.byId.get(edge.from).name} → ${state.model.byId.get(edge.to).name}`,
        ),
        el("p", "Assertions from different sources are kept side by side. Confidence is an indexer score, not business correctness."),
      );
      for (const a of edge.assertions) {
        const section = el("section", undefined, "assertion");
        section.append(
          fields([
            ["Source", a.source ?? "Not provided"],
            ["Indexer / resolver", a.indexer ?? a.resolver],
            ["Certainty / status", `${a.certainty ?? "unknown"} / ${a.status ?? "unknown"}`],
            ["Confidence", a.confidence],
            ["Evidence file", a.source_file],
            ["Assertion ID", a.id],
          ]),
        );
        if (a.evidence_json || a.rationale || a.snippet)
          section.append(
            el("pre", a.evidence_json ?? a.rationale ?? a.snippet),
          );
        const details = el("details");
        details.append(
          el("summary", "Raw assertions"),
          el("pre", JSON.stringify(a, null, 2)),
        );
        section.append(details);
        root.append(section);
      }
      if (!edge.assertions.length)
        root.append(el("p", "The export provided no assertions. Do not treat this relation as confirmed."));
    } else {
      root.append(
        el("h3", n.name),
        fields([
          ["Full ID", n.id],
          ["Source location", path(n)],
          ["Kind", n.kind],
          ["Purity analysis", n.purity],
          ["All adjacent relations", state.model.adjacency.get(n.id).length],
        ]),
      );
      if (n.metadata_json) root.append(el("pre", n.metadata_json));
      for (const line of n.summary ?? []) root.append(el("p", line));
      if (n.evidence?.length) {
        root.append(el("h3", "Source evidence (captured at export)"));
        for (const line of n.evidence)
          root.append(
            el("pre", typeof line === "string" ? line : JSON.stringify(line)),
          );
      } else
        root.append(
          el(
            "p",
            "This snapshot has no source snippet. Copy the location into your editor to check the original; the relations table shows indexer evidence.",
          ),
        );
      const mappings =
        state.manifest?.items.filter((i) => i.sources.includes(n.id)) ?? [];
      if (mappings.length) {
        root.append(el("h3", "Migration destination"));
        for (const row of mappings)
          root.append(
            el(
              "p",
              `${names[row.disposition] ?? row.disposition} · ${row.reason}`,
            ),
            ...row.targets.map((t) => el("code", t.path)),
          );
      }
      root.append(
        el("h3", "Verification advice"),
        el(
          "p",
          "Check upstream callers and downstream side effects first, then external dependencies, checks and independent regression cases. A path in the graph does not cover every runtime path.",
        ),
      );
    }
  }
  function renderCalls() {
    const all = state.model?.raw.java_analysis?.calls ?? [];
    const status = $("call-status").value;
    const query = $("call-search").value.toLocaleLowerCase();
    const calls = all.filter(
      (c) =>
        (!status || c.resolution === status) &&
        `${c.path} ${c.expression} ${c.target ?? c.external_target ?? ""}`
          .toLocaleLowerCase()
          .includes(query),
    );
    set("call-count", all.length);
    set(
      "call-summary",
      `${calls.length} / ${all.length} call sites · unresolved ${all.filter((c) => c.resolution !== "resolved").length} · current export scope only`,
    );
    if (!state.model?.raw.java_analysis) {
      set("call-count", "—");
      set("call-summary", "This snapshot has no call-site list; re-index and export to verify.");
    }
    $("call-list").replaceChildren(
      ...calls.slice(0, state.callLimit ?? 100).map((c) => {
        const row = el("tr");
        const location = el("td");
        location.append(
          state.model.byId.has(c.caller)
            ? button(`${c.path}:${c.line}:${c.column}`, () => select(c.caller))
            : el("code", `${c.path}:${c.line}:${c.column}`),
        );
        const expression = el("td");
        expression.append(el("code", c.expression));
        row.append(
          location,
          expression,
          el("td", `${c.resolution} · ${c.reason}`),
          el("td", c.target ?? c.external_target ?? "Target not found"),
        );
        return row;
      }),
    );
    $("call-more").hidden = calls.length <= (state.callLimit ?? 100);
  }
  for (const id of ["call-search", "call-status"])
    $(id).addEventListener("input", () => {
      state.callLimit = 100;
      renderCalls();
    });
  $("call-more").addEventListener("click", () => {
    state.callLimit = (state.callLimit ?? 100) + 100;
    renderCalls();
  });
  function renderDiagnostics() {
    const box = $("diagnostics");
    box.replaceChildren();
    for (const d of (state.model?.diagnostics ?? []).slice(0, state.gapLimit)) {
      const row = el("div", undefined, "diagnostic");
      row.append(el("div", d.message));
      if (state.model.byId.has(d.target))
        row.append(button("Locate source symbol", () => select(d.target)));
      if (d.edge) {
        const details = el("details");
        details.append(
          el("summary", "View raw relation"),
          el("pre", JSON.stringify(d.edge, null, 2)),
        );
        row.append(details);
      }
      box.append(row);
    }
    if ((state.model?.diagnostics.length ?? 0) > state.gapLimit)
      box.append(
        button(
          `Show 100 more (${state.gapLimit} / ${state.model.diagnostics.length})`,
          () => {
            state.gapLimit += 100;
            renderDiagnostics();
          },
        ),
      );
    if (!box.children.length)
      box.append(el("p", "The data has no to-verify records. This does not prove coverage is complete."));
  }
  function renderMigration() {
    const m = state.manifest,
      r = state.report,
      b = state.binding;
    set("migration-count", m?.items.length ?? "—");
    $("migration-status").classList.remove("pass");
    if (!m) {
      set(
        "migration-status",
        "Please open migration.json. The mapping and check report are read in the browser only; no commands in them are executed.",
      );
      $("mapping-list").replaceChildren();
      return;
    }
    let message = `${m.items.length} mappings · review declaration: ${m.review?.status ?? "not provided"}.`;
    if (!r) message += " No check report loaded; the migration cannot be considered passed.";
    else if (b !== "matched")
      message += ` The report ${b === "stale" ? "is stale or belongs to another mapping" : b === "unavailable" ? "cannot be version-checked" : "is not bound to a mapping version"}, so its pass status is invalid. Re-run migration.py check.`;
    else {
      message += r.ready_for_review
        ? " The local check report meets the review conditions; the human review declaration is not certified and business equivalence is still unproven."
        : ` The current mapping version has ${r.blockers?.length ?? 0} blocker(s).`;
      if (r.ready_for_review) $("migration-status").classList.add("pass");
    }
    set("migration-status", message);
    $("migration-summary").replaceChildren();
    const counts = el("div", undefined, "summary-row");
    for (const [key, label] of Object.entries(names)) {
      const s = el("span");
      s.append(
        el("strong", m.items.filter((i) => i.disposition === key).length),
        document.createTextNode(label),
      );
      counts.append(s);
    }
    $("migration-summary").append(counts);
    const visibleItems = m.items.filter(
      (i) =>
        !$("disposition").value || i.disposition === $("disposition").value,
    );
    const rows = visibleItems.slice(0, state.mapLimit).map((i) => {
      const tr = el("tr"),
        src = el("td"),
        disp = el("td"),
        targets = el("td"),
        checks = el("td");
      for (const id of i.sources) {
        const b = button(state.model?.byId.get(id)?.name ?? id, () =>
          select(id),
        );
        b.title = id;
        src.append(b, el("code", id));
      }
      disp.append(
        el(
          "span",
          names[i.disposition] ?? i.disposition,
          `tag${i.disposition === "unresolved" ? " amber" : ""}`,
        ),
        el("p", i.reason || "No reason given"),
      );
      for (const t of i.targets) {
        targets.append(
          el("code", t.path),
          el("small", `SHA256 ${t.sha256 ?? "not pinned"}`, "muted"),
        );
      }
      for (const id of i.checks) {
        const check = m.checks.find((c) => c.id === id);
        checks.append(
          el("strong", id),
          el(
            "p",
            check
              ? `${check.oracle ?? "no expected source"} · ${check.oracle_evidence ?? ""}`
              : "no test definition",
          ),
        );
      }
      if (!i.checks.length)
        checks.append(el("span", "No linked regression check", "muted"));
      tr.append(src, disp, targets, checks);
      return tr;
    });
    $("mapping-list").replaceChildren(...rows);
    if (visibleItems.length > state.mapLimit) {
      const tr = el("tr"),
        td = el("td");
      td.colSpan = 4;
      td.append(
        button(
          `Show 100 more (${state.mapLimit} / ${visibleItems.length})`,
          () => {
            state.mapLimit += 100;
            renderMigration();
          },
        ),
      );
      tr.append(td);
      $("mapping-list").append(tr);
    }
    $("blockers").replaceChildren();
    if (r) {
      if (b !== "matched")
        $("blockers").append(
          el("p", "Below is the raw content of an unverified report; it is not counted in the current mapping result."),
        );
      for (const blocker of r.blockers ?? [])
        $("blockers").append(el("div", blocker, "diagnostic"));
      for (const run of r.test_runs ?? [])
        $("blockers").append(el("pre", JSON.stringify(run, null, 2)));
      if (!r.blockers?.length && !r.test_runs?.length)
        $("blockers").append(el("p", "The report has no blockers or run records."));
    } else $("blockers").append(el("p", "No check report loaded."));
  }
  function validateManifest(m) {
    if (
      m.schema_version !== 1 ||
      !Array.isArray(m.items) ||
      !Array.isArray(m.checks)
    )
      throw new Error("Unsupported migration manifest");
    for (const i of m.items)
      if (
        !Array.isArray(i.sources) ||
        !i.sources.every((s) => typeof s === "string") ||
        !Array.isArray(i.targets) ||
        !i.targets.every((t) => t && typeof t.path === "string") ||
        !Array.isArray(i.checks)
      )
        throw new Error("Invalid migration mapping");
  }
  async function loadFiles(files) {
    const generation = ++state.generation,
      loaded = [];
    for (const file of files) {
      if (file.size > 100_000_000)
        throw new Error(`File too large (limit 100 MB): ${file.name}`);
      const text = await file.text(),
        raw = JSON.parse(text);
      loaded.push({ name: file.name, text, raw });
    }
    let graph = null,
      manifest = state.manifest,
      manifestText = state.manifestText,
      report = state.report;
    for (const item of loaded) {
      if (Array.isArray(item.raw.items)) {
        validateManifest(item.raw);
        manifest = item.raw;
        manifestText = item.text;
      } else if (typeof item.raw.ready_for_review === "boolean") {
        if (
          !Array.isArray(item.raw.blockers) ||
          !Array.isArray(item.raw.test_runs)
        )
          throw new Error("Invalid review report");
        report = item.raw;
      } else {
        M.normalize(item.raw);
        graph = item;
      }
    }
    const binding =
      manifest && report ? await M.bindReport(manifestText, report) : "unbound";
    if (generation !== state.generation) return;
    state.manifest = manifest;
    state.manifestText = manifestText;
    state.report = report;
    state.binding = binding;
    if (graph) setGraph(graph.raw, graph.name);
    renderMigration();
    if (state.model) renderInspector();
    if (!graph && manifest) tab("migration");
    $("error").hidden = true;
    set(
      "load-status",
      `Loaded ${loaded.map((f) => f.name).join(", ")} · read locally only`,
    );
  }
  $("files").onchange = action(async (e) => {
    await loadFiles([...e.target.files]);
    e.target.value = "";
  });
  document
    .querySelectorAll("[data-tab]")
    .forEach((b) => (b.onclick = () => tab(b.dataset.tab)));
  $("search").oninput = () => {
    state.limit = 100;
    renderList();
  };
  $("kind").onchange = () => {
    state.limit = 100;
    renderList();
  };
  $("more").onclick = () => {
    state.limit += 100;
    renderList();
  };
  $("direction").onchange = $("depth").onchange = () => {
    state.edge = null;
    renderScope();
  };
  $("disposition").onchange = () => {
    state.mapLimit = 100;
    renderMigration();
  };
  $("fit").onclick = () => {
    const svg = $("graph").querySelector("svg");
    if (svg) {
      svg.style.minWidth = "0";
      $("graph").scrollLeft = 0;
    }
  };
  $("copy-location").onclick = action(async () => {
    await navigator.clipboard.writeText(
      path(state.model.byId.get(state.selected)),
    );
    set("load-status", "Source location copied");
  });
  $("export").onclick = () => {
    const s = state.scope;
    if (!s) return;
    const data = {
      meta: { repo: state.model.repo },
      nodes: s.nodes,
      edges: s.edges,
      java_analysis: {
        calls: (state.model.raw.java_analysis?.calls ?? []).filter((c) =>
          s.nodes.some((n) => n.id === c.caller),
        ),
        diagnostics: state.model.raw.java_analysis?.diagnostics ?? [],
      },
      limitations: [
        ...state.model.diagnostics.map((d) => d.message),
        "Local selection export; not a complete repository graph.",
      ],
      truncated: !!(s.omittedNodes || s.omittedEdges),
    };
    const url = URL.createObjectURL(
      new Blob([JSON.stringify(data, null, 2)], { type: "application/json" }),
    );
    const a = el("a");
    a.href = url;
    a.download = "groundgraph-selection.json";
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  };
  $("demo").onclick = () => {
    setGraph(
      {
        meta: { repo: "Order submission · example data" },
        nodes: [
          {
            id: "submit",
            name: "Submit order",
            kind: "http_route",
            path: "OrderController.java",
            line: 42,
          },
          {
            id: "check",
            name: "Pre-submit checks",
            kind: "java_method",
            path: "OrderChecks.java",
            line: 18,
          },
          {
            id: "price",
            name: "Calculate price",
            kind: "java_method",
            path: "Pricing.java",
            line: 63,
          },
          {
            id: "balance",
            name: "Validate balance",
            kind: "java_method",
            path: "Account.java",
            line: 20,
          },
          {
            id: "save",
            name: "Save order",
            kind: "java_method",
            path: "OrderService.java",
            line: 75,
          },
          {
            id: "orders",
            name: "orders",
            kind: "db_table",
            path: "schema.sql",
            line: 1,
          },
          {
            id: "legacy",
            name: "Unresolved legacy check",
            kind: "java_method",
            path: "Legacy.java",
            line: 8,
          },
        ],
        links: [
          ["submit", "check", "calls"],
          ["check", "price", "calls"],
          ["check", "balance", "calls"],
          ["submit", "save", "calls"],
          ["save", "orders", "persists_to"],
        ].map(([source, target, kind]) => ({
          source,
          target,
          kind,
          assertions: [
            {
              source: "language_adapter",
              certainty: "inferred",
              status: "proposed",
              confidence: 0.7,
              indexer: "synthetic-demo",
              source_file: "DEMO ONLY",
              evidence_json: "Example data; load your own index to verify",
            },
          ],
        })),
        limitations: ["This is an explicitly labelled example, not evidence of a real OMS run or migration."],
      },
      "Built-in example",
    );
    $("depth").value = "2";
    renderScope();
  };
  action(async () => {
    const embedded = document.getElementById("groundgraph-data");
    if (embedded) {
      setGraph(JSON.parse(embedded.textContent), "CLI export snapshot");
      set("load-status", "Loaded the graph snapshot from export time. Re-index and export to refresh.");
    } else {
      const data = new URL(location.href).searchParams.get("data");
      if (data) {
        const url = new URL(data, location.href);
        if (
          url.origin !== location.origin ||
          !["http:", "https:"].includes(url.protocol)
        )
          throw new Error("Only same-origin data files are allowed");
        const response = await fetch(url);
        if (!response.ok)
          throw new Error(`Failed to read graph data: HTTP ${response.status}`);
        const blob = await response.blob();
        await loadFiles([new File([blob], url.pathname.split("/").pop())]);
      }
    }
    renderMigration();
    renderDiagnostics();
  })();
})();
