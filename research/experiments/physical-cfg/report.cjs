const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/physical-cfg-2026-11-12');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const read=f=>JSON.parse(fs.readFileSync(path.join(base,f)));
const r=read('results.json');assert.equal(r.samples.length,3080);assert.equal(r.forks,7);
for(const [f,h] of Object.entries(r.sourceHashes))assert.equal(hash(path.resolve(root,f)),h,f);
for(const [f,h] of Object.entries(r.artifacts))assert.equal(hash(path.join(base,f)),h,f);
for(const [v,h] of Object.entries(r.compilerHashes))assert.equal(hash(path.join(base,v+'-compiler.exe')),h,v);
const prior=JSON.parse(fs.readFileSync(path.join(root,'research/results/compiler-architecture-2026-11-11.json')));
assert.equal(r.compilerHashes.before,prior.compilerHashes.after);
r.baseline='Frozen compiler-architecture after compiler, with the polling fix, call regions enabled and wrapper scalar replacement reverted. Both compilers consume the same application/library source.';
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
const native=summaries('physical-cfg-native.log'),documentation=summaries('physical-cfg-documentation.log'),focused=summaries('physical-cfg-focused.log');
assert.equal(native.length,1);assert(native[0].includes('183 passed; 0 failed; 4 ignored'));
assert.equal(documentation.length,1);assert(documentation[0].includes('2 passed; 0 failed'));
assert.equal(focused.length,1);assert(focused[0].includes('2 passed; 0 failed'));
const preservation=log('physical-cfg-preservation.log');assert(preservation.includes('VM/native return 42'));
r.validation={native,documentation,focused,preservation,checkedTimingBatches:r.samples.length};
r.codeVerification=read('code-evidence.json');r.allocationCensus=read('census.json');
for(const e of [...r.codeVerification.evidence,...r.allocationCensus.results])assert.equal(e.objectSha256,hash(path.join(base,e.variant,'program.obj')));
const encoded=variant=>Object.fromEntries(r.codeVerification.evidence.find(e=>e.variant===variant).versions.map(v=>{
    const assembly=fs.readFileSync(path.join(base,variant,v.name+'.asm'),'utf8');
    const bytes=assembly.split(/\r?\n/).map(line=>line.match(/^\s+[0-9a-f]+:\s+((?:[0-9a-f]{2}\s+)+)/)?.[1].replace(/\s/g,'')).filter(Boolean).join('');
    return [v.name,{bytes:bytes.length/2,sha256:crypto.createHash('sha256').update(Buffer.from(bytes,'hex')).digest('hex')}];
}));
r.codeVerification.scanInstructionBytes={before:encoded('before'),after:encoded('after'),
    scope:'Encoded COFF instruction bytes before link relocations. This does not establish identical final call displacements or code placement.'};
r.codeVerification.scanInstructionBytes.identical=Object.entries(r.codeVerification.scanInstructionBytes.before)
    .every(([name,value])=>value.sha256===r.codeVerification.scanInstructionBytes.after[name]?.sha256);
r.implementation=[
    'After local reference/failure cleanup and integer range folding, optimized physical preparation evaluates only scalar integer constants and bounded constant equality/inequality expressions (maximum depth eight). Unknown loads, parameters, arithmetic and unresolved phi values remain unknown.',
    'Constant conditional branches become unconditional branches carrying the original selected BlockCall and all its arguments. Fresh Cranelift CFG/dominator analysis removes blocks unreachable from entry, including dead cycles, and clears unused jump/exception tables. No predicate is speculated and no reachable store, cleanup or poll is moved.',
    'Pruning precedes whole-program function summaries and storage-write analysis. Surviving lowering facts, poll joins, reference-cache seeds, private-home and stable-borrow evidence are retained only for live definitions. Instruction identities are stable; removed definitions are not reused.',
    'Unoptimized compilation retains its prior physical CFG. Transitive summaries remain conservative pre-rewrite facts; no interprocedural summary authorizes the pruning that produces its own proof.',
    'Tests cover dead effectful cycles, live opaque callbacks and alias writes, memory-dependent and unsupported conditions, range-derived constant predicates, selected phi arguments, integer-width truncation, idempotence, and load reuse across callees only when the surviving body proves safe. The complete native suite checks runtime callback mutation, destructor order, failure cleanup, cancellation, and transferred owners.'
];
r.wrapperScalarReplacementRestored=false;
r.generatedFosterObjectUnchanged=r.artifacts['before/program.obj']===r.artifacts['after/program.obj'];
r.performanceInterpretation=r.generatedFosterObjectUnchanged
    ? 'Normal benchmark objects are identical; timing differences do not demonstrate an optimizer speedup.'
    : 'Generated code changes. Compare fresh paired medians and fork ranges; this is a single-host scanning experiment, not a general speedup claim.';
r.analysisOutcome={summariesChanged:r.codeVerification.summaries.changed,
    interpretation:'The experiment prunes real physical paths, but none of the application function effect summaries become narrower. The remaining conservative scanner barriers are not resolved by this bounded reachability pass.',
    runtimeConclusion:'No demonstrated scanning speedup. Full-text medians change by less than 0.8% across the four lengths, with overlapping process ranges. Early fork variation is substantial and every checked batch is retained.'};
r.limitations=['One Windows AMD64 host and Java 21; seven rotating process forks per backend, five calibrated checked batches per workload. Fixed successful ASCII inputs; Unicode behavior tested separately.',
    'Conservative bounded proof subset: no general symbolic execution, phi-constant solver, memory invariance, branch-frequency assumptions, deferred destruction or aliasing relaxation.',
    'Call regions and existing native optimizations remain enabled in both variants. The reverted managed-wrapper scalar change stays out. Allocation instrumentation runs separately after normal timings.',
    'A pruned cold path can improve analysis precision without materially affecting runtime. Static code and summary counts alone do not establish a speedup.'];
r.reproduction=[
    'Freeze the compiler-architecture after-compiler.exe and after-analysis.exe as physical-cfg before-compiler.exe and before-analysis.exe.',
    'Set CARGO_TARGET_DIR=target/bulk-copy-validation and FOSTER_NATIVE_CACHE_DIR=target/native-runtime-cache.',
    'cargo test -p foster-compiler-native --lib physical_cfg -- --test-threads=1 > target/physical-cfg-focused.log',
    'cargo test -p foster-compiler-native --lib -- --test-threads=4 > target/physical-cfg-native.log',
    'cargo test --test agent_documentation > target/physical-cfg-documentation.log',
    'node research/experiments/physical-cfg/benchmark.cjs build',
    'node research/experiments/physical-cfg/verify.cjs',
    'node research/experiments/physical-cfg/preservation.cjs > target/physical-cfg-preservation.log',
    'With builds/tests stopped: node research/experiments/physical-cfg/benchmark.cjs measure',
    'node research/experiments/physical-cfg/census.cjs',
    'node research/experiments/physical-cfg/report.cjs'
];
fs.writeFileSync(path.join(root,'research/results/physical-cfg-2026-11-12.json'),JSON.stringify(r,null,2)+'\n');
console.log(JSON.stringify({comparison:r.comparison.filter(x=>x.workload.startsWith('full_text_')),physical:r.codeVerification.physical,summaries:r.codeVerification.summaries},null,2));
