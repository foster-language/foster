// Prebuilt variants: no compilation or profiling overlaps the timing runs.
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {spawnSync}=require('node:child_process');
const crypto=require('node:crypto');
const root=process.argv[2]?path.resolve(process.argv[2]):path.resolve(__dirname,'../../../target/research/taker-mimalloc');
const classes=process.argv[3]?path.resolve(process.argv[3]):path.resolve(__dirname,'../../../target/research/taker-cursor-access-final/run/classes');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const median=a=>[...a].sort((a,b)=>a-b)[Math.floor(a.length/2)];
const results={timestamp:new Date().toISOString(),forks:7,samples:[],binaries:{}};
const variants={system:[path.join(root,'system/benchmark.exe'),[]],mimalloc:[path.join(root,'mimalloc/benchmark.exe'),[]],java:['C:/Program Files/Java/jdk-21/bin/java.exe',['-Xms256m','-Xmx256m','-cp',classes,'TakerSpeed']]};
for(const name of ['system','mimalloc'])results.binaries[name]=hash(variants[name][0]);
if(fs.existsSync(path.join(root,'system/generated-program.obj')))results.objectSha256=hash(path.join(root,'system/generated-program.obj'));
for(let fork=0;fork<results.forks;fork++)for(const name of (fork%2?Object.keys(variants).reverse():Object.keys(variants))){
 const [exe,args]=variants[name],run=spawnSync(exe,args,{encoding:'utf8',timeout:120000});
 assert.equal(run.status,0,run.stderr);
 fs.writeFileSync(path.join(root,`${name}-${fork}.log`),run.stdout+run.stderr);
 const rows=run.stdout.trim().split(/\r?\n/).filter(l=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(l)).map(l=>{const [workload,iterations,elapsedNs,checksum]=l.split(',');return {fork,backend:name,workload,iterations:+iterations,elapsedNs:+elapsedNs,checksum:+checksum,nsPerParse:+elapsedNs/+iterations};});
 assert.equal(rows.length,20);
 for(const [w,expected] of Object.entries({literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789})){
  const batch=rows.filter(r=>r.workload===w);assert.equal(batch.length,5);
  for(const r of batch){assert.equal(r.checksum,r.iterations*expected);assert(r.elapsedNs>0);}
 }
 results.samples.push(...rows);
 fs.writeFileSync(path.join(root,'results.json'),JSON.stringify(results,null,2));
 console.log(JSON.stringify({fork,backend:name,nsPerParse:Object.fromEntries([...new Set(rows.map(r=>r.workload))].map(w=>[w,median(rows.filter(r=>r.workload===w).map(r=>r.nsPerParse))]))}));
}
results.summary=[];
for(const workload of ['literal16','integer9','scan256','trimmed_integer'])for(const backend of Object.keys(variants)){
 const forks=Array.from({length:7},(_,f)=>median(results.samples.filter(r=>r.fork===f&&r.backend===backend&&r.workload===workload).map(r=>r.nsPerParse)));
 results.summary.push({workload,backend,medianNs:median(forks),minForkMedianNs:Math.min(...forks),maxForkMedianNs:Math.max(...forks),forkMedianNs:forks});
}
fs.writeFileSync(path.join(root,'results.json'),JSON.stringify(results,null,2)+'\n');
console.log(JSON.stringify(results.summary,null,2));
