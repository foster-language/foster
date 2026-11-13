const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-completion-2026-11-11');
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
r.validation={native:summary('scanner-completion-native-suite.log'),documentation:summary('scanner-completion-documentation.log'),
    preservation:log('scanner-completion-preservation.log').trim(),checkedBatches:r.samples.length};
assert.equal(r.validation.native.length,1);assert.equal(r.validation.documentation.length,1);
assert(r.validation.preservation.includes('VM/native return 42'));
r.codeVerification=JSON.parse(fs.readFileSync(path.join(base,'code-evidence.json')));
r.allocationCensus=JSON.parse(fs.readFileSync(path.join(base,'census.json')));
for(const entry of [...r.codeVerification.evidence,...r.allocationCensus.results])assert.equal(entry.objectSha256,hash(path.join(base,entry.variant,'program.obj')));
r.implementation=[
    'Bounded entry-dispatched loop versions for anonymous borrowed CodePoint-to-Bool callables. SSA identity, excluding address-taken/mutable bindings, proves the stable incoming callable. Both code and environment descriptor are guarded; at most two scalar-inlineable concrete targets qualify. The generic body remains available.',
    'Original logical native IR, ownership actions and poll placement are identical. Context and optional allocation-region arguments and parameter ownership pass unchanged to the selected body. Specialized bodies reuse the proven environment but load captured values at invocation.',
    'Physical integer range analysis starts at unknown bounds and narrows only constants, integer extensions, and CFG unions. Only comparisons with proven results fold; unknown and negative unsigned cases retain checks.',
    'Explicit successful-check facts permit eliminating redundant execution-local failure observations. Facts must hold on all incoming paths; calls and stores are barriers. Poll flags are not cached or marked invariant; scheduling and cleanup remain.',
    'Physical SSA caching forwards explicit scalar reference loads/stores conservatively across CFG joins. Calls and possibly aliasing stores invalidate mutable values. Only immutable Bytes length/data header reads can survive these barriers; no loads are speculated.',
    'Validated full-span Bytes slices retain their immutable backing instead of allocating and copying it; partial slices retain existing copying behavior.',
    'Adjacent unaddressed same-type owned copy/last-source-drop pairs transfer an existing ownership token. The original drop failure observation and cleanup boundary remain.'
];
r.completedItems={
    1:'Bounded predicate loop versions with stable SSA identity proof and code/environment guards.',
    2:'Proven byte-extension range folding and execution-local redundant failure observations.',
    3:'Available reference values and write-through scalar stores remain in SSA. Calls/stores invalidate mutable slots; immutable Bytes header facts alone can cross barriers. Uncertain merges reload, and no read is speculated.',
    4:'After bounds checks, a full-span native Bytes slice retains immutable backing. Partial slices still copy; result bindings and backing lifetimes remain independent.',
    5:'Adjacent same-type owned copy/last-source-drop pairs transfer the original reference-count token. Addressed or overwritten storage is excluded; the original failure observation is retained.'
};
r.limitations=['Single Windows AMD64 host, Java 21, three rotating process forks per backend with five checked batches. ASCII throughput only; Unicode preservation is checked separately.',
    'Wrapper dispatch adds a call before the selected loop body. Version count and body-size limits bound code growth; unsupported predicates/bindings retain generic dispatch.',
    'Raw ASCII kernels are diagnostics, not replacements for Unicode scalar semantics. Allocation census timings are excluded from normal timings.'];
r.reproduction=['cargo test -p foster-compiler-native --lib -- --test-threads=4','cargo test --test agent_documentation',
    'node research/experiments/scanner-completion/preservation.cjs','node research/experiments/scanner-completion/benchmark.cjs build',
    'node research/experiments/scanner-completion/verify.cjs','node research/experiments/scanner-completion/benchmark.cjs measure',
    'node research/experiments/scanner-completion/census.cjs','node research/experiments/scanner-completion/report.cjs'];
fs.writeFileSync(path.join(root,'research/results/scanner-completion-2026-11-11.json'),JSON.stringify(r,null,2)+'\n');
console.log(JSON.stringify(r.comparison.filter(c=>c.workload.startsWith('full_text_')),null,2));
