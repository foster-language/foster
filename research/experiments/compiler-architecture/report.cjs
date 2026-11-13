// Reproduce the review's measurements from checked, uninstrumented samples.
const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/compiler-architecture-2026-11-11');
const read=f=>JSON.parse(fs.readFileSync(path.join(base,f)));
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const r=read('results.json');assert.equal(r.samples.length,1320);
for(const [f,h] of Object.entries(r.sourceHashes))assert.equal(hash(path.resolve(root,f)),h,f);
for(const [f,h] of Object.entries(r.artifacts))assert.equal(hash(path.join(base,f)),h,f);
for(const [v,h] of Object.entries(r.compilerHashes))assert.equal(hash(path.join(base,v+'-compiler.exe')),h,v);
const prior=JSON.parse(fs.readFileSync(path.join(root,'research/results/scanner-storage-proofs-2026-11-11.json')));
assert.equal(r.compilerHashes.before,prior.compilerHashes.after);
r.baseline='Frozen after compiler from scanner-storage-proofs-2026-11-11, measured again alongside the new compiler and Java.';
r.performanceTarget={metric:'Uninstrumented program runtime, elapsed nanoseconds per parse',targetTimeReduction:0.20,
    primaryWorkload:'full_text_256',secondaryWorkload:'full_text_4096',scope:'Scanning first; no claim about other application runtime or compiler throughput.'};
r.comparison=[];
for(const mode of ['full_text','full_count','prefix_text','reuse_input'])for(const length of r.lengths) {
    const workload=mode+'_'+length,get=b=>r.summary.find(s=>s.backend===b&&s.workload===workload).medianNs;
    r.comparison.push({workload,length,beforeNs:get('before'),afterNs:get('after'),javaNs:get('java'),
        timeReduction:1-get('after')/get('before'),throughputIncrease:get('before')/get('after')-1,afterOverJava:get('after')/get('java')});
}
const log=f=>fs.readFileSync(path.join(root,'target',f),'utf8');
const summaries=f=>[...log(f).matchAll(/^test result: ok\.[^\r\n]+/gm)].map(m=>m[0]);
const native=summaries('compiler-architecture-native.log'),documentation=summaries('compiler-architecture-documentation.log');
assert.equal(native.length,1);assert(native[0].includes('181 passed; 0 failed; 3 ignored'));
assert.equal(documentation.length,1);assert(documentation[0].includes('2 passed; 0 failed'));
const preservation=log('compiler-architecture-preservation.log').trim();assert(preservation.includes('VM/native return 42'));
r.validation={native,documentation,preservation,checkedBatches:r.samples.length,
    targeted:{polling:summaries('compiler-architecture-polling.log'),liveness:summaries('compiler-architecture-liveness.log'),runtimeContract:summaries('compiler-architecture-contracts.log')}};
r.codeVerification=read('code-evidence.json');r.allocationCensus=read('census.json');
for(const e of [...r.codeVerification.evidence,...r.allocationCensus.results])assert.equal(e.objectSha256,hash(path.join(base,e.variant,'program.obj')));
r.architectureReview={
    conclusion:'Keep the verified IR boundaries. Reduce duplicated facts and fix phase ordering before adding new representations or changing ownership semantics.',
    pipeline:[
        {stage:'Frontend and ownership MIR',responsibility:'Resolve types, source effects, loans, storage provenance and cleanup contracts.'},
        {stage:'Shared immutable SSA',responsibility:'One verified control-flow and value graph consumed independently by VM bytecode and native specialization.'},
        {stage:'Specialized native SSA',responsibility:'Resolve reachable types/calls/layouts, legalize reference storage, optimize transport and attach explicit OwnershipEffects.'},
        {stage:'Physical Cranelift SSA',responsibility:'Expand ownership/helper/failure CFGs, summarize transitive effects and writes, optimize reference values and failure checks.'},
        {stage:'Machine emission',responsibility:'Consume completed verified physical functions; no new ownership inference.'}
    ],
    implemented:[
        {finding:'Every SSA edge was considered a use by repeated dead-read scans, retaining unused borrowed snapshots and cyclic transports.',
         change:'One backward dependency walk prunes dead block parameters, incoming arguments and infallible reference reads. Borrowed managed transport requires a good anchor with no owned/unknown origin; failure owners and addressable homes stay live.',
         files:['compiler/native/src/native/reference_liveness.rs','compiler/native/src/native/references.rs']},
        {finding:'Poll placement guessed ownership from operand types before the authoritative resource plan existed.',
         change:'Plan ownership once, then use normal-path actions to gate bounded poll regions. Preserve and remap surviving plans, verify afterward. Trivial inline reference access and non-addressable SSA transport are eligible; actual resource work and calls remain barriers.',
         files:['compiler/native/src/native/program.rs','compiler/native/src/native/polling.rs','compiler/native/src/native/ownership_ir.rs']},
        {finding:'An unpolled ABI setup prologue caused coalescing to skip whole reference-taking functions.',
         change:'Propagate a mandatory boundary through setup to the first actual poll on every path, then coalesce later bounded regions. Preserve every cycle poll and the 64-instruction combined-region limit.',
         files:['compiler/native/src/native/polling.rs','compiler/native/src/native/polling/tests.rs']},
        {finding:'Three consumers separately classified the same closed runtime symbols.',
         change:'One runtime contract supplies call summaries, value-storage writes and execution observations. Unknown symbols remain conservative; failure state and value storage retain separate effects.',
         files:['compiler/native/src/native/memory_effects.rs','compiler/native/src/native/function_summaries.rs','compiler/native/src/native/storage_effects.rs','compiler/native/src/native/operations.rs']}
    ],
    followups:[
        {priority:1,proposal:'Prune proven constant branches and unreachable physical blocks before global effect and reference analyses.',
         rationale:'Range folding can leave dead CFG structure until machine optimization; earlier reachability could improve may-effect precision and reference joins.',
         gate:'Prove that each folded branch and removed cleanup path is unreachable; measure the remaining hot scan-index load and callback/failure tests. This is a hypothesis, not an implemented speedup.'},
        {priority:2,proposal:'Introduce a shared CFG edge iterator and explicit analysis preservation/invalidation at existing IR boundaries.',
         rationale:'Several passes rebuild successor/predecessor maps and hand-remap site-indexed metadata. Central construction reduces drift and clarifies which mutations invalidate facts.',
         gate:'Keep ownership planning authoritative, stable IDs and verifier checks. Benchmark compilation separately; no runtime gain is assumed.'},
        {priority:3,proposal:'Carry precise callable cleanup provenance into physical effect analysis and distinguish live values from stable dead SSA seeds.',
         rationale:'An opaque callable-environment release and conservative CFG joins still restrict optimization; dead seeded types can also constrain specialization decisions.',
         gate:'Require exact targets/layouts and unanimous CFG origins; retain unknown callback/destructor barriers, source aliasing, release timing and fallback paths.'},
        {priority:4,proposal:'Limit native layout/literal emission to reachable specialized data.',
         rationale:'Unused standard-library layouts and strings increase build work and output size.',
         gate:'Measure build time and size independently; reflection, dispatch and destructor dependencies must remain reachable.'}
    ],
    resourceModel:'No tracing collector, deferred destruction, aliasing relaxation or managed-wrapper scalar replacement. The measured changes address conservative compiler facts and phase ordering.',
    remainingGap:'The specialized scan still has one hot scan-index reload, two publication stores and opaque callable cleanup barriers. Generic callback fallback, Unicode paths, scheduling and parser construction remain. Static sites do not prove every path executes them.'
};
r.research=[
    {url:'https://llvm.org/docs/NewPassManager.html',application:'Cache analysis results behind explicit preservation and invalidation; apply to existing IR boundaries rather than replacing them.'},
    {url:'https://mlir.llvm.org/docs/Rationale/SideEffectsAndSpeculation/',application:'Keep distinct effects and resources; resource effect categories do not replace byte-range alias proofs.'},
    {url:'https://rustc-dev-guide.rust-lang.org/mir/passes.html',application:'Resolve resource operations before lower-level optimization; Foster already has an explicit ownership plan that polling can consume.'},
    {url:'https://rustc-dev-guide.rust-lang.org/mir/dataflow.html',application:'Use dependency worklists and select query interfaces to match pass traversal; the new liveness analysis handles cycles without repeated whole-function deletion scans.'}
];
r.limitations=['One Windows AMD64 host and Java 21; three rotating process forks, five checked batches per workload. ASCII runtime sweep; Unicode semantics checked separately.',
    'The 20% target is elapsed-time reduction against the frozen Foster baseline, not throughput increase or the Java ratio. Short and long inputs and parser component workloads are reported.',
    'Allocation-census runs are separate diagnostics and excluded from timings. No general application-speed or compilation-speed claim follows from scanning.',
    'A prior experiment observed an unconfirmed remote-cleanup access violation in an intermediate implementation. Its final stress tests passed. This review reruns the complete native suite, including transferred-argument failure cleanup; it does not claim a diagnosis of that historical observation.'];
r.targetMet=r.comparison.find(x=>x.workload===r.performanceTarget.primaryWorkload).timeReduction>=r.performanceTarget.targetTimeReduction;
r.secondaryTargetMet=r.comparison.find(x=>x.workload===r.performanceTarget.secondaryWorkload).timeReduction>=r.performanceTarget.targetTimeReduction;
r.targetInterpretation='The primary 256-byte case improves but remains below a 20% time reduction. The secondary 4096-byte case exceeds 20%. Short-input fixed overhead remains; no general 20% application claim is made.';
r.reproduction=[
    'Freeze scanner-storage-proofs after-compiler.exe and after-analysis.exe as this experiment before-compiler.exe and before-analysis.exe.',
    'Set CARGO_TARGET_DIR=target/bulk-copy-validation and FOSTER_NATIVE_CACHE_DIR=target/native-runtime-cache.',
    'cargo test -p foster-compiler-native --lib -- --test-threads=4 > target/compiler-architecture-native.log',
    'cargo test --test agent_documentation > target/compiler-architecture-documentation.log',
    'node research/experiments/compiler-architecture/benchmark.cjs build',
    'node research/experiments/compiler-architecture/verify.cjs',
    'node research/experiments/compiler-architecture/preservation.cjs > target/compiler-architecture-preservation.log',
    'With builds/tests stopped: node research/experiments/compiler-architecture/benchmark.cjs measure',
    'node research/experiments/compiler-architecture/census.cjs',
    'node research/experiments/compiler-architecture/report.cjs'
];
const output=path.join(root,'research/results/compiler-architecture-2026-11-11.json');fs.writeFileSync(output,JSON.stringify(r,null,2)+'\n');
console.log(JSON.stringify({targetMet:r.targetMet,comparison:r.comparison.filter(x=>x.workload.startsWith('full_text_'))},null,2));
