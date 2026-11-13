// Build/check first; measure alone; analyze only after normal timing completes.
const fs = require('node:fs'), path = require('node:path'), cp = require('node:child_process');
const crypto = require('node:crypto'), assert = require('node:assert/strict');
const root = path.resolve(__dirname,'../../..'), base = path.join(root,'target/research/native-reference-lowering-2026-11-10');
const compiler = path.join(base,'after-compiler.exe'), before = path.join(base,'before-compiler.exe');
const previous = JSON.parse(fs.readFileSync(path.join(root,'research/results/scanner-deep-dive-2026-11-10.json'),'utf8'));
const hash = file => crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const files = dir => fs.readdirSync(dir,{withFileTypes:true}).flatMap(e=>e.isDirectory()?files(path.join(dir,e.name)):[path.join(dir,e.name)]);
const env = {...process.env,PATH:'C:/Program Files/Java/jdk-21/bin;'+process.env.PATH,
    RUSTC:path.join(root,'target/research/scanner-deep-dive-2026-11-10/capture.exe'),
    FOSTER_RESEARCH_RUSTC:'C:/Users/jason/.cargo/bin/rustc.exe',FOSTER_RESEARCH_ACTOR:'0',
    FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')};
async function run(command,args,log) {
    const child = cp.spawn(command,args,{env,cwd:root,stdio:['ignore','pipe','pipe']});let text='';
    child.stdout.on('data',x=>text+=x);child.stderr.on('data',x=>text+=x);
    const code = await new Promise((resolve,reject)=>{child.on('error',reject);child.on('close',resolve);});
    fs.writeFileSync(path.join(base,log),text);assert.equal(code,0,text);return text;
}
const args = ['research/experiments/callable-specialization/benchmark.cjs','--native-only','--compiler',compiler,'--before-compiler',before,'--output',base,'--forks','9'];
async function build() {
    assert.equal(hash(before),previous.compilerSha256,'frozen compiler differs from the pre-change investigation');
    fs.copyFileSync(path.join(root,'target/bulk-copy-validation/debug/foster.exe'),compiler);
    await run('node',[...args,'--build-only'],'build.log');
    const inputs = ['compiler','runtime','library'].flatMap(d=>files(path.join(root,d))).filter(f=>/\.(rs|fos)$/.test(f));
    fs.writeFileSync(path.join(base,'source-provenance.json'),JSON.stringify({beforeCompilerSha256:hash(before),afterCompilerSha256:hash(compiler),beforeSourceHashes:previous.compilerSourceHashes,afterSourceHashes:Object.fromEntries(inputs.map(f=>[path.relative(root,f).replaceAll('\\','/'),hash(f)]))},null,2)+'\n');
}
async function measure() {
    const provenance = JSON.parse(fs.readFileSync(path.join(base,'source-provenance.json'),'utf8'));
    assert.equal(hash(before),provenance.beforeCompilerSha256);assert.equal(hash(compiler),provenance.afterCompilerSha256);
    for(const [file,expected] of Object.entries(provenance.afterSourceHashes))assert.equal(hash(path.join(root,file)),expected,file);
    await run('node',[...args,'--skip-build'],'timing.log');
    console.log(JSON.stringify(JSON.parse(fs.readFileSync(path.join(base,'results.json'))).summary,null,2));
}
async function analyze() {
    const results = JSON.parse(fs.readFileSync(path.join(base,'results.json')));
    assert.equal(results.samples.length,540);
    const provenance = JSON.parse(fs.readFileSync(path.join(base,'source-provenance.json')));
    const source = fs.readFileSync(path.join(base,'after/entry-source.rs'),'utf8');
    assert(source.includes('foster_native_entry'));
    const beforeRuntime = fs.readFileSync(path.join(base,'before/runtime-library.txt'),'utf8');
    const afterRuntime = fs.readFileSync(path.join(base,'after/runtime-library.txt'),'utf8');
    assert.equal(hash(beforeRuntime),hash(afterRuntime),'runtime archives differ');
    const summary = ['literal16','integer9','scan256','trimmed_integer'].map(workload=>{
        const get=backend=>results.summary.find(r=>r.workload===workload&&r.backend===backend);
        const before=get('foster-native-before'),after=get('foster-native'),java=get('java');
        return {workload,beforeNs:before.medianNs,afterNs:after.medianNs,javaNs:java.medianNs,
            speedup:before.medianNs/after.medianNs,timeReduction:1-after.medianNs/before.medianNs,afterOverJava:after.medianNs/java.medianNs,
            beforeRange:[before.minForkMedianNs,before.maxForkMedianNs],afterRange:[after.minForkMedianNs,after.maxForkMedianNs]};
    });
    const report={...results,provenance,comparison:summary,runtimeArchiveSha256:hash(afterRuntime),
        implementation:['Unused infallible reference loads are removed after poll placement. Exceptional owners, edge arguments and hinted homes are preserved.','All ten primitive reference helpers lower to direct typed memory access, without readonly/invariant annotations. Managed records, ownership actions and runtime ABI remain unchanged.'],
        validation:{nativeSuite:fs.readFileSync(path.join(base,'native-suite.log'),'utf8').match(/test result: ok\.[^\r\n]+/)?.[0],documentation:fs.readFileSync(path.join(base,'documentation.log'),'utf8').match(/test result: ok\.[^\r\n]+/)?.[0],checkedTimingBatches:results.samples.length},
        knownSeparateIssue:{source:'research/experiments/native-reference-lowering/readonly_alias.fos',description:'The frozen native compiler snapshots a read-only scalar argument even when an effectful callback changes the original binding. VM returns 42. This separate ABI discrepancy is reproduced before and after this patch, rather than attributed to reference memory lowering.'},
        limitations:['Single Windows AMD64 host and Java 21. Constant repeated ASCII input and result-length/value checksums.','Three optimizations requested earlier (bulk copies, call regions and callable specialization) remain enabled in both native variants. No local-checkpoint Taker rewrite is included.','Nine forks report medians of five batch medians; profilers, instrumentation, correctness checks and builds run outside normal timing.'],
    };
    const census = path.join(base,'reference-census.json');if(fs.existsSync(census)) report.referenceCensus=JSON.parse(fs.readFileSync(census));
    report.codeVerification=['before','after'].map(variant=>{
        const dir=path.join(base,variant),ir=fs.readFileSync(path.join(dir,'optimized.ir'),'utf8');
        const scanner=ir.split(/(?=^; function #)/m).find(part=>part.includes('\nfunction matching_prefix_end('));
        assert(scanner,'scanner absent from matching optimized IR');
        assert.equal(hash(path.join(dir,'program.obj')),hash(path.join(dir,'verified-program.obj')));
        return {variant,objectSha256:hash(path.join(dir,'program.obj')),regeneratedObjectMatches:true,
            scannerReferenceLoadSites:[...scanner.matchAll(/= runtime foster_rt_v5_ref_load_/g)].length,
            primitiveReferenceHelperSymbolsPresent:fs.readFileSync(path.join(dir,'program.obj')).includes(Buffer.from('foster_rt_v5_ref_load_'))};
    });
    report.limitations.push('All samples are retained, including a late fork with elevated native times. Scanner process-median ranges do not overlap; the small literal/integer differences are not established speedups.');
    report.reproduction={
        build:'With a current checkout compiler at target/bulk-copy-validation/debug/foster.exe, retain the pre-change compiler as target/research/native-reference-lowering-2026-11-10/before-compiler.exe and run node research/experiments/native-reference-lowering/compare.cjs build.',
        measure:'Finish all builds/checks, then run node research/experiments/native-reference-lowering/compare.cjs measure. The existing callable-specialization harness rotates three backends through nine forks, checks compiler/object/executable/source hashes, and validates every batch.',
        codeIdentity:'Use research/experiments/scanner-deep-dive/native_analysis.rs linked against each matching compiler library, or the retained baseline analysis.exe, to produce optimized.ir and verified-program.obj for each consumer. Each regenerated object must equal its timed object byte for byte.',
        census:'After timing, run node research/experiments/native-reference-lowering/verify.cjs. This reuses the retained scanner-deep-dive counted runtime only after verifying its production archive hash. It checks all 40 diagnostic batches, both complete allocation ledgers, and the independent read-only alias discrepancy.',
        report:'node research/experiments/native-reference-lowering/compare.cjs analyze',
    };
    fs.writeFileSync(path.join(root,'research/results/native-reference-lowering-2026-11-10.json'),JSON.stringify(report,null,2)+'\n');
    console.log(JSON.stringify(summary,null,2));
}
({build,measure,analyze}[process.argv[2]]||(()=>{throw Error('Choose build, measure, or analyze');}))().catch(error=>{console.error(error);process.exitCode=1;});
