#!/usr/bin/env node
// 验收：大仓库挂载不再让客户端等到超时，而是拿到 status=mounting + 进度。
// 用法：node bb_mount_progress.mjs <codeidx-mcp> <大目录>
import { McpStdioClient } from '/home/thatgfsj/AIagent/codeidx-acceptance/bb_client.mjs';
const [bin, target] = process.argv.slice(2);
let bad = 0;
const ck = (ok, m) => { console.log((ok ? 'PASS ' : 'FAIL ') + m); if (!ok) bad++; };
const c = new McpStdioClient(bin);
try {
  await c.initialize();
  // 1) 小预算：必须在预算内返回，且是 mounting 而非错误
  const t0 = Date.now();
  const r1 = await c.tool('mount_project', { path: target, auto_sync: false, wait_ms: 1500, format: 'json' });
  const waited = Date.now() - t0;
  ck(!r1.isError, '小预算调用不报错（实得 isError=' + r1.isError + '）');
  ck(waited < 8000, '在预算附近返回，未等到客户端超时（实得 ' + waited + 'ms）');
  ck(r1.json.status === 'mounting', "status=mounting（实得 " + r1.json.status + "）");
  ck(r1.json.mounted === false, 'mounted=false');
  ck(typeof r1.json.progress?.phase === 'string' && r1.json.progress.phase.length > 0, 'phase 非空：' + r1.json.progress?.phase);
  ck(r1.json.progress?.retry_after_ms > 0, 'retry_after_ms>0（实得 ' + r1.json.progress?.retry_after_ms + '）');
  // 2) list 必须能看到进行中的项目
  const lst = await c.tool('list_mounted_projects', { format: 'json' });
  ck((lst.json.mounting || []).some(m => m.path === target || target.startsWith(m.path)), 'list 的 mounting 列出该项目');
  // 3) 查询工具应给出“仍在挂载”的可执行提示，而不是“未挂载”
  const q = await c.tool('search_code', { path: target, query: 'fn', mode: 'keyword', top_k: 1 });
  const qt = q.text || '';
  ck(q.isError === true, '未就绪时查询报错（符合既有契约）');
  ck(/still mounting/.test(qt), '错误文案说明仍在挂载：' + JSON.stringify(qt.slice(0, 120)));
  // 4) 重试不新建任务：进度只会前进
  const r2 = await c.tool('mount_project', { path: target, auto_sync: false, wait_ms: 1500, format: 'json' });
  ck(r2.json.status === 'mounting', '重试仍为 mounting');
  ck(r2.json.elapsed_ms >= r1.json.elapsed_ms, '同一任务被接续：elapsed 不回退（' + r1.json.elapsed_ms + ' -> ' + r2.json.elapsed_ms + '）');
  ck(r2.json.progress.files_indexed >= r1.json.progress.files_indexed, '进度单调不减');
  // 5) unmount 可以取消进行中的挂载
  const un = await c.tool('unmount_project', { path: target, format: 'json' });
  ck(!un.isError && un.json.unmounted === true, 'unmount 能取消进行中的挂载');
  ck(c.stdoutPollution.length === 0, 'stdout 无污染');
} finally { if (c && !c.exited) await c.kill(); }
console.log(bad ? '\n' + bad + ' 项 FAIL' : '\n全部通过');
process.exit(bad ? 1 : 0);