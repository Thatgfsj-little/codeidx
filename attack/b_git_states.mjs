import { McpStdioClient } from '/home/thatgfsj/AIagent/codeidx-acceptance/bb_client.mjs';
import { execSync } from 'node:child_process';
import { mkdirSync, writeFileSync, rmSync } from 'node:fs';
const bin = process.argv[2];
const R = '/tmp/red-b'; rmSync(R,{recursive:true,force:true}); mkdirSync(R,{recursive:true});
const sh = (c) => execSync(c,{encoding:'utf8',stdio:['ignore','pipe','pipe']});
const G = (d,a) => sh(`git -C '${d}' -c user.email=a@b -c user.name=t ${a}`);
function repo(name){ const d=R+'/'+name; mkdirSync(d); writeFileSync(d+'/a.rs','pub fn a() -> u32 { 1 }\n'); writeFileSync(d+'/b.rs','pub fn b() {}\n'); G(d,'init -q'); G(d,'add -A'); G(d,'commit -qm init'); return d; }
const cases = {};
// 1 index 损坏
{ const d=repo('index-corrupt'); writeFileSync(d+'/.git/index','GARBAGE'); cases[d]={truth:'unknown'}; }
// 2 HEAD 指向不存在的对象
{ const d=repo('head-missing'); writeFileSync(d+'/.git/refs/heads/main','deadbeef'.repeat(5)+'\n'); cases[d]={truth:'broken-head'}; }
// 3 .git 是指向无效路径的文件
{ const d=R+'/gitfile-bad'; mkdirSync(d); writeFileSync(d+'/a.rs','fn a(){}\n'); writeFileSync(d+'/.git','gitdir: /nonexistent/xyz\n'); cases[d]={truth:'not-git'}; }
// 4 detached HEAD 干净
{ const d=repo('detached'); G(d,'checkout -q --detach'); cases[d]={truth:'clean'}; }
// 5 空仓库无提交
{ const d=R+'/empty'; mkdirSync(d); writeFileSync(d+'/a.rs','fn a(){}\n'); G(d,'init -q'); cases[d]={truth:'no-head'}; }
// 6 assume-unchanged 文件被改：git 视为干净，但内容已变
{ const d=repo('assume-unchanged'); G(d,'update-index --assume-unchanged a.rs'); writeFileSync(d+'/a.rs','pub fn a() -> u32 { 999 }\n'); cases[d]={truth:'dirty-hidden'}; }
// 7 skip-worktree 文件被改
{ const d=repo('skip-worktree'); G(d,'update-index --skip-worktree b.rs'); writeFileSync(d+'/b.rs','pub fn b() { changed() }\n'); cases[d]={truth:'dirty-hidden'}; }
// 8 shallow clone
{ const src=repo('shallow-src'); writeFileSync(src+'/a.rs','pub fn a() -> u32 { 2 }\n'); G(src,'commit -qam two'); sh(`git clone -q --depth 1 file://${src} ${R}/shallow`); cases[R+'/shallow']={truth:'clean'}; }
// 9 CRLF 归一化：git 认为脏但工作区字节与 HEAD 不同
{ const d=repo('crlf'); writeFileSync(d+'/.gitattributes','*.rs text eol=lf\n'); G(d,'add .gitattributes'); G(d,'commit -qm attrs'); writeFileSync(d+'/a.rs','pub fn a() -> u32 { 1 }\r\n'); cases[d]={truth:'crlf'}; }
const c = new McpStdioClient(bin); const rows=[];
try { await c.initialize();
  for (const [d,meta] of Object.entries(cases)) {
    const m = await c.tool('mount_project',{path:d,format:'json'});
    if (!m.json) { rows.push([d.split('/').pop(),meta.truth,'MOUNT-ERR',m.text.slice(0,120)]); continue; }
    const g = m.json.provenance.git;
    const fp = m.json.provenance.content_fingerprint.slice(0,10);
    rows.push([d.split('/').pop(), meta.truth, `det=${+g.detected} head=${g.head.slice(0,8)||'-'} known=${+g.dirty_counts_known} dt=${g.dirty_tracked} ut=${g.untracked}`, JSON.stringify(g.reason).slice(0,110), fp]);
  }
  if (c.stdoutPollution.length) rows.push(['STDOUT','','POLLUTED','','']);
} finally { if (c && !c.exited) await c.kill(); }
for (const r of rows) console.log(r.join(' | '));