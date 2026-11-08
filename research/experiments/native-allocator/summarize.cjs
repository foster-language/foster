const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),os=require('node:os'),assert=require('node:assert/strict');
const repo=path.resolve(__dirname,'../../..'),root=path.join(repo,'target/research/taker-mimalloc');
const read=f=>JSON.parse(fs.readFileSync(path.join(root,f),'utf8'));
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const result=read('results.json');
result.hardware={cpu:os.cpus()[0].model,platform:`${os.platform()} ${os.release()} ${os.arch()}`};
result.revisions={compiler:'e1036ac697ab23145d51b529bbc7df0ce3aa9680',taker:'b41699487bc707fed75f981933de13b48f8d08d7'};
result.allocator={wrapper:'mimalloc 0.1.52',sys:'libmimalloc-sys 0.1.49',bundled:'3.3.2',features:[],scope:'Rust global allocator; no C malloc override'};
result.compilerSha256=hash(path.join(root,'../taker-cursor-access-final/compiler.exe'));
const source=fs.readFileSync(path.join(root,'system/original-entry.rs'));
assert(source.equals(fs.readFileSync(path.join(root,'mimalloc/original-entry.rs'))));
result.entrySha256=crypto.createHash('sha256').update(source).digest('hex');
result.runtimeSha256=hash(path.join(repo,'target/research/taker-frame-context/runtime-cache/99ae074a025f8f86/libfoster_native_runtime.rlib'));
result.memory=read('memory.json');
result.profiles={};
result.profileGrouping={heap:'Rtl\\w*Heap|GetProcessHeap|HeapAlloc|HeapFree|mi_|___rust_alloc|___rust_dealloc|___rust_realloc',executionControl:'cancellation_point|failure_pending|execution_context'};
for(const backend of ['system','mimalloc']){
 const self={},runs=[];let samples=0,failures=0;
 for(let fork=0;fork<3;fork++){
  const p=read(`${backend}/profile-${fork}.json`);assert.equal(p.exitCode,0);assert.equal(p.contextFailures,0);
  samples+=p.samples;failures+=p.contextFailures;runs.push({fork,samples:p.samples,cpuMilliseconds:p.cpuMilliseconds});
  for(const [name,count] of Object.entries(p.self))self[name]=(self[name]||0)+count;
 }
 const count=re=>Object.entries(self).filter(([s])=>re.test(s)).reduce((sum,[,n])=>sum+n,0);
 result.profiles[backend]={samples,contextFailures:failures,runs,heapSelfSamples:count(new RegExp(result.profileGrouping.heap)),executionControlSelfSamples:count(new RegExp(result.profileGrouping.executionControl)),self};
}
const sourceHashes={};
function walk(dir){for(const d of fs.readdirSync(dir,{withFileTypes:true})){const f=path.join(dir,d.name);if(d.isDirectory())walk(f);else if(d.name.endsWith('.fos')||d.name==='foster.toml')sourceHashes[path.relative(repo,f).replaceAll('\\','/')]=hash(f);}}
walk(path.resolve(repo,'../taker_foster/src'));
for(const f of ['../taker_foster/foster.toml','benchmarks/taker/main.fos','benchmarks/taker/TakerSpeed.java'])sourceHashes[f]=hash(path.resolve(repo,f));
result.sourceHashes=sourceHashes;
fs.writeFileSync(path.join(repo,'research/results/taker-mimalloc.json'),JSON.stringify(result,null,2)+'\n');
for(const w of ['literal16','integer9','scan256','trimmed_integer']){
 const get=b=>result.summary.find(r=>r.workload===w&&r.backend===b).medianNs;
 console.log(w,JSON.stringify({systemUs:get('system')/1000,mimallocUs:get('mimalloc')/1000,javaUs:get('java')/1000,reductionPercent:100*(1-get('mimalloc')/get('system')),speedup:get('system')/get('mimalloc'),javaGap:get('mimalloc')/get('java')}));
}
for(const [name,p]of Object.entries(result.profiles))console.log(name,JSON.stringify({samples:p.samples,heapPercent:100*p.heapSelfSamples/p.samples,controlPercent:100*p.executionControlSelfSamples/p.samples,top:Object.entries(p.self).sort((a,b)=>b[1]-a[1]).slice(0,12)}));
