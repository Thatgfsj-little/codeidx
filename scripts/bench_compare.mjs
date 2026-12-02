import assert from "node:assert/strict";
import { resolve } from "node:path";
import { McpStdioClient } from "./bb_client.mjs";

const [baseline, fork, project] = process.argv.slice(2).map(p => resolve(p));
assert.ok(baseline && fork && project, "usage: node scripts/bench_compare.mjs BASELINE FORK PROJECT");
const queries = ["ProjectManager", "search", "symbol", "mount", "budget", "unicorn_marker_fn"];
const rows = new Map();
const now = () => performance.now();
const field = (text, name) => Number(text.match(new RegExp(`(?:^| )${name}=([0-9]+)`))?.[1]);
const head = text => text.split("\n", 1)[0];
const hits = r => field(head(r.text), "hits");
const identity = text => text.split("\n").filter(line => /^@|^\d+\t/.test(line))
  .map(line => /^\d+\t/.test(line) ? line.split("\t").slice(0, 4).join("\t") : line);

async function run(version, bin, round) {
  const c = new McpStdioClient(bin, { env: { CODEIDX_DISABLE_VECTOR: "1", RUST_LOG: "error" } });
  async function measure(scenario, tool, args, metric = () => ({}), record = true) {
    const start = now();
    const result = await c.toolAs(tool, { path: project, ...args });
    const ms = now() - start;
    assert.equal(result.isError, false, `${version} ${scenario}: ${result.text}`);
    if (record) {
      const key = `${version}/${scenario}`;
      const group = rows.get(key) ?? [];
      group.push({ ms, bytes: Buffer.byteLength(result.text), ...metric(result) });
      rows.set(key, group);
    }
    return result;
  }
  try {
    await c.initialize();
    await measure("mount", "mount_project", { format: "json", auto_sync: false, enable_vector: false },
      r => ({ files: r.json.files, symbols: r.json.symbols }));
    const budgets = [500, 1500, 3500];
    for (let i = 0; i <= 8; i++) {
      const record = i > 0;
      for (const budget of budgets) {
        await measure(`map/${budget}`, "get_repo_map", { token_budget: budget },
          r => ({ shown: field(head(r.text), "shown") }), record);
      }
      if (version === "fork") {
        await measure("map/crates/1500", "get_repo_map", { max_tokens: 1500, path_prefix: "crates", max_depth: 2 },
          r => ({ shown: field(head(r.text), "shown") }), record);
      }
      for (const query of queries) {
        const args = { query, mode: "keyword", top_k: 20, token_budget: 8000 };
        const variants = version === "baseline" ? [false] : (i + round) % 2 ? [true, false] : [false, true];
        const result = new Map();
        for (const dedup of variants) {
          result.set(dedup, await measure(`${dedup ? "dedup" : "search"}/${query}`, "search_code",
            { ...args, ...(dedup ? { dedup_lines: true } : {}) },
            r => ({ hits: hits(r), refs: (r.text.match(/~ref:\d+:\d+/g) ?? []).length }), record));
        }
        if (result.has(true)) {
          assert.equal(hits(result.get(true)), hits(result.get(false)));
          assert.equal(identity(result.get(true).text).filter(l => /^\d/.test(l)).length, hits(result.get(true)));
          assert.deepEqual(identity(result.get(true).text), identity(result.get(false).text));
        }
      }
      const symbol = { format: "json", file_path: "crates/codeidx-project/src/manager.rs", symbol_name: "ProjectManager" };
      const full = await measure("symbol/full", "read_symbol", symbol, r => ({ code: Buffer.byteLength(r.json.code) }), record);
      if (version === "fork" && i === 1) {
        let offset = 0, code = "", pages = 0;
        do {
          assert.ok(++pages <= 16);
          const page = await measure("symbol/page", "read_symbol", { ...symbol, max_bytes: 32, offset },
            r => ({ code: Buffer.byteLength(r.json.code) }));
          assert.ok(Buffer.byteLength(page.json.code) <= 32);
          assert.ok(page.json.next_offset === undefined || page.json.next_offset === offset + Buffer.byteLength(page.json.code));
          code += page.json.code;
          offset = page.json.next_offset;
        } while (offset !== undefined);
        assert.equal(code, full.json.code);
      }
    }
    await measure("unmount", "unmount_project", { format: "json" });
    assert.deepEqual(c.stdoutPollution, []);
  } finally {
    await c.kill();
  }
}

for (let round = 0; round < 8; round++) {
  const versions = [["baseline", baseline], ["fork", fork]];
  if (round % 2) versions.reverse();
  for (const [version, binary] of versions) await run(version, binary, round);
}
console.log(JSON.stringify({ baseline, fork, project, sessionsPerVersion: 8, samples: Object.fromEntries(rows) }));
