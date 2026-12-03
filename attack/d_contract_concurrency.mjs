import { McpStdioClient } from '/home/thatgfsj/AIagent/codeidx-acceptance/bb_client.mjs';
import { execSync } from 'node:child_process';
import { mkdirSync, writeFileSync, rmSync } from 'node:fs';
const bin = process.argv[2];
const R='/tmp/red-d'; rmSync(R,{recursive:true,force:true}); mkdirSync(R,{recursive:true});
const sh=(c)=>execSync(c,{encoding:'utf8',stdio:['ignore','pipe','pipe']});
function repo(n,files){ const d=R+'/'+n; mkdirSync(d); for(const[f,c] of Object.entries(files)) writeFileSync(d+'/'+f,c); sh(`git -C ${d} init -q && git -C ${d} add -A && git -C ${d} -c user.email=a@b -c user.name=t commit -qm i`); return d; }
const A=repo('A',{'a.rs':'fn a(){}\n','b.rs':'fn b(){}\n'});
const B=repo('B',{'a.rs':'fn a(){}\n','c.rs':'fn c(){}\n'});
const out=[];
const c = new McpStdioClient(bin);
try { await c.initialize();
  await c.tool('mount_project',{path:A}); await c.tool('mount_project',{path:B});
  // 越界参数
  for (const mi of [0,-1,999999]) { const r=await c.tool('compare_trees',{path_a:A,path_b:B,max_items:mi,format:'json'}); out.push(['max_items='+mi, r.json? 'max='+r.json.max_items+' differ='+r.json.differ.length : 'ERR '+r.text.slice(0,80)]); }
  for (const fmt of ['xml','','COMPACT']) { const r=await c.tool('compare_trees',{path_a:A,path_b:B,format:fmt}); out.push(['format='+JSON.stringify(fmt), r.isError? 'rejected: '+r.text.slice(0,70): (r.json?'json':'text '+r.text.slice(0,40))]); }
  { const cands=Array.from({length:40},()=>A); const r=await c.tool('inspect_artifact',{artifact_path:'/home/thatgfsj/AIagent/codeidx-acceptance/artifacts/new-api',candidates:cands,format:'json'}); out.push(['candidates=40', r.isError?'rejected: '+r.text.slice(0,70):'accepted n='+(r.json?.candidates?.length)]); }
  { const r=await c.tool('compare_trees',{path_a:A,path_b:A,format:'json'}); out.push(['self-compare', 'identical='+r.json?.identical+' consistent='+r.json?.snapshot_consistent]); }
  { const r=await c.tool('mount_project',{path:''}); out.push(['empty-path-mount', r.isError?'rejected: '+r.text.slice(0,70):'ACCEPTED '+JSON.stringify(r.json?.path)]); }
  { const r=await c.tool('compare_trees',{path_a:A,path_b:R+'/nope',format:'json'}); out.push(['compare-unmounted', r.isError?'rejected: '+r.text.slice(0,70):'ACCEPTED']); }
  // 并发：20 路 compare/list/sync 同时打
  const tasks=[]; for(let i=0;i<20;i++){ tasks.push(c.tool('compare_trees',{path_a:A,path_b:B,format:'json'})); tasks.push(c.tool('list_mounted_projects',{format:'json'})); tasks.push(c.tool('sync_project',{path:A,format:'json'})); }
  const res=await Promise.allSettled(tasks);
  const rej=res.filter(r=>r.status==='rejected');
  const bad=res.filter(r=>r.status==='fulfilled' && r.value.json && r.value.json.identical===true && r.value.json.differ && r.value.json.differ.length>0);
  out.push(['concurrent x60', 'rejected='+rej.length+' contradictory='+bad.length+(rej.length?' first='+rej[0].reason?.message?.slice(0,60):'')]);
  out.push(['stdout polluted', String(c.stdoutPollution.length)]);
  out.push(['process alive after flood', String(!c.exited)]);
} finally { if (c && !c.exited) await c.kill(); }
for (const [k,v] of out) console.log(k.padEnd(22)+' | '+v);