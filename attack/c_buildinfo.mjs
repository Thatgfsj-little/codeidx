import { McpStdioClient } from '/home/thatgfsj/AIagent/codeidx-acceptance/bb_client.mjs';
import { readFileSync, writeFileSync, mkdirSync, rmSync, openSync, ftruncateSync, closeSync } from 'node:fs';
const bin = process.argv[2];
const R='/tmp/red-c'; rmSync(R,{recursive:true,force:true}); mkdirSync(R,{recursive:true});
const MAGIC = Buffer.from('\xff Go buildinf:','latin1');
function uv(n){ const o=[]; let x=BigInt(n); while(x>=0x80n){o.push(Number(x&0x7fn)|0x80); x>>=7n;} o.push(Number(x)); return Buffer.from(o); }
function bi({pad=0, ptr=8, flags=2, ver='go1.26', mod, rawLen}){
  const head = Buffer.alloc(32); MAGIC.copy(head,0); head[14]=ptr; head[15]=flags;
  const v = Buffer.from(ver); const m = Buffer.from(mod ?? ('\x30\x77\xaf\x0c\x92\x74\x08\x02\x41\xe1\xc1\x07\xe6\xd6\x18\xe6'+'path\tx\nbuild\tvcs.revision='+'a'.repeat(40)+'\n'+'\xf9\x32\x43\x31\x86\x18\x20\x72\x00\x82\x42\x10\x41\x16\xd8\xf2'),'latin1');
  return Buffer.concat([Buffer.alloc(pad), head, uv(v.length), v, uv(rawLen ?? m.length), m]);
}
const cases = {
  'aligned-ok': bi({pad:64}),
  'misaligned': bi({pad:65}),
  'huge-len': bi({pad:64, rawLen: 2**40}),
  'len-u64max': Buffer.concat([bi({pad:64}).subarray(0,64+32), Buffer.from([0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0xff,0x01])]),
  'uvarint-unterminated': Buffer.concat([bi({pad:64}).subarray(0,64+32), Buffer.alloc(20,0x80)]),
  'truncated-after-magic': bi({pad:64}).subarray(0,64+20),
  'tiny': Buffer.from([0xff,0x20]),
  'empty': Buffer.alloc(0),
  'ptr-weird': bi({pad:64, ptr:255}),
  'legacy-flags0': bi({pad:64, flags:0}),
  'double-magic-first-bad': Buffer.concat([bi({pad:64, rawLen:2**30}), bi({pad:16})]),
  'non-utf8': bi({pad:64, ver:'\xff\xfe\xfd'}),
  'no-sentinel': bi({pad:64, mod:'path\tx\nbuild\tvcs.revision='+'b'.repeat(40)+'\n'}),
  'fake-rev-injection': bi({pad:64, mod:'\x30\x77\xaf\x0c\x92\x74\x08\x02\x41\xe1\xc1\x07\xe6\xd6\x18\xe6'+'build\tvcs.revision=a2e28b4283c887ed676cfd81fdb8ab17306d2d82\tinjected\nbuild\tvcs.revision=a2e28b4283c887ed676cfd81fdb8ab17306d2d82\n'+'\xf9\x32\x43\x31\x86\x18\x20\x72\x00\x82\x42\x10\x41\x16\xd8\xf2'}),
};
for (const [n,b] of Object.entries(cases)) writeFileSync(R+'/'+n, b);
// 稀疏大文件：8GB 空洞，末尾放合法 buildinfo
{ const p=R+'/sparse-8g'; const fd=openSync(p,'w'); ftruncateSync(fd, 8*2**30); closeSync(fd); }
const c = new McpStdioClient(bin);
try { await c.initialize();
  for (const n of [...Object.keys(cases),'sparse-8g']) {
    const t0=Date.now();
    let line;
    try {
      const r = await Promise.race([c.tool('inspect_artifact',{artifact_path:R+'/'+n,candidates:['/home/thatgfsj/AIagent/codeidx-acceptance/trees/baseline'],format:'json'}), new Promise((_,rej)=>setTimeout(()=>rej(new Error('TIMEOUT 60s')),60000))]);
      if (!r.json) line = 'ERR '+r.text.slice(0,140);
      else { const g=r.json.go_buildinfo; line = `found=${+g.found} rev=${(g.vcs_revision||'-').slice(0,12)} match=${JSON.stringify(r.json.matched_tree).slice(-20)} notes=${JSON.stringify(r.json.notes).slice(0,120)}`; }
    } catch(e) { line = 'EXC '+e.message; }
    console.log(n.padEnd(24)+' '+(Date.now()-t0+'ms').padStart(7)+'  '+line);
  }
  console.log('process alive:', !c.exited, ' stdout polluted:', c.stdoutPollution.length);
} finally { if (c && !c.exited) await c.kill(); }