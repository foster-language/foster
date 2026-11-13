// Run alone, after the ignored Rust builder has finished. Diagnostic timings only.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process'),assert=require('node:assert/strict');
const base=path.resolve(__dirname,'../../../target/research/scanner-regression-2026-11-12');
const names=process.argv.slice(2);assert(names.length);
const median=a=>{a=[...a].sort((x,y)=>x-y);const n=a.length;return n%2?a[n>>1]:(a[n/2-1]+a[n/2])/2;};
(async()=>{
 const rows=[];
 for(const name of names){
  const p=cp.spawn(path.join(base,name,'scanner.exe'),[],{windowsHide:true,stdio:['ignore','pipe','pipe']});let output='';p.stdout.on('data',x=>output+=x);p.stderr.on('data',x=>output+=x);
  const status=await new Promise((resolve,reject)=>{p.on('error',reject);p.on('close',resolve);});fs.writeFileSync(path.join(base,name,'diagnostic.log'),output);assert.equal(status,0,output);
  const samples=output.split(/\r?\n/).filter(l=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(l)).map(l=>{const [workload,n,ns,sum]=l.split(',');assert.equal(+sum,+n*(+workload.match(/_(\d+)$/)[1]));return{workload,ns:+ns/+n};});assert.equal(samples.length,160);
  const summary=Object.fromEntries([...new Set(samples.map(r=>r.workload))].map(w=>[w,median(samples.filter(r=>r.workload===w).map(r=>r.ns))]));rows.push({name,status,checkedBatches:samples.length,summary});
  fs.writeFileSync(path.join(base,'ablation-timings.json'),JSON.stringify(rows,null,2)+'\n');console.log(JSON.stringify({name,fullText256:summary.full_text_256,fullText4096:summary.full_text_4096}));
 }
})().catch(e=>{console.error(e);process.exitCode=1;});
