const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/callable-cleanup-2026-11-12');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const read=f=>JSON.parse(fs.readFileSync(path.join(base,f)));
const r=read('results.json');assert.equal(r.samples.length,3080);assert.equal(r.forks,7);
for(const [f,h] of Object.entries(r.sourceHashes))assert.equal(hash(path.resolve(root,f)),h,f);
for(const [f,h] of Object.entries(r.artifacts))assert.equal(hash(path.join(base,f)),h,f);
for(const [v,h] of Object.entries(r.compilerHashes))assert.equal(hash(path.join(base,v+'-compiler.exe')),h,v);
r.baseline='Frozen latest compiler before callable-cleanup provenance, including physical CFG pruning, polling fixes and call regions; managed-wrapper scalar replacement remains reverted. Both compilers consume the same application/library source.';
r.comparison=[];
for(const mode of ['full_text','full_count','prefix_text','reuse_input'])for(const length of r.lengths) {
    const workload=mode+'_'+length,get=b=>r.summary.find(x=>x.backend===b&&x.workload===workload);
    const before=get('before'),after=get('after'),java=get('java');
    r.comparison.push({workload,length,beforeNs:before.medianNs,afterNs:after.medianNs,javaNs:java.medianNs,
        timeReduction:1-after.medianNs/before.medianNs,afterOverJava:after.medianNs/java.medianNs,
        beforeRangeNs:[Math.min(...before.forkMedians),Math.max(...before.forkMedians)],
        afterRangeNs:[Math.min(...after.forkMedians),Math.max(...after.forkMedians)],
        afterFasterForks:after.forkMedians.filter((x,i)=>x<before.forkMedians[i]).length});
}
const log=f=>fs.readFileSync(path.join(root,'target',f),'utf8').trim();
const summaries=f=>[...log(f).matchAll(/^test result: ok\.[^\r\n]+/gm)].map(m=>m[0]);
const native=summaries('callable-cleanup-native.log'),documentation=summaries('callable-cleanup-documentation.log'),focused=summaries('callable-cleanup-focused.log');
assert.equal(native.length,1);assert(/\d+ passed; 0 failed; 4 ignored/.test(native[0]));
assert.equal(documentation.length,1);assert(documentation[0].includes('2 passed; 0 failed'));
assert.equal(focused.length,1);assert(focused[0].includes('3 passed; 0 failed'));
const preservation=log('callable-cleanup-preservation.log');assert(preservation.includes('VM/native return 42'));
r.validation={native,documentation,focused,preservation,checkedTimingBatches:r.samples.length};
r.codeVerification=read('code-evidence.json');r.allocationCensus=read('census.json');
for(const e of [...r.codeVerification.evidence,...r.allocationCensus.results])assert.equal(e.objectSha256,hash(path.join(base,e.variant,'program.obj')));

r.completed=new Date().toISOString();
r.generatedFosterObjectUnchanged=r.artifacts['before/program.obj']===r.artifacts['after/program.obj'];
r.implementation={proof:'Both wrapper construction paths record immutable release-slot targets. Live constructors supply per-layout target unions. A closed native ABI excludes untracked callable producers; typed imports exposing callable-containing values disable the module proof. Missing evidence, invocation dispatch, opaque release and observable capture cleanup remain conservative.',semantics:'No runtime release call, reference count, ownership plan, aliasing rule, or logical cancellation poll is removed or deferred. The managed-wrapper scalar replacement remains reverted.'};
r.performanceInterpretation='Fresh rotating process forks on one Windows host, same application/library source for both Foster compilers. Compare medians and process ranges; code size and summary precision alone do not establish a speedup.';
r.analysisOutcome={summariesChanged:r.codeVerification.summaries.changed,selectedScannerInstructionReduction:r.codeVerification.evidence[0].versions[1].machineInstructions-r.codeVerification.evidence[1].versions[1].machineInstructions};
const frames=r.codeVerification.evidence.flatMap(e=>e.versions.filter(v=>!v.name.endsWith('_generic')).map(v=>{
    const lines=fs.readFileSync(path.join(base,e.variant,v.name+'.asm'),'utf8').split(/\r?\n/);
    const instructions=lines.flatMap(line=>{const m=line.match(/^\s*([0-9a-f]+):\s+(?:(?:[0-9a-f]{2})\s+)+\t(.+)$/);return m?[{address:parseInt(m[1],16),text:m[2]}]:[];});
    const backedge=instructions.find(i=>{const m=i.text.match(/^jmp\s+0x([0-9a-f]+)/);return m&&parseInt(m[1],16)<i.address;});assert(backedge);
    const head=parseInt(backedge.text.match(/^jmp\s+0x([0-9a-f]+)/)[1],16),start=instructions.findIndex(i=>i.address===head);assert(start>=0);
    const firstByte=instructions.findIndex((i,n)=>n>=start&&/^movzbq\s+\(/.test(i.text));assert(firstByte>start);
    const prefix=instructions.slice(start,firstByte+1);
    return {variant:e.variant,name:v.name,frameBytes:+lines.join('\n').match(/subq\s+\$(\d+), %rsp/)[1],fastPrefixStackReloads:prefix.filter(i=>/\d+\(%rsp\),/.test(i.text)).length,fastPrefix:prefix.map(i=>i.text)};
}));
r.codeVerification.registerAllocation={selectedVersions:frames,scope:'First loop backedge and fallthrough prefix through its first byte load, before relocation; poll flags clear and index in bounds. Frame size and stack reloads are observed static differences. Increased live ranges/register pressure are a possible explanation, not an isolated causal experiment.'};
r.analysisOutcome.fullText256=r.comparison.find(x=>x.workload==='full_text_256');
r.analysisOutcome.runtimeConclusion='Analysis precision improves, but this experiment regresses scanning: median full-text time increases 6.3% at length 256 and 15.3% at 4096, with the new compiler slower in every matched fork at both lengths. Lengths 1 and 16 are nearly unchanged. This is not a demonstrated runtime improvement.';
r.analysisOutcome.observedCodeDifference='Both selected loop versions shrink by 31 machine instructions, but their frames grow from 160 to 176 bytes and the fast loop prefix through its first byte load grows from two to five stack reloads. Extra index spills accompany the regression. Register-pressure/cache-promotion profitability is a plausible next investigation; the cause has not been isolated from code-layout effects.';
r.limitations=['One Windows AMD64 host, Java 21, seven rotating process forks per backend, five calibrated checked batches per workload. Every checked batch is retained. ASCII performance inputs; Unicode and aliasing behavior validated separately.','Closed-module release provenance is conservative: any typed import that could introduce or replace callable storage disables the proof, and opaque release remains unknown. No general points-to or source-group disjointness assumption.','No managed-wrapper scalar replacement, deferred destruction or aliasing relaxation. Allocation instrumentation runs separately after normal timings.','Static instruction totals include cold paths and do not identify the per-character cost. Timing differences can include code placement and host noise.'];
r.reproduction=['Freeze current compiler and matching native_analysis driver before modifying the compiler.','Set CARGO_TARGET_DIR=target/bulk-copy-validation and FOSTER_NATIVE_CACHE_DIR=target/native-runtime-cache.','cargo test -p foster-compiler-native --lib callable_cleanup -- --test-threads=1','cargo test -p foster-compiler-native --lib -- --test-threads=4','cargo test --test agent_documentation','node research/experiments/callable-cleanup/benchmark.cjs build','node research/experiments/callable-cleanup/verify.cjs','node research/experiments/callable-cleanup/preservation.cjs','After all builds/tests stop: node research/experiments/callable-cleanup/benchmark.cjs measure','node research/experiments/callable-cleanup/census.cjs','node research/experiments/callable-cleanup/report.cjs'];
const report={completed:r.completed,comparison:r.comparison,analysisOutcome:r.analysisOutcome,validation:r.validation,implementation:r.implementation,...r};
fs.writeFileSync(path.join(root,'research/results/callable-cleanup-2026-11-12.json'),JSON.stringify(report,null,2)+'\n');
console.log(JSON.stringify({fullText:r.comparison.filter(x=>x.workload.startsWith('full_text_')),analysis:r.analysisOutcome},null,2));
