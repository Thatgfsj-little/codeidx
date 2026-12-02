// Reproducible baseline/fork MCP output benchmark on a repository path.
import { McpStdioClient } from "./bb_client.mjs";
import { resolve } from "node:path";
const bin = resolve(process.argv[2] ?? "./target/release/codeidx-mcp");
const project = resolve(process.argv[3] ?? ".");
const rounds = Number(process.argv[4] ?? 3);
const client = new McpStdioClient(bin, { cwd: project, env: process.env.BENCH_DISABLE_VECTOR === "1" ? { CODEIDX_DISABLE_VECTOR: "1" } : {} });
const samples = new Map();
const rss = [];
const ms = () => Number(process.hrtime.bigint()) / 1e6;
async function measured(name, fn) {
  const t = ms(); const result = await fn(); const elapsed = ms() - t;
  if (result.isError) throw new Error(`${name}: ${result.text}`);
  const bytes = Buffer.byteLength(result.text ?? "");
  const row = samples.get(name) ?? []; row.push({ ms: elapsed, bytes }); samples.set(name, row);
  return result;
}
try {
  await client.initialize();
  for (let n = 0; n < rounds; n++) {
    await measured("mount_project", () => client.tool("mount_project", { path: project, auto_sync: false }));
    rss.push(await client.vmRssKb());
    await measured("get_repo_map", () => client.tool("get_repo_map", { path: project, token_budget: 3500 }));
    if (process.env.BENCH_FEATURES === "1") {
      await measured("get_repo_map_filtered", () => client.tool("get_repo_map", { path: project, path_prefix: "crates", max_depth: 2, max_tokens: 1500 }));
    }
    await measured("search_code", () => client.tool("search_code", { path: project, query: "ProjectManager", mode: "keyword", top_k: 8 }));
    if (process.env.BENCH_FEATURES === "1") {
      await measured("search_code_dedup", () => client.toolAs("search_code", { path: project, query: "ProjectManager", mode: "keyword", top_k: 8, dedup_lines: true }));
    }
    await measured("read_symbol", () => client.tool("read_symbol", { path: project, file_path: "crates/codeidx-project/src/manager.rs", symbol_name: "ProjectManager" }));
    await measured("unmount_project", () => client.tool("unmount_project", { path: project }));
  }
  const summary = {};
  for (const [name, values] of samples) {
    const times = values.map(v => v.ms).sort((a,b)=>a-b);
    summary[name] = { runs: values.length, median_ms: Number(times[Math.floor(times.length/2)].toFixed(3)), min_ms: Number(times[0].toFixed(3)), max_ms: Number(times.at(-1).toFixed(3)), response_bytes: values.map(v=>v.bytes) };
  }
  console.log(JSON.stringify({ binary: bin, project, rounds, peak_rss_kb: Math.max(...rss.filter(Number.isFinite)), operations: summary }, null, 2));
  if (client.stdoutPollution.length) throw new Error(`stdout pollution: ${client.stdoutPollution}`);
} finally { await client.kill(); }
