// 用法：node scripts/bb_no_vector.mjs <精简版 codeidx-mcp 路径>
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { McpStdioClient } from './bb_client.mjs';

const bin = process.argv[2];
if (!bin) {
  console.error('用法：node scripts/bb_no_vector.mjs <精简版 codeidx-mcp 路径>');
  process.exit(2);
}

const path = fileURLToPath(new URL('../tests/fixtures/sample-project', import.meta.url));
const client = new McpStdioClient(bin, { env: { CODEIDX_DISABLE_VECTOR: '1' } });
const reason = 'vector support not compiled in (build without the vector feature)';

async function tool(name, args) {
  const result = await client.tool(name, { path, ...args });
  assert.equal(result.isError, false, result.text);
  return result.json;
}

async function checkSearch(mode) {
  const search = await tool('search_code', { query: 'unicorn_marker_fn', mode });
  assert.equal(search.mode, 'keyword');
  assert.equal(search.degraded, true);
  assert.equal(search.degraded_reason, reason);
  assert.match(search.results, /unicorn_marker_fn/);
}

let passed = 0;
async function check(label, test) {
  await test();
  passed++;
  console.log(`PASS ${label}`);
}

try {
  await client.initialize();
  await tool('mount_project', { enable_vector: false, auto_sync: false });
  await check('未请求向量的挂载：vector 检索降级', () => checkSearch('vector'));
  await check('请求向量的挂载降级并回显编译原因', async () => {
    const mount = await tool('mount_project', { enable_vector: true, auto_sync: false });
    assert.equal(mount.vector, false);
    assert.equal(mount.vector_degraded, true);
    assert.equal(mount.vector_degraded_reason, reason);
  });
  await check('请求向量的挂载：vector 检索降级', () => checkSearch('vector'));
  await check('请求向量的挂载：hybrid 检索降级', () => checkSearch('hybrid'));
  assert.deepEqual(client.stdoutPollution, []);
  console.log(`${passed}/4 PASS`);
} finally {
  await client.kill();
}
