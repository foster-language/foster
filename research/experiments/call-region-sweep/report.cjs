const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/call-region-sweep-2026-11-12');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const read=f=>JSON.parse(fs.readFileSync(path.join(base,f)));
const r=read('results.json');assert.equal(r.samples.length,3080);assert.equal(r.forks,7);
for(const [f,h] of Object.entries(r.sourceHashes))assert.equal(hash(path.resolve(root,f)),h,f);
for(const [f,h] of Object.entries(r.artifacts))assert.equal(hash(path.join(base,f)),h,f);
assert.equal(r.compilerHashes.before,r.compilerHashes.after);
r.codeVerification=read('code-evidence.json');r.allocationCensus=read('census.json');
for(const e of [...r.codeVerification.variants,...r.allocationCensus.results])
    assert.equal(e.objectSha256,hash(path.join(base,e.variant,'program.obj')));
r.comparison=[];
for(const mode of ['full_text','full_count','prefix_text','reuse_input'])for(const length of r.lengths) {
    const workload=mode+'_'+length,get=b=>r.summary.find(x=>x.backend===b&&x.workload===workload);
    const before=get('before'),after=get('after'),java=get('java');
    r.comparison.push({workload,length,regionsDisabledNs:before.medianNs,regionsEnabledNs:after.medianNs,javaNs:java.medianNs,
        timeReduction:1-after.medianNs/before.medianNs,enabledOverJava:after.medianNs/java.medianNs,
        disabledRangeNs:[Math.min(...before.forkMedians),Math.max(...before.forkMedians)],
        enabledRangeNs:[Math.min(...after.forkMedians),Math.max(...after.forkMedians)],
        enabledFasterForks:after.forkMedians.filter((x,i)=>x<before.forkMedians[i]).length,
        perForkTimeReduction:after.forkMedians.map((x,i)=>1-x/before.forkMedians[i])});
}
const log=f=>fs.readFileSync(path.join(root,'target',f),'utf8').trim();
const regression=log('call-region-sweep-regressions.log');assert(regression.includes('3 passed; 0 failed'));
const preservation=log('call-region-sweep-preservation.log'),controlPreservation=log('call-region-sweep-control-preservation.log');
assert(preservation.includes('VM/native return 42'));assert(controlPreservation.includes('agree with VM'));
r.validation={callRegionRegressions:regression,preservation,controlPreservation,checkedTimingBatches:r.samples.length,
    builder:fs.readFileSync(path.join(base,'ablation-build.log'),'utf8').trim(),
    formatting:'rustfmt --check passed for the modified test-only builder; benchmark Foster fmt/check passed; git diff --check passed.'};
r.methodology={
    comparison:'One optimized prepared NativeProgram is lowered twice. The existing test-only without_call_regions switch disables only regional analysis/ABIs/allocation. Enabled output exactly matches normal latest CLI output.',
    backendNames:{before:'Foster, call regions disabled',after:'Foster, call regions enabled',java:'Java 21, ordinary JIT optimization'},
    sameRuntimeAndEntry:true,wrapperScalarReplacement:'Remains reverted. No production compiler code changed; only the manual test builder was added to managed_result_census.rs.',
    timing:'Seven sequential fresh process forks per backend, five checked calibrated batches per workload. Three backend orders rotate between forks. Medians of fork medians; all builds, tests and samplers stopped during timings.',
    input:'Existing identical ASCII length sweep at 1, 16, 256 and 4096 bytes; Unicode and failure/callback/frame semantics checked separately.',
    census:'Separate counted-runtime executions of the exact benchmark objects after normal timings. Allocation ledgers must balance; copying/reference-helper counts must agree. Instrumented timings excluded.',
    isolation:'Regional callable dispatch, duplicated regional bodies, allocation placement and associated code-layout changes are part of this switch. This is not an allocator-only comparison.'
};
r.priorCompilerReport='research/results/compiler-architecture-2026-11-11.json';
const prior=JSON.parse(fs.readFileSync(path.join(root,r.priorCompilerReport)));
assert.equal(r.compilerHashes.after,prior.compilerHashes.after);
r.productionCompilerUnchanged=true;
r.interpretation={
    conclusion:'Call regions give modest short/medium full-parse, count and prefix scanning benefits. Long scans are effectively unchanged. Reusing an existing Input is slightly slower, by about 0.5–1.3% through length 256; this is not a uniform or major per-character loop optimization.',
    completeForksReported:true,excludedTimingRuns:0,
    variability:'The first disabled process has unusually high full_text medians at lengths 1 and 256. It remains included in all seven-fork summaries and raw samples. The other six disabled full_text_256 medians are closely grouped; every paired enabled fork is faster at that length. The 4096-byte ranges overlap.',
    recommendation:'Keep call regions for allocation reduction and modest fixed-cost savings. Larger arenas alone are not supported as the next route to a large scanning speedup. The reverted wrapper scalar replacement stays out.'
};
r.limitations=['One Windows AMD64 machine and Java 21; seven process forks do not establish general application performance or a formal confidence interval.',
    'Fixed successful ASCII inputs and a custom harness, not JMH. Compilation, startup, parser construction and output are outside reported timing loops; checksums are validated.',
    'Regional lowering changes generated code and placement; observed timing differences include those effects. Static site counts alone do not establish dynamic cost.',
    'Historical timings from earlier source/compiler versions are not a controlled estimate of this ablation. Compare the freshly measured off/on columns.'];
r.reproduction=[
    'Set CARGO_TARGET_DIR=target/bulk-copy-validation and FOSTER_NATIVE_CACHE_DIR=target/native-runtime-cache.',
    'cargo test -p foster-compiler-native --lib call_regions --no-run',
    'Run the native test executable with call_regions --test-threads=1 > target/call-region-sweep-regressions.log',
    'node research/experiments/call-region-sweep/benchmark.cjs build',
    'node research/experiments/call-region-sweep/preservation.cjs > target/call-region-sweep-preservation.log',
    'node research/experiments/call-region-sweep/control-preservation.cjs > target/call-region-sweep-control-preservation.log',
    'node research/experiments/call-region-sweep/evidence.cjs',
    'With builds/tests stopped: node research/experiments/call-region-sweep/benchmark.cjs measure',
    'node research/experiments/call-region-sweep/census.cjs',
    'node research/experiments/call-region-sweep/report.cjs'
];
const output=path.join(root,'research/results/call-region-sweep-2026-11-12.json');
fs.writeFileSync(output,JSON.stringify(r,null,2)+'\n');
console.log(JSON.stringify(r.comparison.filter(x=>x.workload.startsWith('full_text_')),null,2));
