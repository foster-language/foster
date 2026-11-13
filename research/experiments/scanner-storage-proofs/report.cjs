const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-storage-proofs-2026-11-11');
const r=JSON.parse(fs.readFileSync(path.join(base,'results.json')));
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
assert.equal(r.samples.length,1320);
for(const [file,value] of Object.entries(r.sourceHashes))assert.equal(hash(path.resolve(root,file)),value,file);
for(const [file,value] of Object.entries(r.artifacts))assert.equal(hash(path.join(base,file)),value,file);
r.comparison=[];
for(const mode of ['full_text','full_count','prefix_text','reuse_input'])for(const length of r.lengths) {
    const workload=mode+'_'+length,get=backend=>r.summary.find(s=>s.backend===backend&&s.workload===workload).medianNs;
    r.comparison.push({workload,length,beforeNs:get('before'),afterNs:get('after'),javaNs:get('java'),
        timeReduction:1-get('after')/get('before'),afterOverJava:get('after')/get('java')});
}
const log=file=>fs.readFileSync(path.join(root,'target',file),'utf8');
const summary=file=>[...log(file).matchAll(/^test result: ok\.[^\r\n]+/gm)].map(m=>m[0]);
const initialNative=log('scanner-storage-proofs-native-suite.log');
const initialSummary=initialNative.match(/^test result: (?:ok|FAILED)\.[^\r\n]+/m)?.[0];assert(initialSummary);
const counts=initialSummary.match(/(ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored/);assert(counts);
const nativeValidation={initial:initialSummary,passed:+counts[2],ignored:+counts[4]};
if(+counts[3]) {
    const socketRerun=summary('scanner-storage-proofs-socket-rerun.log');
    assert.equal(+counts[3],1);assert(initialNative.includes('os error 10013'));
    assert(initialNative.includes('virtual_threads_share_one_worker_and_suspend_native_stacks ... FAILED'));
    assert.equal(socketRerun.length,1);assert(socketRerun[0].includes('1 passed; 0 failed'));
    assert(log('scanner-storage-proofs-socket-rerun.log').includes('virtual_threads_share_one_worker_and_suspend_native_stacks ... ok'));
    nativeValidation.loopbackSocketRerun=socketRerun[0];nativeValidation.passed++;
    nativeValidation.environmentNote='The sandbox blocked the virtual-thread test loopback connection with Windows socket error 10013. Its exact test passed when rerun with local socket access.';
}
r.validation={native:nativeValidation,documentation:summary('scanner-storage-proofs-documentation.log'),
    preservation:log('scanner-storage-proofs-preservation.log').trim(),checkedBatches:r.samples.length};
r.validation.finalCache=summary('group-storage-proofs-cache.log');
r.validation.finalStorage=summary('group-storage-proofs-focused.log');
r.validation.finalSummaries=summary('group-storage-proofs-summaries.log');
for(const [key,count] of [['finalCache',4],['finalStorage',4],['finalSummaries',3]]) {
    assert.equal(r.validation[key].length,1);assert(r.validation[key][0].includes(count+' passed; 0 failed'));
}
assert.equal(r.validation.documentation.length,1);
assert(r.validation.preservation.includes('VM/native return 42'));
const isolated=summary('group-storage-proofs-failure-isolation.log');
const stress=summary('group-storage-proofs-failure-stress.log');
assert.equal(isolated.length,1);assert(isolated[0].includes('1 passed; 0 failed'));
assert.equal(stress.length,5);assert(stress.every(s=>s.includes('1 passed; 0 failed')));
const remote=JSON.parse(fs.readFileSync(path.join(base,'remote-cleanup/results.json')));
assert.equal(remote.runs.length,200);assert(remote.runs.every(r=>r.status===0&&r.stdout==='live caller'));
r.validation.remoteCleanup={
    intermediateObservation:'An earlier implementation had one access violation in remote/arithmetic with optimize=false during the full suite. The root cause was not established.',
    isolated,stress,normalRuntimeRuns:Object.fromEntries(['before','after'].map(v=>[v,remote.runs.filter(r=>r.variant===v).length])),
    interpretation:'The final bounded implementation did not reproduce the access violation. The normal-runtime baseline comparison supplements the allocation-instrumented tests; this is not a claimed diagnosis of the earlier failure.'
};
r.codeVerification=JSON.parse(fs.readFileSync(path.join(base,'code-evidence.json')));
r.allocationCensus=JSON.parse(fs.readFileSync(path.join(base,'census.json')));
for(const entry of [...r.codeVerification.evidence,...r.allocationCensus.results])assert.equal(entry.objectSha256,hash(path.join(base,entry.variant,'program.obj')));
r.implementation=[
    'The five transitive effects distinguish memory-only reclamation from observable cleanup. Destruction alone no longer invalidates a clear failure fact; failure, reentry and scheduling still do.',
    'A verified call-lifetime primitive borrow can retain its scalar value across reclamation-only calls. Arbitrary references retain destruction barriers. Reference counts, frees, destructor order and cleanup remain explicit and unchanged.',
    'A separate pre-rewrite call-graph analysis computes fixed byte writes relative to parameters. Actual-argument substitution, constant pointer offsets, unanimous forwarded addresses and recursion retain provenance. Unknown calls, mixed origins and pointer-loaded write targets remain conservative.',
    'Mutating calls without destruction, reentry or scheduling preserve only cached slots proven disjoint from every substituted write. Different parameters or group names never imply disjointness. Each footprint is bounded to 64 ranges and each origin query to 128 visits; overflow and exhaustion fall back to unknown.',
    'Regressions cover precise and overlapping ranges, same-argument aliases, mixed phi origins, callbacks, loaded pointers, in-bounds and rejected out-of-bounds frame writes, recursive effects, widening and integer overflow. VM/native success and failure cleanup agree with balanced allocation ledgers.'
];
r.limitations=['Single Windows AMD64 host, Java 21, three rotating process forks per backend with five checked batches. ASCII timings only; Unicode preservation is checked separately.',
    'Register allocation can still spill SSA values. Unsupported addresses, indirect callbacks and observable destruction retain conservative barriers. No collection or deferred destruction is introduced.',
    'Allocation census timings are diagnostic and excluded from normal timing results.'];
r.baseline='The after compiler from research/results/scanner-poll-registers-2026-11-11.json, frozen before this change.';
const summaryRows=fs.readFileSync(path.join(base,'after/function-summaries.tsv'),'utf8').trim().split(/\r?\n/).slice(1).map(line=>{
    const [id,...flags]=line.split('\t');assert.equal(flags.length,5);assert(flags.every(v=>v==='true'||v==='false'));
    return {id:+id,flags:flags.map(v=>v==='true')};
});
assert(summaryRows.length>0&&summaryRows.some(r=>r.flags.every(v=>!v))&&summaryRows.some(r=>r.flags.every(Boolean)));
r.functionSummaries={sha256:hash(path.join(base,'after/function-summaries.tsv')),total:summaryRows.length,
    pure:summaryRows.filter(r=>r.flags.every(v=>!v)).length,unknownOrAllEffects:summaryRows.filter(r=>r.flags.every(Boolean)).length,
    may:Object.fromEntries(['mutation','destruction','reentry','failure','scheduling'].map((name,i)=>[name,summaryRows.filter(r=>r.flags[i]).length]))};
r.functionSummaries.memoryOnlyReclamation=summaryRows.filter(r=>r.flags[1]&&!r.flags[0]&&!r.flags[2]&&!r.flags[3]&&!r.flags[4]).length;
r.remainingScannerBarrier='The callable destructor dispatches through an opaque environment release. Its effects remain unknown, so the last hot scan-index reload is retained.';
r.generatedFosterObjectUnchanged=r.artifacts['before/program.obj']===r.artifacts['after/program.obj'];
r.performanceInterpretation=r.generatedFosterObjectUnchanged
    ? 'The generated Foster object is byte-for-byte identical; timing differences cannot demonstrate an optimizer speedup.'
    : 'Generated Foster code changed; paired timing medians and allocation census must be considered with the single-host limitations.';
r.reproduction=[
    "Requires the previous experiment's frozen compiler/analyzer under target/research/scanner-poll-registers-2026-11-11; copy its after-compiler.exe to target/research/scanner-storage-proofs-2026-11-11/before-compiler.exe.",
    "PowerShell: $env:CARGO_TARGET_DIR=\"$PWD/target/bulk-copy-validation\"; $env:FOSTER_NATIVE_CACHE_DIR=\"$PWD/target/native-runtime-cache\"",
    "cargo test -p foster-compiler-native --lib -- --test-threads=4 *> target/scanner-storage-proofs-native-suite.log",
    "cargo test --test agent_documentation *> target/scanner-storage-proofs-documentation.log",
    "cargo test -p foster-compiler-native --lib reference_cache -- --test-threads=1 *> target/group-storage-proofs-cache.log",
    "cargo test -p foster-compiler-native --lib function_summaries -- --test-threads=1 *> target/group-storage-proofs-summaries.log",
    "cargo test -p foster-compiler-native --lib storage_effects -- --test-threads=1 *> target/group-storage-proofs-focused.log",
    "cargo test -p foster-compiler-native --lib failures_release_native_frames_and_transferred_arguments -- --test-threads=1 *> target/group-storage-proofs-failure-isolation.log",
    "Set-Content target/group-storage-proofs-failure-stress.log \"\"; 1..5 | ForEach-Object { & target/bulk-copy-validation/debug/deps/foster_compiler_native-c919b462cb7895f9.exe native::runtime::tests::failures_release_native_frames_and_transferred_arguments --exact --test-threads=1 *>> target/group-storage-proofs-failure-stress.log; if ($LASTEXITCODE -ne 0) { throw \"cleanup stress failed\" } }",
    "node research/experiments/scanner-storage-proofs/benchmark.cjs build",
    "node research/experiments/scanner-storage-proofs/verify.cjs",
    "node research/experiments/scanner-storage-proofs/preservation.cjs *> target/scanner-storage-proofs-preservation.log",
    "node research/experiments/scanner-storage-proofs/remote_cleanup.cjs *> target/group-storage-proofs-remote-baseline.log",
    "After all compilation, tests and other work finish: node research/experiments/scanner-storage-proofs/benchmark.cjs measure",
    "node research/experiments/scanner-storage-proofs/census.cjs",
    "node research/experiments/scanner-storage-proofs/report.cjs"
];
fs.writeFileSync(path.join(root,'research/results/scanner-storage-proofs-2026-11-11.json'),JSON.stringify(r,null,2)+'\n');
console.log(JSON.stringify(r.comparison.filter(c=>c.workload.startsWith('full_text_')),null,2));
