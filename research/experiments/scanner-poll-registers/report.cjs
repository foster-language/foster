const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-poll-registers-2026-11-11');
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
const initialNative=log('scanner-poll-registers-native-suite.log');
const initialSummary=initialNative.match(/^test result: (?:ok|FAILED)\.[^\r\n]+/m)?.[0];assert(initialSummary);
const counts=initialSummary.match(/(ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored/);assert(counts);
const nativeValidation={initial:initialSummary,passed:+counts[2],ignored:+counts[4]};
if(+counts[3]) {
    const socketRerun=summary('scanner-poll-registers-socket-rerun.log');
    assert.equal(+counts[3],1);assert(initialNative.includes('os error 10013'));
    assert(initialNative.includes('virtual_threads_share_one_worker_and_suspend_native_stacks ... FAILED'));
    assert.equal(socketRerun.length,1);assert(socketRerun[0].includes('1 passed; 0 failed'));
    assert(log('scanner-poll-registers-socket-rerun.log').includes('virtual_threads_share_one_worker_and_suspend_native_stacks ... ok'));
    nativeValidation.loopbackSocketRerun=socketRerun[0];nativeValidation.passed++;
    nativeValidation.environmentNote='The sandbox blocked the virtual-thread test loopback connection with Windows socket error 10013. Its exact test passed when rerun with local socket access.';
}
r.validation={native:nativeValidation,documentation:summary('scanner-poll-registers-documentation.log'),
    preservation:log('scanner-poll-registers-preservation.log').trim(),checkedBatches:r.samples.length};
r.validation.finalCache=summary('scanner-poll-registers-proof-tests.log');
r.validation.finalRuntime=summary('scanner-poll-registers-proof-runtime.log');
for(const [key,count] of [['finalCache',4],['finalRuntime',1]]) {
    assert.equal(r.validation[key].length,1);assert(r.validation[key][0].includes(count+' passed; 0 failed'));
}
assert.equal(r.validation.documentation.length,1);
assert(r.validation.preservation.includes('VM/native return 42'));
r.codeVerification=JSON.parse(fs.readFileSync(path.join(base,'code-evidence.json')));
r.allocationCensus=JSON.parse(fs.readFileSync(path.join(base,'census.json')));
for(const entry of [...r.codeVerification.evidence,...r.allocationCensus.results])assert.equal(entry.objectSha256,hash(path.join(base,entry.variant,'program.obj')));
r.implementation=[
    'Shared-context polls separate a clear fast edge, successful resumed edge and failure cleanup. Every original store stays in place, publishing state before reentry. Failure edges never gain reads.',
    'Bounded SSA promotion carries scalar reference and local-home values across loops and joins. Verified primitive borrows and initialized scalar frame homes keep valid storage for the call and can reload after any successful resumed poll, including consecutive polls. Other references use mandatory nontrapping reads in the join prefix. Fast edges carry existing SSA values.',
    'Writes, calls, trapping operations and control transfers end the repair prefix. Arbitrary joins only merge values already available on every incoming edge. All operands must dominate their edges; uncertain cases retain reloads. Promotion is bounded to 128 merges and 32 construction rounds per function.',
    'Explicit local stack addresses are canonicalized at entry without reading memory. Scheduling calls reload frame homes on the successful edge to shorten register lifetimes across the runtime call. A whole-function use audit preserves private homes across other calls only when all addresses of that slot, including nonzero-offset addresses, are used solely as load/store addresses. Passing, storing, forwarding or computing from an address conservatively escapes the whole slot. Incoming primitive-borrow validity comes from logical ownership and the exact reference layout, never arbitrary pointer shape.',
    'Logical ownership and poll IR is identical. Unit regressions verify loop-carried index/count SSA, unchanged stores, successful-edge-only repair, generic-join rejection and intervening-call barriers. Native execution compares the full callback-visible publication trace, callback index mutation and cancellation/destructor cleanup with promotion disabled and enabled in both optimization modes, with balanced allocation ledgers.'
];
r.limitations=['Single Windows AMD64 host, Java 21, three rotating process forks per backend with five checked batches. ASCII throughput only; Unicode preservation is checked separately.',
    'Wrapper dispatch adds a call before the selected loop body. Version count and body-size limits bound code growth; unsupported predicates/bindings retain generic dispatch.',
    'Raw ASCII kernels are diagnostics, not replacements for Unicode scalar semantics. Allocation census timings are excluded from normal timings.'];
r.limitations.push('Only explicit scalar references and word-sized local homes are promoted. Existing writes are retained; publication is not deferred. Only call-lifetime-valid primitive borrows and initialized scalar frame homes get eager successful-edge repair; other references retain mandatory-read restrictions. Promotion remains bounded.');
r.limitations.push('SSA promotion permits register allocation but does not eliminate all scanner spills. Potential destructor/reentry joins remain barriers; the remaining scan-index reload and register-pressure spills need separate work.');
r.baseline='The after compiler from research/results/scanner-function-summaries-2026-11-11.json, frozen before this change.';
const summaryRows=fs.readFileSync(path.join(base,'after/function-summaries.tsv'),'utf8').trim().split(/\r?\n/).slice(1).map(line=>{
    const [id,...flags]=line.split('\t');assert.equal(flags.length,5);assert(flags.every(v=>v==='true'||v==='false'));
    return {id:+id,flags:flags.map(v=>v==='true')};
});
assert(summaryRows.length>0&&summaryRows.some(r=>r.flags.every(v=>!v))&&summaryRows.some(r=>r.flags.every(Boolean)));
r.functionSummaries={sha256:hash(path.join(base,'after/function-summaries.tsv')),total:summaryRows.length,
    pure:summaryRows.filter(r=>r.flags.every(v=>!v)).length,unknownOrAllEffects:summaryRows.filter(r=>r.flags.every(Boolean)).length,
    may:Object.fromEntries(['mutation','destruction','reentry','failure','scheduling'].map((name,i)=>[name,summaryRows.filter(r=>r.flags[i]).length]))};
r.generatedFosterObjectUnchanged=r.artifacts['before/program.obj']===r.artifacts['after/program.obj'];
r.performanceInterpretation=r.generatedFosterObjectUnchanged
    ? 'The generated Foster object is byte-for-byte identical; timing differences cannot demonstrate an optimizer speedup.'
    : 'Generated Foster code changed; paired timing medians and allocation census must be considered with the single-host limitations.';
r.reproduction=['PowerShell: $env:CARGO_TARGET_DIR="$PWD/target/bulk-copy-validation"; $env:FOSTER_NATIVE_CACHE_DIR="$PWD/target/native-runtime-cache"',
    'cargo test -p foster-compiler-native --lib -- --test-threads=4','cargo test --test agent_documentation',
    'node research/experiments/scanner-poll-registers/preservation.cjs','node research/experiments/scanner-poll-registers/benchmark.cjs build',
    'node research/experiments/scanner-poll-registers/verify.cjs','node research/experiments/scanner-poll-registers/benchmark.cjs measure',
    'node research/experiments/scanner-poll-registers/census.cjs','node research/experiments/scanner-poll-registers/report.cjs'];
fs.writeFileSync(path.join(root,'research/results/scanner-poll-registers-2026-11-11.json'),JSON.stringify(r,null,2)+'\n');
console.log(JSON.stringify(r.comparison.filter(c=>c.workload.startsWith('full_text_')),null,2));
