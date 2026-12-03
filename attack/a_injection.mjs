import { McpStdioClient } from '/home/thatgfsj/AIagent/codeidx-acceptance/bb_client.mjs';
import { execSync } from 'node:child_process';
import { mkdirSync, writeFileSync, rmSync } from 'node:fs';
const bin = process.argv[2];
const R = '/tmp/red-a'; rmSync(R, {recursive:true, force:true}); mkdirSync(R, {recursive:true});
const sh = (c) => execSync(c, {encoding:'utf8', stdio:['ignore','pipe','pipe']});
const findings = [];
const note = (sev, msg) => { findings.push(sev+' '+msg); console.log(sev+' '+msg); };
// 树 1：git 仓库，分支名含制表；文件名含换行/制表/反斜杠/ANSI
const t1 = R+'/tree1'; mkdirSync(t1);
writeFileSync(t1+'/ok.rs', 'fn ok(){}\n');
sh(`git -C ${t1} init -q && git -C ${t1} add -A && git -C ${t1} -c user.email=a@b -c user.name=t commit -qm i`);
let branchOk = true; try { sh(`git -C ${t1} checkout -q -b 'feat\\x'`); } catch { branchOk = false; }
const evil = ['nl\nname.rs', 'tab\tname.rs', 'bs\\name.rs', 'ansi\x1b[31mred.rs', 'cr\rname.rs'];
for (const n of evil) writeFileSync(t1+'/'+n, 'fn e(){}\n');
// 树 2：t1 的拷贝去掉 .git，再改一个怪名文件
const t2 = R+'/tree2'; sh(`cp -r ${t1} ${t2} && rm -rf ${t2}/.git`);
writeFileSync(t2+'/nl\nname.rs', 'fn changed(){}\n');
// 树 3：以 - 开头的目录名（git -C 参数注入）
const t3 = R+'/-dashdir'; mkdirSync(t3); writeFileSync(t3+'/a.rs','fn a(){}\n');
sh(`git -C '${t3}' init -q && git -C '${t3}' add -A && git -C '${t3}' -c user.email=a@b -c user.name=t commit -qm i`);
const c = new McpStdioClient(bin);
try {
  await c.initialize();
  for (const p of [t1,t2,t3]) { const m = await c.tool('mount_project',{path:p,format:'compact'}); if (!/mounted=1/.test(m.text)) note('MAJOR','mount failed '+p+': '+m.text.slice(0,200)); }
  // list：每行必须 18 列，行数 = 1 + 项目数
  const l = await c.tool('list_mounted_projects',{format:'compact'});
  const rows = l.text.replace(/\n$/,'').split('\n');
  if (rows.length !== 4) note('MAJOR','list rows='+rows.length+' expected 4: '+JSON.stringify(l.text).slice(0,400));
  for (const r of rows.slice(1)) { const n = r.split('\t').length; if (n !== 18) note('MAJOR','list row has '+n+' cols: '+JSON.stringify(r).slice(0,200)); }
  if (/\x1b/.test(l.text)) note('MINOR','raw ESC byte in list compact');
  // -dashdir 必须被识别为 git
  const lj = await c.tool('list_mounted_projects',{format:'json'});
  const d = lj.json.projects.find(p=>p.path.endsWith('-dashdir'));
  if (!d?.git_detected) note('MAJOR','-dashdir git not detected: '+JSON.stringify(d?.git_reason));
  const b1 = lj.json.projects.find(p=>p.path.endsWith('tree1'));
  console.log('tree1 branch json =', JSON.stringify(b1.branch), 'branchOk=', branchOk);
  // compare：每个数据行恰好 2 列，且行数 = 2 + only_a+only_b+differ
  const cm = await c.tool('compare_trees',{path_a:t1,path_b:t2,format:'compact'});
  const cj = await c.tool('compare_trees',{path_a:t1,path_b:t2,format:'json'});
  const cr = cm.text.replace(/\n$/,'').split('\n');
  const expect = 2 + cj.json.only_a.length + cj.json.only_b.length + cj.json.differ.length;
  if (cr.length !== expect) note('MAJOR','compare rows='+cr.length+' expected '+expect+': '+JSON.stringify(cm.text).slice(0,400));
  for (const r of cr.slice(2)) if (r.split('\t').length !== 2) note('MAJOR','compare row cols != 2: '+JSON.stringify(r));
  if (/\x1b/.test(cm.text)) note('MINOR','raw ESC byte in compare compact (terminal injection)');
  console.log('compare compact:\n'+cm.text);
  // inspect_artifact：candidate 路径含换行
  const ia = await c.tool('inspect_artifact',{artifact_path:'/home/thatgfsj/AIagent/codeidx-acceptance/artifacts/new-api',candidates:[t1, t3, R+'/no\nsuch'],format:'compact'});
  const ir = ia.text.replace(/\n$/,'').split('\n');
  console.log('inspect compact:\n'+ia.text);
  for (const r of ir.slice(1)) { if (!r.startsWith('note\t') && r.split('\t').length !== 4) note('MAJOR','inspect cand row cols != 4: '+JSON.stringify(r)); }
  if (c.stdoutPollution.length) note('BLOCKER','stdout pollution: '+JSON.stringify(c.stdoutPollution).slice(0,300));
} finally { if (c && !c.exited) await c.kill(); }
console.log('\n=== batch A findings: '+findings.length+' ===\n'+findings.join('\n'));