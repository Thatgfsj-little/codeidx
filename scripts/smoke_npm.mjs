import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const stage = resolve(process.argv[2] ?? "npm-stage");
const platform = `${process.platform}-${process.arch}`;
const windows = process.platform === "win32";
const cwd = mkdtempSync(join(tmpdir(), "codeidx-npm-"));

function artifact(pattern) {
  const names = readdirSync(stage).filter(name => pattern.test(name));
  assert.equal(names.length, 1, `expected one tarball matching ${pattern}: ${names}`);
  return join(stage, names[0]);
}

function run(command, args, input) {
  const result = spawnSync(command, args, { cwd, input, encoding: "utf8", timeout: 60_000,
    env: { ...process.env, CODEIDX_DISABLE_VECTOR: "1" } });
  if (result.error) throw result.error;
  assert.equal(result.status, 0, `${command}: ${result.stderr}\n${result.stdout}`);
  return result.stdout;
}

function installed(name, args, input) {
  if (windows) {
    return run(process.env.ComSpec ?? "cmd.exe", ["/d", "/c", join("node_modules", ".bin", `${name}.cmd`), ...args], input);
  }
  return run(join(cwd, "node_modules", ".bin", name), args, input);
}

try {
  const launcher = artifact(/^thatgfsj-codeidx-[0-9].*[.]tgz$/);
  const native = artifact(new RegExp(`^thatgfsj-codeidx-${platform}-.*[.]tgz$`));
  const args = ["install", "--offline", "--no-audit", "--no-fund", "--ignore-scripts", launcher, native];
  if (windows) {
    const cli = join(dirname(process.execPath), "node_modules", "npm", "bin", "npm-cli.js");
    run(process.execPath, [cli, ...args]);
  } else {
    run("npm", args);
  }
  const request = JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize",
    params: { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "npm-smoke", version: "1" } } });
  const response = JSON.parse(installed("codeidx-mcp", [], request + "\n").trim());
  assert.equal(response.id, 1);
  const manifest = JSON.parse(readFileSync(join(cwd, "node_modules", "@thatgfsj", "codeidx", "package.json"), "utf8"));
  assert.equal(response.result?.serverInfo?.name, "codeidx-mcp");
  assert.equal(response.result.serverInfo.version, manifest.version, "MCP and launcher versions differ");
  installed("codeidx-tui", ["--selftest"]);
  console.log(`Installed npm tarballs passed MCP and TUI smoke on ${platform}`);
} finally {
  rmSync(cwd, { recursive: true, force: true });
}
