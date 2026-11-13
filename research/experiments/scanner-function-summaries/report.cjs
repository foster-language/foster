const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-function-summaries-2026-11-11');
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
const initialNative=log('scanner-function-summaries-native-suite.log');
const initialSummary=initialNative.match(/^test result: (?:ok|FAILED)\.[^\r\n]+/m)?.[0];assert(initialSummary);
const counts=initialSummary.match(/(ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored/);assert(counts);
const nativeValidation={initial:initialSummary,passed:+counts[2],ignored:+counts[4]};
if(+counts[3]) {
    const socketRerun=summary('scanner-function-summaries-socket-rerun.log');
    assert.equal(+counts[3],1);assert(initialNative.includes('os error 10013'));
    assert(initialNative.includes('virtual_threads_share_one_worker_and_suspend_native_stacks ... FAILED'));
    assert.equal(socketRerun.length,1);assert(socketRerun[0].includes('1 passed; 0 failed'));
    assert(log('scanner-function-summaries-socket-rerun.log').includes('virtual_threads_share_one_worker_and_suspend_native_stacks ... ok'));
    nativeValidation.loopbackSocketRerun=socketRerun[0];nativeValidation.passed++;
    nativeValidation.environmentNote='The sandbox blocked the virtual-thread test loopback connection with Windows socket error 10013. Its exact test passed when rerun with local socket access.';
}
r.validation={native:nativeValidation,documentation:summary('scanner-function-summaries-documentation.log'),
    preservation:log('scanner-function-summaries-preservation.log').trim(),checkedBatches:r.samples.length};
// The graph regression was extended with a real lowered pure-call-chain check
// after the full run; its focused rerun covers that test-only addition.
r.validation.summaryPipelineRegression=summary('scanner-function-summaries-pipeline.log');
assert.equal(r.validation.summaryPipelineRegression.length,1);
assert(r.validation.summaryPipelineRegression[0].includes('1 passed; 0 failed'));
assert.equal(r.validation.documentation.length,1);
assert(r.validation.preservation.includes('VM/native return 42'));
r.codeVerification=JSON.parse(fs.readFileSync(path.join(base,'code-evidence.json')));
r.allocationCensus=JSON.parse(fs.readFileSync(path.join(base,'census.json')));
for(const entry of [...r.codeVerification.evidence,...r.allocationCensus.results])assert.equal(entry.objectSha256,hash(path.join(base,entry.variant,'program.obj')));
r.implementation=[
    'Completed physical native bodies receive five independent transitive may-effects: mutation, destruction, reentry, failure and scheduling. Effects include generated release/destructor helpers and implicit cleanup. A monotone reverse-call-graph worklist reaches a fixed point through recursion and diamonds.',
    'Missing bodies, unresolved indirect calls, unknown imports and unclassified synchronization carry all effects. Only reviewed versioned runtime primitives have narrower summaries. Private counter updates do not imply program mutation or user destruction.',
    'Exact direct-call summaries feed reference caching and execution-local failure-check elimination after all bodies exist. Mutation/destruction/reentry/scheduling invalidate mutable reference facts; failure/destruction/reentry/scheduling invalidate known-clear failure facts.',
    'Original logical ownership and poll IR is identical. Actual calls, stores, counter atomics, polling and cleanup retain their observable semantics. Summaries describe possibilities and do not predict runtime last-owner counts. Pre-rewrite summaries are never refined using their own authorized removals.',
    'New regressions cover each independent effect through recursive cycles, diamonds and missing targets; physical destructor and unresolved-callback summaries; summary-specific cache/failure invalidation; and VM/native multi-level mutation, recursion, callback aliasing and nested failure cleanup with balanced ledgers in both optimization modes.'
];
r.limitations=['Single Windows AMD64 host, Java 21, three rotating process forks per backend with five checked batches. ASCII throughput only; Unicode preservation is checked separately.',
    'Wrapper dispatch adds a call before the selected loop body. Version count and body-size limits bound code growth; unsupported predicates/bindings retain generic dispatch.',
    'Raw ASCII kernels are diagnostics, not replacements for Unicode scalar semantics. Allocation census timings are excluded from normal timings.'];
r.limitations.push('May-effects are conservative and context-independent. Local writes and cold cleanup paths can overapproximate effects; source read contracts alone do not imply purity. Existing scheduling points and unresolved callbacks remain reentry barriers.');
r.baseline='The after compiler from research/results/scanner-effect-barriers-2026-11-11.json, frozen before this change.';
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
    ? 'The generated Foster object is byte-for-byte identical. Timing differences do not demonstrate an optimizer speedup for this workload. Conservative scheduling, reentry and cleanup effects still prevent new cross-call caching opportunities.'
    : 'Generated Foster code changed; paired timing medians and allocation census must be considered with the single-host limitations.';
r.reproduction=['PowerShell: $env:CARGO_TARGET_DIR="$PWD/target/bulk-copy-validation"; $env:FOSTER_NATIVE_CACHE_DIR="$PWD/target/native-runtime-cache"',
    'cargo test -p foster-compiler-native --lib -- --test-threads=4','cargo test --test agent_documentation',
    'node research/experiments/scanner-function-summaries/preservation.cjs','node research/experiments/scanner-function-summaries/benchmark.cjs build',
    'node research/experiments/scanner-function-summaries/verify.cjs','node research/experiments/scanner-function-summaries/benchmark.cjs measure',
    'node research/experiments/scanner-function-summaries/census.cjs','node research/experiments/scanner-function-summaries/report.cjs'];
fs.writeFileSync(path.join(root,'research/results/scanner-function-summaries-2026-11-11.json'),JSON.stringify(r,null,2)+'\n');
console.log(JSON.stringify(r.comparison.filter(c=>c.workload.startsWith('full_text_')),null,2));
