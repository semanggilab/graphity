// Synthetic data only. Run: npm ci && npx playwright install chromium && npm run test:browser
import assert from "node:assert/strict";
import { createServer } from "node:http";
import { readFile, mkdir } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { resolve, sep } from "node:path";
import { createHash } from "node:crypto";
import { chromium } from "playwright";
const root = fileURLToPath(new URL(".", import.meta.url));
const server = createServer(async (req, res) => {
  try {
    const path = resolve(
      root,
      "." +
        decodeURIComponent(
          new URL(req.url, "http://localhost").pathname,
        ).replace(/\/$/, "/index.html"),
    );
    if (!path.startsWith(root.endsWith(sep) ? root : root + sep))
      throw new Error("outside");
    const data = await readFile(path);
    res.setHeader(
      "Content-Type",
      path.endsWith(".js")
        ? "text/javascript"
        : path.endsWith(".css")
          ? "text/css"
          : "text/html",
    );
    res.end(data);
  } catch {
    res.writeHead(404);
    res.end("not found");
  }
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
let browser;
try {
  browser = await chromium.launch({ headless: true });
  const page = await browser.newPage({
    viewport: { width: 1440, height: 1000 },
  });
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  await page.goto(`http://127.0.0.1:${server.address().port}/`);
  await page.getByRole("button", { name: "Browse the built-in example", exact: true }).click();
  assert.equal(await page.locator("#graph .node-card").count(), 6);
  await mkdir(new URL("./shots", import.meta.url), { recursive: true });
  await page.screenshot({
    path: fileURLToPath(
      new URL("./shots/workspace-desktop.png", import.meta.url),
    ),
    fullPage: true,
  });
  await page.getByRole("searchbox").fill("Unresolved");
  await page.locator(".tree-item").click();
  assert.equal(await page.locator("#graph .node-card").count(), 1);
  assert.match(await page.locator("#edge-list").innerText(), /No relations/);
  const graph = {
    meta: { repo: "test snapshot" },
    java_analysis: {
      calls: [
        {
          id: "call:1",
          caller: "a",
          path: "A.java",
          line: 3,
          column: 9,
          expression: "missing.save()",
          resolution: "unresolved",
          reason: "compiler_error_at_call",
        },
        {
          id: "call:2",
          caller: "a",
          path: "A.java",
          line: 4,
          column: 9,
          expression: "check()",
          resolution: "resolved",
          reason: "compiler_static_binding",
          target: "b",
        },
      ],
      diagnostics: [],
    },
    nodes: [
      { id: "a", name: "Entry", kind: "java_method", path: "A.java", line: 3 },
      { id: "b", name: "Check", kind: "java_method" },
      { id: "solo", name: "Isolated", kind: "java_method" },
    ],
    links: [
      {
        source: "a",
        target: "b",
        kind: "calls",
        assertions: [
          {
            id: "one",
            source: "tree_sitter",
            certainty: "candidate",
            status: "proposed",
            confidence: 0.5,
          },
          {
            id: "two",
            source: "compiler",
            certainty: "fact",
            status: "confirmed",
            confidence: 1,
          },
        ],
      },
    ],
  };
  const file = (name, value) => ({
    name,
    mimeType: "application/json",
    buffer: Buffer.from(
      typeof value === "string" ? value : JSON.stringify(value),
    ),
  });
  await page.locator("#files").setInputFiles(file("graph.json", graph));
  await page
    .getByRole("button", { name: "2 · has fact/declaration", exact: true })
    .click();
  assert.equal(await page.locator(".assertion").count(), 2);
  assert.match(await page.locator("#inspector").innerText(), /tree_sitter/);
  assert.match(await page.locator("#inspector").innerText(), /compiler/);
  await page.locator('[data-tab="calls"]').click();
  assert.equal(await page.locator("#call-list tr").count(), 2);
  await page.locator("#call-status").selectOption("unresolved");
  assert.equal(await page.locator("#call-list tr").count(), 1);
  assert.match(
    await page.locator("#call-list").innerText(),
    /missing.save\(\)/,
  );
  await page.getByRole("button", { name: "A.java:3:9", exact: true }).click();
  await page.locator("#explore").waitFor({ state: "visible" });
  await page
    .locator("#files")
    .setInputFiles(file("invalid.json", '{"invalid":true}'));
  // File.text() and validation finish asynchronously after the upload event.
  // Wait for the expected UI outcome rather than sampling visibility early.
  await page.locator("#error").waitFor({ state: "visible" });
  assert.match(await page.locator("#error").innerText(), /Unsupported graph/);
  assert.equal(await page.locator("#error").isVisible(), true);
  assert.equal(await page.locator("#repo").innerText(), "test snapshot");
  const manifest = {
    schema_version: 1,
    review: { status: "pending" },
    items: [
      {
        id: "m1",
        sources: ["a"],
        disposition: "unresolved",
        reason: "await independent fixture",
        targets: [],
        checks: [],
      },
    ],
    checks: [],
  };
  const content = JSON.stringify(manifest);
  const report = {
    manifest_sha256: createHash("sha256").update(content).digest("hex"),
    ready_for_review: false,
    blockers: ["unresolved mapping: m1"],
    test_runs: [],
  };
  await page
    .locator("#files")
    .setInputFiles([
      file("migration.json", content),
      file("report.json", report),
    ]);
  await page.locator("#migration").waitFor({ state: "visible" });
  await page.getByText(/The current mapping version has 1 blocker\(s\)/).waitFor();
  assert.match(await page.locator("#mapping-list").innerText(), /Unresolved/);
  await page
    .locator("#files")
    .setInputFiles(file("migration.json", content + " "));
  await page.getByText(/is stale or belongs to another mapping/).waitFor();
  assert.equal(
    await page.locator("#migration-status").getAttribute("class"),
    "notice",
  );
  await page.getByRole("button", { name: "Dependency explorer", exact: true }).click();
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({
    path: fileURLToPath(
      new URL("./shots/workspace-mobile.png", import.meta.url),
    ),
    fullPage: true,
  });
  assert.equal(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
    true,
    "page must not overflow horizontally",
  );
  assert.deepEqual(errors, []);
  console.log(
    "Browser checks passed: exploration, isolation, assertion provenance, invalid input, bound/stale migration reports, responsive layout.",
  );
} finally {
  if (browser) await browser.close();
  server.close();
}
