const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process'),assert=require('node:assert/strict'),crypto=require('node:crypto');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-regression-2026-11-12');
const names=process.argv.slice(2);assert(names.length);
const scanner=JSON.parse(fs.readFileSync(path.join(root,'target/research/callable-cleanup-2026-11-12/code-evidence.json'))).evidence[1].scannerSymbol;
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const rows=names.map(name=>{
 const dir=path.join(base,name),r=cp.spawnSync('C:/Program Files/LLVM/bin/llvm-objdump.exe',['-dr',path.join(dir,'program.obj')],{encoding:'utf8',maxBuffer:32*1024*1024});assert.equal(r.status,0,r.stderr);fs.writeFileSync(path.join(dir,'assembly.txt'),r.stdout);
 const sections=r.stdout.split(/(?=^[0-9a-f]+ <)/m),wrapper=sections.find(s=>s.includes('<'+scanner+'>:'));assert(wrapper);
 const prefixes=[wrapper,sections.find(s=>s.includes('<'+scanner.replace('foster_region_','foster_body_')+'>:'))].map(s=>{assert(s);return s.match(/foster_loop_(\d+)_generic/)[0].replace('_generic','_');});
 const versions=sections.filter(s=>prefixes.some(prefix=>new RegExp('<'+prefix+'l\\d+>:').test(s))).map(s=>{
  const name=s.match(/<(foster_loop_[^>]+)>:/)[1];fs.writeFileSync(path.join(dir,name+'.asm'),s);
  const inst=s.split(/\r?\n/).flatMap(l=>{const m=l.match(/^\s*([0-9a-f]+):\s+(?:(?:[0-9a-f]{2})\s+)+\t(.+)$/);return m?[{address:parseInt(m[1],16),text:m[2]}]:[];});
  const back=inst.find(i=>{const m=i.text.match(/^jmp\s+0x([0-9a-f]+)/);return m&&parseInt(m[1],16)<i.address;});assert(back);
  const head=parseInt(back.text.match(/^jmp\s+0x([0-9a-f]+)/)[1],16),start=inst.findIndex(i=>i.address===head),end=inst.findIndex((i,n)=>n>=start&&/^movzbq\s+\(/.test(i.text));assert(end>start);
  const fast=inst.slice(start,end+1);
  return{name,frameBytes:+s.match(/subq\s+\$(\d+), %rsp/)[1],machineInstructions:inst.length,fastPrefixStackReloads:fast.filter(i=>/\d+\(%rsp\),/.test(i.text)).length,fastPrefix:fast.map(i=>i.text)};
 });
 return{name,objectSha256:hash(path.join(dir,'program.obj')),versions};
});
assert.equal(rows.find(r=>r.name==='control')?.objectSha256,hash(path.join(root,'target/research/callable-cleanup-2026-11-12/after/program.obj')));
fs.writeFileSync(path.join(base,'ablation-code.json'),JSON.stringify(rows,null,2)+'\n');console.log(JSON.stringify(rows.map(r=>({...r,versions:r.versions.map(({fastPrefix,...v})=>v)})),null,2));
