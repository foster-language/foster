const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-effect-barriers-2026-11-11');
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
const initialNative=log('scanner-effect-barriers-native-suite.log');
const initialSummary=initialNative.match(/^test result: (?:ok|FAILED)\.[^\r\n]+/m)?.[0];assert(initialSummary);
const counts=initialSummary.match(/(ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored/);assert(counts);
const nativeValidation={initial:initialSummary,passed:+counts[2],ignored:+counts[4]};
if(+counts[3]) {
    const socketRerun=summary('scanner-effect-barriers-socket-rerun.log');
    assert.equal(+counts[3],1);assert(initialNative.includes('os error 10013'));
    assert(initialNative.includes('virtual_threads_share_one_worker_and_suspend_native_stacks ... FAILED'));
    assert.equal(socketRerun.length,1);assert(socketRerun[0].includes('1 passed; 0 failed'));
    assert(log('scanner-effect-barriers-socket-rerun.log').includes('virtual_threads_share_one_worker_and_suspend_native_stacks ... ok'));
    nativeValidation.loopbackSocketRerun=socketRerun[0];nativeValidation.passed++;
    nativeValidation.environmentNote='The sandbox blocked the virtual-thread test loopback connection with Windows socket error 10013. Its exact test passed when rerun with local socket access.';
}
r.validation={native:nativeValidation,documentation:summary('scanner-effect-barriers-documentation.log'),
    preservation:log('scanner-effect-barriers-preservation.log').trim(),checkedBatches:r.samples.length};
assert.equal(r.validation.documentation.length,1);
assert(r.validation.preservation.includes('VM/native return 42'));
r.codeVerification=JSON.parse(fs.readFileSync(path.join(base,'code-evidence.json')));
r.allocationCensus=JSON.parse(fs.readFileSync(path.join(base,'census.json')));
for(const entry of [...r.codeVerification.evidence,...r.allocationCensus.results])assert.equal(entry.objectSha256,hash(path.join(base,entry.variant,'program.obj')));
r.implementation=[
    'Native lowering records instruction-specific closed-ABI effects for private reference-count updates, versioned execution-state/failure observations, and verified value/home writes. All unclassified operations retain conservative barriers.',
    'Reference SSA caching preserves values across private counter operations and observations. Value writes preserve a cached slot only with a common SSA base and nonoverlapping byte intervals. Different pointer parameters are always potentially aliasing.',
    'Execution-local failure facts survive these classified operations, which cannot set failure state. Unknown calls, destructor calls, scheduling, reentry and unclassified writes/synchronization invalidate facts.',
    'Original logical native IR, ownership actions and poll placement are identical. Counter atomics and their ordering, actual writes, observable calls, destructor timing and cleanup destinations are unchanged. Physically unreachable failure cleanup branches can disappear.',
    'Unit regressions cover partial overlap, potentially aliasing pointers, unknown calls, final-release destructor barriers and synchronization. End-to-end VM/native tests cover overlapping arguments, callback mutation, destructor order, failure propagation and balanced allocation ledgers in both optimization modes.'
];
r.limitations=['Single Windows AMD64 host, Java 21, three rotating process forks per backend with five checked batches. ASCII throughput only; Unicode preservation is checked separately.',
    'Wrapper dispatch adds a call before the selected loop body. Version count and body-size limits bound code growth; unsupported predicates/bindings retain generic dispatch.',
    'Raw ASCII kernels are diagnostics, not replacements for Unicode scalar semantics. Allocation census timings are excluded from normal timings.'];
r.limitations.push('This version uses explicit closed-ABI facts, not interprocedural source-effect summaries. Poll slow-path reentry and uncertain CFG joins still require reloads.');
r.baseline='The after compiler from research/results/scanner-completion-2026-11-11.json, frozen before this change.';
r.reproduction=['PowerShell: $env:CARGO_TARGET_DIR="$PWD/target/bulk-copy-validation"; $env:FOSTER_NATIVE_CACHE_DIR="$PWD/target/native-runtime-cache"',
    'cargo test -p foster-compiler-native --lib -- --test-threads=4','cargo test --test agent_documentation',
    'node research/experiments/scanner-effect-barriers/preservation.cjs','node research/experiments/scanner-effect-barriers/benchmark.cjs build',
    'node research/experiments/scanner-effect-barriers/verify.cjs','node research/experiments/scanner-effect-barriers/benchmark.cjs measure',
    'node research/experiments/scanner-effect-barriers/census.cjs','node research/experiments/scanner-effect-barriers/report.cjs'];
fs.writeFileSync(path.join(root,'research/results/scanner-effect-barriers-2026-11-11.json'),JSON.stringify(r,null,2)+'\n');
console.log(JSON.stringify(r.comparison.filter(c=>c.workload.startsWith('full_text_')),null,2));
