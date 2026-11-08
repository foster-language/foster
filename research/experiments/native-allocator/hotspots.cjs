// Aggregate main-thread self samples from the production-default diagnostic build.
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict'),crypto=require('node:crypto');
const repo=path.resolve(__dirname,'../../..'),root=path.join(repo,'target/research/mimalloc-default');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const names=new Map(fs.readFileSync(path.join(root,'symbols.tsv'),'utf8').trim().split(/\r?\n/).map(l=>{const [id,source,name,specialization]=l.split('\t');return [+id,{source:+source,name,specialization}];}));
const map=fs.readFileSync(path.join(root,'diagnostic/native.map'),'utf8');
const mapped=new Set([...map.matchAll(/\bfoster_body_(\d+)\b/g)].map(m=>+m[1]));
assert.deepEqual([...mapped].sort((a,b)=>a-b),[...names.keys()].sort((a,b)=>a-b),'source mapping must match every generated body');
const self={},runs=[];let samples=0;
for(let fork=0;fork<7;fork++){
 const p=JSON.parse(fs.readFileSync(path.join(root,`diagnostic/profile-${fork}.json`),'utf8'));
 assert.equal(p.exitCode,0);assert.equal(p.contextFailures,0);
 const rows=p.stdout.split(/\r?\n/).filter(l=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(l));assert.equal(rows.length,20);
 for(const row of rows){const [w,iterations,,checksum]=row.split(',');assert.equal(+checksum,+iterations*({literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789})[w]);}
 samples+=p.samples;runs.push({fork,samples:p.samples,cpuMilliseconds:p.cpuMilliseconds,elapsedMilliseconds:p.elapsedMilliseconds,contextFailures:p.contextFailures});
 for(const [name,n]of Object.entries(p.self))self[name]=(self[name]||0)+n;
}
const patterns={cancellationPoll:'^foster_rt_v5_cancellation_point_in$',failurePending:'^foster_rt_v5_failure_pending_in$',contextAcquisition:'^foster_rt_v5_failure_state$',allocator:'mi_|Rtl\\w*Heap|GetProcessHeap|HeapAlloc|HeapFree|___rust_(alloc|dealloc|realloc)|^foster_rt_v5_(alloc|dealloc)$',memoryCopy:'^(memcpy|memmove|memset|strncpy)$',generatedCleanup:'^foster_drop_',unresolved:'^unresolved'};
const groups=Object.fromEntries(Object.entries(patterns).map(([label,pattern])=>{const re=new RegExp(pattern);const count=Object.entries(self).filter(([name])=>re.test(name)).reduce((n,[,v])=>n+v,0);return [label,{samples:count,percent:100*count/samples}];}));
const top=Object.entries(self).sort((a,b)=>b[1]-a[1]).map(([symbol,count])=>({symbol,name:names.get(+symbol.match(/^foster_body_(\d+)$/)?.[1])?.name||symbol,samples:count,percent:100*count/samples}));
const result={timestamp:new Date().toISOString(),compilerSha256:hash(path.join(root,'compiler.exe')),executableSha256:hash(path.join(root,'diagnostic/benchmark.exe')),objectSha256:hash(path.join(root,'diagnostic/profile-program.obj')),sourceMappingBodyCount:mapped.size,samples,runs,patterns,groups,top};
fs.writeFileSync(path.join(repo,'research/results/taker-mimalloc-hotspots.json'),JSON.stringify(result,null,2)+'\n');
console.log(JSON.stringify({samples,groups,top:top.slice(0,25)},null,2));
