// Reuses the checked, rotating Java/native benchmark. Build before measuring;
// finish compiler builds and correctness tests before starting the timing phase.
const fs = require('node:fs'), path = require('node:path'), cp = require('node:child_process');
const crypto = require('node:crypto'), assert = require('node:assert/strict');
const root = path.resolve(__dirname, '../../..');
const base = path.join(root, 'target/research/alias-storage-2026-11-11');
fs.mkdirSync(base, {recursive: true});
const before = path.join(base, 'before-compiler.exe'), after = path.join(base, 'after-compiler.exe');
const hash = file => crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const files = dir => fs.readdirSync(dir, {withFileTypes:true}).flatMap(e => e.isDirectory() ? files(path.join(dir,e.name)) : [path.join(dir,e.name)]);
const env = {...process.env, PATH:'C:/Program Files/Java/jdk-21/bin;'+process.env.PATH,
    RUSTC:path.join(root,'target/research/scanner-deep-dive-2026-11-10/capture.exe'),
    FOSTER_RESEARCH_RUSTC:'C:/Users/jason/.cargo/bin/rustc.exe', FOSTER_RESEARCH_ACTOR:'0',
    FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')};
const args = ['research/experiments/callable-specialization/benchmark.cjs', '--native-only',
    '--compiler',after,'--before-compiler',before,'--output',base,'--forks','9'];
async function run(args, log) {
    const child = cp.spawn('node',args,{cwd:root,env,stdio:['ignore','pipe','pipe']}); let output='';
    child.stdout.on('data',x=>{output+=x;process.stdout.write(x);}); child.stderr.on('data',x=>output+=x);
    const code = await new Promise((resolve,reject)=>{child.on('error',reject);child.on('close',resolve);});
    fs.writeFileSync(path.join(base,log),output); assert.equal(code,0,output);
}
async function build() {
    const prior = JSON.parse(fs.readFileSync(path.join(root,'research/results/native-reference-lowering-2026-11-10.json')));
    const frozen = path.join(root,'target/research/native-reference-lowering-2026-11-10/after-compiler.exe');
    assert.equal(hash(frozen),prior.compilerSha256,'previous scanning baseline changed');
    fs.copyFileSync(frozen,before);
    fs.copyFileSync(path.join(root,'target/bulk-copy-validation/debug/foster.exe'),after);
    await run([...args,'--build-only'],'build.log');
    const inputs = ['compiler','bytecode','runtime','library'].flatMap(d=>files(path.join(root,d))).filter(f=>/\.(rs|fos)$/.test(f));
    fs.writeFileSync(path.join(base,'provenance.json'),JSON.stringify({baseline:'Previously measured primitive-reference-lowering compiler; predates all read-only alias fixes.',
        beforeCompilerSha256:hash(before),afterCompilerSha256:hash(after),
        sourceHashes:Object.fromEntries(inputs.map(f=>[path.relative(root,f).replaceAll('\\','/'),hash(f)]))},null,2)+'\n');
}
async function measure() {
    const provenance=JSON.parse(fs.readFileSync(path.join(base,'provenance.json')));
    assert.equal(hash(before),provenance.beforeCompilerSha256); assert.equal(hash(after),provenance.afterCompilerSha256);
    for(const [file,expected] of Object.entries(provenance.sourceHashes))assert.equal(hash(path.join(root,file)),expected,file);
    await run([...args,'--skip-build'],'timing.log');
}
async function verify() {
    const deps=path.join(root,'target/bulk-copy-validation/debug/deps');
    const library=fs.readdirSync(deps).filter(n=>/^libfoster-[a-z0-9]+\.rlib$/.test(n))
        .map(n=>path.join(deps,n)).sort((a,b)=>fs.statSync(b).mtimeMs-fs.statSync(a).mtimeMs)[0];
    assert(library,'matching checkout library is required');
    const executable=path.join(base,'verify.exe');
    for(const [command,args] of [['rustc',['--edition=2024',path.join(__dirname,'verify.rs'),
        '--extern',`foster=${library}`,'-L',`dependency=${deps}`,'-L',
        'native=C:/Users/jason/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/windows_x86_64_msvc-0.52.6/lib','-o',executable]],
        [executable,[path.join(base,'consumer'),path.join(base,'after')]]]) {
        const result=cp.spawnSync(command,args,{cwd:root,encoding:'utf8'});
        assert.equal(result.status,0,result.stderr);
    }
    assert.equal(hash(path.join(base,'after/program.obj')),hash(path.join(base,'after/verified-program.obj')));
    console.log('Regenerated current object matches the benchmark object.');
}
async function analyze() {
    const results=JSON.parse(fs.readFileSync(path.join(base,'results.json')));
    assert.equal(results.samples.length,540);
    const comparison=['literal16','integer9','scan256','trimmed_integer'].map(workload=>{
        const get=backend=>results.summary.find(r=>r.workload===workload&&r.backend===backend);
        const before=get('foster-native-before'),after=get('foster-native'),java=get('java');
        return {workload,beforeNs:before.medianNs,afterNs:after.medianNs,javaNs:java.medianNs,
            afterOverJava:after.medianNs/java.medianNs,afterOverBaseline:after.medianNs/before.medianNs};
    });
    const logResults = file => [...fs.readFileSync(path.join(root,'target',file),'utf8').matchAll(/^test result: ok\.[^\r\n]+/gm)].map(m=>m[0]);
    const validation={checkedTimingBatches:540,compilerAndBytecode:logResults('four-issues-core-final.log'),
        nativeRegressions:logResults('four-issues-native-final.log'),
        nativeSuite:logResults('four-issues-native-suite-final.log'),
        documentationTests:logResults('four-issues-documentation-final.log'),
        documentation:fs.readFileSync(path.join(root,'target/four-issues-guide.log'),'utf8').trim().split(/\r?\n/).at(-1)};
    assert.equal(validation.compilerAndBytecode.length,2); assert.equal(validation.nativeRegressions.length,1);
    assert.equal(validation.nativeSuite.length,1); assert.equal(validation.documentationTests.length,1);
    assert(validation.documentation.includes('30 current-compiler guide examples passed in both optimization modes'));
    const pure=JSON.parse(fs.readFileSync(path.join(base,'pure-results.json')));
    assert.equal(hash(path.join(base,'after/program.obj')),hash(path.join(base,'after/verified-program.obj')),
        'regenerated current object differs from the measured object');
    const report={...results,comparison,provenance:JSON.parse(fs.readFileSync(path.join(base,'provenance.json'))),
        validation,pureCallableDiagnostic:pure,codeVerification:{regeneratedCurrentObjectMatches:true,
            objectSha256:hash(path.join(base,'after/program.obj'))},
        implementation:['Symbol uses the existing built-in copy-type classification when selecting borrowed storage.',
            'Reshaping an overlapping incoming group preserves original binding storage for managed arguments and receivers. Inferred partial parameters defer storage selection until the target resolves.',
            'Guarded callable dispatch recognizes reference adapters, reproduces their loads and ownership transfers, and inlines eligible pure scalar bodies while retaining the indirect fallback.',
            'The borrowed generic-identity regression is registered at module scope rather than nested inside an ordinary function.',
            'Immutable iterator snapshots call concrete String.copy or Bytes.copy methods; internal RawBytes keeps its existing immutable move representation.'],
        limitations:['Single Windows AMD64 host, Java 21, repeated ASCII workloads. Nine rotated forks with five checked batches per workload.',
            'Baseline is the previous scanning investigation, before the read-only alias fixes; this does not isolate the four latest fixes from the earlier alias ABI change.',
            'Normal timing excludes correctness tests, compilation and allocation instrumentation.'],
        reproduction:['node research/experiments/alias-storage/compare.cjs build',
            'node research/experiments/alias-storage/pure.cjs build',
            'node research/experiments/alias-storage/compare.cjs verify',
            'node research/experiments/alias-storage/compare.cjs measure',
            'node research/experiments/alias-storage/pure.cjs measure',
            'node research/experiments/alias-storage/compare.cjs analyze']};
    fs.writeFileSync(path.join(root,'research/results/alias-storage-2026-11-11.json'),JSON.stringify(report,null,2)+'\n');
    console.log(JSON.stringify(comparison,null,2));
}
({build,verify,measure,analyze}[process.argv[2]]||(()=>{throw Error('Choose build, verify, measure, or analyze');}))().catch(e=>{console.error(e);process.exitCode=1;});
