const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-cursor-2026-11-12');
const read=f=>JSON.parse(fs.readFileSync(path.join(base,f))),hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const result=read('results.json');assert.equal(result.samples.length,7*(120+160+160));
const lookup=(backend,workload)=>result.summary.find(r=>r.backend===backend&&r.workload===workload)?.medianNs;
result.comparison=result.summary.filter(r=>r.backend==='after').map(r=>({workload:r.workload,beforeNs:lookup('before',r.workload),afterNs:r.medianNs,javaNs:lookup('java',r.workload),
    timeReductionPercent:100*(1-r.medianNs/lookup('before',r.workload)),afterOverJava:lookup('java',r.workload)?r.medianNs/lookup('java',r.workload):undefined}));
result.codeVerification=read('verification.json');result.allocationCensus=read('census.json');result.preservation=read('preservation.json');
result.additionalSourceHashes=Object.fromEntries(['tests/tooling/library_documentation.rs','documentation/native.md'].map(f=>[f,hash(path.join(root,f))]));
const rebuilt=read('build.json');
for(const [f,h] of Object.entries(result.sourceHashes))assert.equal(rebuilt.sourceHashes[f],h,f);
for(const [f,h] of Object.entries(result.artifacts))assert.equal(hash(path.join(base,f)),h,f);
result.rebuildVerification={timestamp:rebuilt.timestamp,identicalSourcesAndNativeObjects:true,note:'After removing an unsuccessful ASCII-loop experiment, rebuilt the selected source and verified exact source hashes and native object identity against the original seven-fork sweep. Its original measurements are retained.'};
assert(result.codeVerification.normalObjectMatchesIndependentCompilation);
assert.equal(result.codeVerification.objectSha256,hash(path.join(base,'after/program.obj')));
for(const v of result.allocationCensus.results)assert.equal(v.objectSha256,hash(path.join(base,v.variant,'program.obj')));
result.validation={};
for(const [name,file] of Object.entries({native:'cursor-native-tests.log',allNative:'cursor-all-native.log',networkRetry:'cursor-native-network-retry.log',stringRegionEligibility:'cursor-string-regions-tests.log',bounds:'cursor-bounds-tests.log',agentDocumentation:'cursor-agent-documentation.log',libraryDocumentation:'cursor-library-documentation.log'})) {
    const log=fs.readFileSync(path.join(root,'target',file),'utf8');const matched=[...log.matchAll(/test result: ok\. (\d+) passed; 0 failed/g)];assert(matched.length,name+' did not pass');
    result.validation[name]={passed:matched.reduce((n,m)=>n+(+m[1]),0),log:'target/'+file};
}
result.validation.nativeSuite={passed:result.validation.allNative.passed+result.validation.networkRetry.passed,ignored:5,
    note:'The virtual-thread loopback test is excluded from the sandboxed full run and passes separately outside the sandbox. No test assertions are weakened.'};
for(const mode of ['optimized','unoptimized'])for(const packageName of ['taker','library']) {
    const file=`cursor-${packageName}-${mode}.log`,log=fs.readFileSync(path.join(root,'target',file),'utf8');
    assert(!log.includes('Error:')&&!/\bFAIL\b/.test(log),file);result.validation[packageName+'-'+mode]={log:'target/'+file,output:log.trim()};
}
result.implementation={
    cursor:'Taker uses String.scalar_prefix_end to scan a stable immutable byte snapshot with a byte checkpoint and accepted scalar count, sharing the cursor decoder. It retains an independent String snapshot for returned spans without constructing StringCursor or span Option objects.',
    checkpoint:'String.byte_slice checks arbitrary byte ranges for scalar-aligned UTF-8 bounds using an immutable byte snapshot. Whole-text bounds prove validity and directly construct an independent String owner without calling checked byte slicing. String.copy directly constructs its independent wrapper, exposing allocation to existing storage analyses. Taker.at_checkpoint and its validations and frame-list copying remain unchanged.',
    nativeFix:'Direct String constructors use the canonical native String type, matching literals, calls and return signatures. Call-region constructor checks use the same managed String layout and cleanup requirement. Physical storage, management and escape proofs remain unchanged.',
    preserved:'Precise callable cleanup summaries, aliasing contracts and cleanup machinery are unchanged. No managed Input/Matched/ParseResult scalar replacement. Invalid starts, invalid spans, predicate failures, callback order/count, output aliases, Unicode scalar/byte positions and independent active frames have regression coverage.'};
result.methodology='Seven fresh forks per backend with rotated process order; five checked calibrated batches per workload. Frozen previous fixed baseline versus cursor/copy optimization plus canonical String constructor typing and managed-layout eligibility fixes. All other production Rust sources are unchanged and checked against baseline hashes. Java sources and benchmark workloads are unchanged and hashed. All timing samples are retained. Allocation census runs separately afterward; no instrumented times are included.';
result.limitations=['One Windows AMD64 host and Java 21. Timing inputs are ASCII; Unicode behavior is tested separately.','Allocation counters describe explicit native allocation/free and copy helpers; they do not measure dynamic retain/release counts or attribute time to each allocator call.','Frozen baseline source and object provenance are linked to the preceding report. Current source-hash changes are explicitly restricted to this implementation and regressions.'];
result.limitations.push('The 4096-character full-text scan is slower in this sweep. A separate ASCII-loop experiment did not recover that performance and was removed. Short-scan improvement does not imply a win at every length.');
result.reproduction=['Set CARGO_TARGET_DIR=target/bulk-copy-validation and FOSTER_NATIVE_CACHE_DIR=target/native-runtime-cache.','Use the optimized test profile for compiler builds; integration tests also build the CLI.','cargo test -p foster-compiler-native --lib scalar_prefix -- --test-threads=1','cargo test --test core_host scalar_byte_ranges','cargo test --test agent_documentation','cargo test --test library_documentation','target/bulk-copy-validation/debug/foster.exe test ../taker_foster (repeat with --no-optimize)','target/bulk-copy-validation/debug/foster.exe test library (repeat with --no-optimize)','node research/experiments/scanner-cursor/benchmark.cjs build','node research/experiments/scanner-cursor/verify.cjs','node research/experiments/scanner-cursor/preservation.cjs','After all builds/tests stop: node research/experiments/scanner-cursor/benchmark.cjs measure','node research/experiments/scanner-cursor/census.cjs','node research/experiments/scanner-cursor/report.cjs'];
result.completed=new Date().toISOString();
fs.writeFileSync(path.join(root,'research/results/scanner-cursor-2026-11-12.json'),JSON.stringify(result,null,2)+'\n');
console.log(JSON.stringify({fullText:result.comparison.filter(r=>r.workload.startsWith('full_text_')),counts:result.comparison.filter(r=>r.workload.startsWith('full_count_')),validation:result.validation},null,2));
