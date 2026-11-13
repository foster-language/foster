const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-regression-2026-11-12');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const read=f=>JSON.parse(fs.readFileSync(path.join(base,f)));
const r=read('results.json');assert.equal(r.samples.length,4200);assert.equal(r.forks,7);
for(const [file,h] of Object.entries(r.sourceHashes))assert.equal(hash(path.resolve(root,file)),h,file);
for(const [file,h] of Object.entries(r.artifacts))assert.equal(hash(path.join(base,file)),h,file);
for(const [v,h] of Object.entries(r.compilerHashes))assert.equal(hash(path.join(base,v+'-compiler.exe')),h,v);
const previous=JSON.parse(fs.readFileSync(path.join(root,'research/results/callable-cleanup-2026-11-12.json')));
assert.equal(r.compilerHashes.before,previous.compilerHashes.before);assert.equal(r.compilerHashes.regressed,previous.compilerHashes.after);
r.comparison=[];
for(const mode of ['full_text','full_count','prefix_text','reuse_input'])for(const length of r.lengths){
 const workload=mode+'_'+length,get=b=>r.summary.find(x=>x.backend===b&&x.workload===workload);
 const before=get('before'),regressed=get('regressed'),after=get('after'),java=get('java');
 r.comparison.push({workload,length,beforeNs:before.medianNs,regressedNs:regressed.medianNs,afterNs:after.medianNs,javaNs:java.medianNs,
  reductionVsRegressed:1-after.medianNs/regressed.medianNs,reductionVsOriginal:1-after.medianNs/before.medianNs,afterOverJava:after.medianNs/java.medianNs,
  processRanges:Object.fromEntries([before,regressed,after,java].map(x=>[x.backend,[Math.min(...x.forkMedians),Math.max(...x.forkMedians)]])),
  fasterThanRegressedForks:after.forkMedians.filter((x,i)=>x<regressed.forkMedians[i]).length,
  fasterThanOriginalForks:after.forkMedians.filter((x,i)=>x<before.forkMedians[i]).length});
}
const log=f=>fs.readFileSync(path.join(root,'target',f),'utf8').trim();
const checks=f=>[...log(f).matchAll(/^test result: ok\.[^\r\n]+/gm)].map(m=>m[0]);
const native=checks('scanner-regression-native.log'),documentation=checks('scanner-regression-documentation.log'),focused=checks('scanner-regression-focused.log');
assert.equal(native.length,1);assert(native[0].includes('190 passed; 0 failed; 5 ignored'));
assert.equal(documentation.length,1);assert(documentation[0].includes('2 passed; 0 failed'));
assert.equal(focused.length,1);assert(focused[0].includes('4 passed; 0 failed'));
const preservation=log('scanner-regression-preservation.log');assert(preservation.includes('VM/native return 42'));
r.validation={native,documentation,focused,preservation,checkedTimingBatches:r.samples.length};
r.codeVerification=read('code-evidence.json');assert(r.codeVerification.preciseSummariesIdenticalToRegressed&&r.codeVerification.productionMatchesIsolatedFix&&r.codeVerification.logicalIrOwnershipAndPollsIdentical);
r.allocationCensus=read('census.json');
for(const e of [...r.codeVerification.evidence,...r.allocationCensus.results])assert.equal(e.objectSha256,hash(path.join(base,e.variant,'program.obj')));
r.isolation={code:read('ablation-code.json'),initialDiagnostics:read('ablation-initial-timings.json'),orderDiagnostics:read('ablation-order-timings.json'),cacheDiagnostics:read('ablation-cache-timings.json'),
 summary:'The control object exactly matches the original regressed object. All ablation variants assert identical precise function summaries. Reordering passes produces the same regressed object; extra CFG pruning and disabling reclamation reuse retain regional-loop spills. Disabling only new post-summary cache merges restores its original frame and fast-prefix stack reload count. The production fix exactly matches that isolated object.',
 timingScope:'Single-process diagnostic runs, five calibrated checked batches per workload; used alongside the code ablation to guide isolation. These timings are not the final seven-fork performance comparison.'};
r.implementation={cause:'Post-summary cache promotion constructed additional cache phis and extended live ranges through hot scanner loops. The regional selected versions grew from a 160-byte frame/two fast-prefix stack reloads to 176 bytes/five reloads.',
 fix:'Construct cache SSA and poll repairs during lowering. Consume transitive effects through deletion-only load refinement, retaining existing cache seeds. Precise callable cleanup summaries, ordinary effect-aware load reuse and failure-check elimination remain enabled.',
 preserved:'Logical native IR, ownership actions and logical cancellation polls are identical. Precise summary vectors are identical to the regressed compiler. Reentry/aliasing barriers, destruction and cleanup stay in place. The reverted managed-wrapper scalar replacement stays out.'};
r.analysisOutcome={fullText:r.comparison.filter(x=>x.workload.startsWith('full_text_')),conclusion:'The median full-text scanning regression is recovered. The fixed compiler uses 8.6% less time than the regressed compiler at length 256 and 19.7% less at 4096, and improves on the original baseline by 2.2% and 7.3%, respectively. Lengths 1 and 16 are nearly unchanged. All precise cleanup summaries are retained; allocation/copy counts remain unchanged and all invocation allocation ledgers balance.'};
r.limitations=['One Windows AMD64 host and Java 21, seven rotating process forks per backend, five calibrated checked batches per workload. Every checked batch is retained. ASCII timing inputs; Unicode/callback behavior tested separately.',
 'SSA construction stays in lowering; late effects improve reuse without growing new cache merge interfaces. This is a phase policy, not a universal register-pressure cost model.',
 'Original and regressed images are immutable outputs of the preceding experiment. Application and library source hashes are verified unchanged, and frozen objects were independently verified. The fixed image is built from the identical source and verified against the isolated ablation.',
 'Allocation instrumentation runs separately after normal timings. Static instruction-line counts in inherited code evidence can include relocation lines; isolation relies on exact object identity, stack frame sizes and decoded fast-prefix reloads.'];
r.completed=new Date().toISOString();
r.reproduction=['Freeze the pre-provenance and regressed compilers, matching analysis drivers and objects.','Set CARGO_TARGET_DIR=target/bulk-copy-validation and FOSTER_NATIVE_CACHE_DIR=target/native-runtime-cache.','Set FOSTER_SUMMARY_SWEEP_DIR to the experiment directory containing consumer/src/main.fos.','cargo test -p foster-compiler-native --lib build_summary_consumer_ablation -- --ignored --nocapture','node research/experiments/scanner-regression/ablation-code.cjs control no-reference-rewrite no-failure-rewrite no-summary-rewrites failure-first prune-before-references no-new-merges no-reclamation-reuse','Run diagnostic timing images alone with ablation.cjs; retain all logs.','cargo test -p foster-compiler-native --lib function_summaries -- --test-threads=1','cargo test -p foster-compiler-native --lib -- --test-threads=4','cargo test --test agent_documentation','node research/experiments/scanner-regression/benchmark.cjs build','node research/experiments/scanner-regression/verify.cjs','node research/experiments/scanner-regression/preservation.cjs','After all builds/tests stop: node research/experiments/scanner-regression/benchmark.cjs measure','node research/experiments/scanner-regression/census.cjs','node research/experiments/scanner-regression/report.cjs'];
const report={completed:r.completed,analysisOutcome:r.analysisOutcome,comparison:r.comparison,implementation:r.implementation,validation:r.validation,...r};
fs.writeFileSync(path.join(root,'research/results/scanner-regression-2026-11-12.json'),JSON.stringify(report,null,2)+'\n');
console.log(JSON.stringify({fullText:r.comparison.filter(x=>x.workload.startsWith('full_text_')),summaries:r.codeVerification.summaries,validation:r.validation},null,2));
