#!/usr/bin/env node
// Linux/macOS: node scripts/bb_mount_concurrency.mjs <codeidx-mcp>
// Block the provenance subprocess until explicitly released, without a large fixture.
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { mkdtemp, mkdir, writeFile, rm, readFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { McpStdioClient } from './bb_client.mjs';

const root = await mkdtemp(join(tmpdir(), 'codeidx-wait-'));
const path = join(root, 'sample');
const gate = join(root, 'release');
const marker = join(root, 'started');
const args = { path, auto_sync: false, enable_vector: false };
const client = () => new McpStdioClient(resolve(process.argv[2]), {
  env: { PATH: `${root}:${process.env.PATH}`, GATE: gate, MARKER: marker },
});
const timeout = { timeoutMs: 5000 };
const clients = [];
try {
  await mkdir(path);
  await writeFile(join(path, 'main.py'), 'def hello(): pass\n');
  await writeFile(join(root, 'git'), `#!/bin/sh
printf 'start\\n' >> "$MARKER"
i=0
while [ ! -f "$GATE" ] && [ "$i" -lt 300 ]; do
  sleep 0.05
  i=$((i+1))
done
exit 1
`, { mode: 0o755 });
  const c = client();
  clients.push(c);
  await c.initialize();
  const old = Promise.all([c.tool('mount_project', args, timeout), c.tool('mount_project', args, timeout)]);
  const state = await c.tool('list_mounted_projects', {}, timeout);
  assert.equal(state.json.mounting.length, 1);
  assert.equal(state.json.projects.length, 0);
  for (let i = 0; i < 100 && !(await readFile(marker, 'utf8').catch(() => '')); ++i) await sleep(20);
  assert.equal(await readFile(marker, 'utf8'), 'start\n');
  assert.equal((await c.tool('mount_project', { ...args, wait_ms: 0 }, timeout)).json.status, 'mounting');
  const cancelled = c.tool('unmount_project', { path }, timeout);
  const next = c.tool('mount_project', args, timeout);
  assert.equal((await cancelled).json.unmounted, true);
  for (const result of await old) {
    assert.ok(result.isError);
    assert.match(result.text, /cancelled/);
  }
  assert.equal((await c.tool('list_mounted_projects', {}, timeout)).json.mounting.length, 1);
  await writeFile(gate, '');
  assert.equal((await next).json.mounted, true);
  const final = await c.tool('list_mounted_projects', {}, timeout);
  assert.equal(final.json.projects.length, 1);
  assert.equal(final.json.mounting.length, 0);
  assert.equal(await readFile(marker, 'utf8'), 'start\nstart\n');
  assert.deepEqual(c.stdoutPollution, []);
  assert.equal((await c.kill()).code, 0);

  await rm(gate);
  const exiting = client();
  clients.push(exiting);
  await exiting.initialize();
  exiting.send({ jsonrpc: '2.0', id: 'pending', method: 'tools/call', params: {
    name: 'mount_project', arguments: { ...args, wait_ms: 600000 },
  } });
  assert.equal((await exiting.tool('list_mounted_projects', {}, timeout)).json.mounting.length, 1);
  const exit = once(exiting.proc, 'exit', { signal: AbortSignal.timeout(4000) });
  exiting.proc.stdin.end();
  assert.equal((await exit)[0], 0);
  console.log('PASS mount + list + cancel + remount + EOF');
} finally {
  await writeFile(gate, '');
  for (const c of clients) if (!c.exited) await c.kill();
  await rm(root, { recursive: true, force: true });
}
