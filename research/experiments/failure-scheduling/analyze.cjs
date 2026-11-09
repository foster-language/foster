const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const repo=path.resolve(__dirname,'../../..'),root=path.join(repo,'target/research/taker-failure-scheduling');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const read=f=>JSON.parse(fs.readFileSync(path.join(root,f),'utf8'));
const result=read('run/results.json');
assert.equal(result.summary.length,12);assert.equal(result.samples.length,420);
result.change={baseRevision:'995973d',description:'separate failure observation from scheduling/cancellation; independent state bytes; unchanged placement and actor budget',allocator:'mimalloc 0.1.52 / bundled 3.3.2 in both native variants',rust:'1.98.1',cranelift:'0.134.4',takerRevision:'b41699487bc707fed75f981933de13b48f8d08d7'};
const testLogs=['native-v2-tests.log','v2-check-failures_before_and_during_scheduling.log','v2-check-failure_cache.log','v2-check-polling-tests.log','v2-check-boundary_tests.log','abi-v2-tests.log','runtime-v2-tests.log','documentation-v2-tests.log'];
const tests=new Set();
for(const log of testLogs){const s=fs.readFileSync(path.join(root,log),'utf8');assert.match(s,/test result: ok\./);assert.doesNotMatch(s,/test result: FAILED/);for(const m of s.matchAll(/^test (.+) \.\.\. ok$/gm))tests.add(m[1]);}
assert.equal(tests.size,89);
result.validation={uniqueRustTests:tests.size,tests:[...tests].sort(),logs:testLogs,takerRegressionGroups:8,takerOptimizationModes:2,documentationMethod:'Unchanged test source compiled directly against the fresh release libfoster and frozen compiler'};
result.packedPrototype=read('packed-results.json');
result.packedPrototypeNote='Initial packed-bit prototype was replaced after a scanning regression; retained as exploratory evidence, not the final implementation.';
result.excludedRun={path:'target/research/taker-failure-scheduling/interfered-v2-results.json',sha256:hash(path.join(root,'interfered-v2-results.json')),reason:'Editor Cargo check restarted during timing; replaced by the complete fresh seven-process comparison recorded here.'};
result.implementationHashes={};
for(const f of ['bytecode/src/native/abi.rs','compiler/native/src/native/operations.rs','compiler/native/src/native/runtime.rs','compiler/native/src/native/inline_poll_test.rs','compiler/native/src/native/boundary_tests.rs','compiler/native/src/native/runtime_profile.rs','runtime/src/host.rs','runtime/src/lib.rs','runtime/src/poll_state.rs','runtime/src/tests.rs','tests/tooling/agent_documentation.rs'])result.implementationHashes[f]=hash(path.join(repo,f));
const map=fs.readFileSync(path.join(root,'diagnostic/native.map'),'utf8');
const names=new Map(fs.readFileSync(path.join(root,'symbols.tsv'),'utf8').trim().split(/\r?\n/).map(l=>{const [id,,name]=l.split('\t');return [+id,name];}));
const mapped=new Set([...map.matchAll(/\bfoster_body_(\d+)\b/g)].map(m=>+m[1]));
assert.deepEqual([...mapped].sort((a,b)=>a-b),[...names.keys()].sort((a,b)=>a-b));
const self={},runs=[];let samples=0;
for(let fork=0;fork<7;fork++){
 const p=read(`diagnostic/profile-${fork}.json`);assert.equal(p.exitCode,0);assert.equal(p.contextFailures,0);
 const rows=p.stdout.split(/\r?\n/).filter(l=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(l));assert.equal(rows.length,20);
 for(const row of rows){const [w,i,,sum]=row.split(',');assert.equal(+sum,+i*({literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789})[w]);}
 samples+=p.samples;runs.push({fork,samples:p.samples,cpuMilliseconds:p.cpuMilliseconds,contextFailures:p.contextFailures});
 for(const [s,n]of Object.entries(p.self))self[s]=(self[s]||0)+n;
}
const patterns={pollHelpers:'^foster_rt_v5_(cancellation_point|schedule)',failurePending:'^foster_rt_v5_failure_pending',contextAcquisition:'^foster_rt_v5_execution_state_v2$',allocator:'mi_|Rtl\\w*Heap|GetProcessHeap|HeapAlloc|HeapFree|___rust_(alloc|dealloc|realloc)|^foster_rt_v5_(alloc|dealloc)$',memoryCopy:'^(memcpy|memmove|memset|strncpy)$',cleanup:'^foster_drop_',unresolved:'^unresolved'};
const groups=Object.fromEntries(Object.entries(patterns).map(([k,p])=>{const re=new RegExp(p),n=Object.entries(self).filter(([s])=>re.test(s)).reduce((a,[,n])=>a+n,0);return [k,{samples:n,percent:100*n/samples}];}));
const top=Object.entries(self).sort((a,b)=>b[1]-a[1]).map(([symbol,n])=>({symbol,name:names.get(+symbol.match(/^foster_body_(\d+)$/)?.[1])||symbol,samples:n,percent:100*n/samples}));
result.profile={samples,runs,patterns,groups,top,mappedBodies:mapped.size,executableSha256:hash(path.join(root,'diagnostic/benchmark.exe')),objectSha256:hash(path.join(root,'diagnostic/profile-program.obj'))};
fs.writeFileSync(path.join(repo,'research/results/taker-failure-scheduling.json'),JSON.stringify(result,null,2)+'\n');
for(const w of ['literal16','integer9','scan256','trimmed_integer']){const get=b=>result.summary.find(r=>r.workload===w&&r.backend===b);console.log(JSON.stringify({workload:w,before:get('foster-native-before'),after:get('foster-native'),java:get('java'),reductionPercent:100*(1-get('foster-native').medianNs/get('foster-native-before').medianNs)}));}
console.log(JSON.stringify({samples,groups,top:top.slice(0,15)},null,2));
