// Four-way comparison: Java, pre-alias historical reference, alias-correct
// baseline, and guarded SSA snapshots with outlined ABI adaptation.
// Finish checks before measuring.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process');
const crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-alias-recovery-2026-11-11');
fs.mkdirSync(base,{recursive:true});
const before=path.join(base,'before-compiler.exe'),after=path.join(base,'after-compiler.exe');
const reference=path.join(base,'reference-compiler.exe');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const files=d=>fs.readdirSync(d,{withFileTypes:true}).flatMap(e=>e.isDirectory()?files(path.join(d,e.name)):[path.join(d,e.name)]);
const median=xs=>{const a=[...xs].sort((a,b)=>a-b),i=Math.floor(a.length/2);return a.length%2?a[i]:(a[i-1]+a[i])/2;};
const expected={literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789};
const env={...process.env,PATH:'C:/Program Files/Java/jdk-21/bin;'+process.env.PATH,
    RUSTC:path.join(root,'target/research/scanner-deep-dive-2026-11-10/capture.exe'),
    FOSTER_RESEARCH_RUSTC:'C:/Users/jason/.cargo/bin/rustc.exe',FOSTER_RESEARCH_ACTOR:'0',
    FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')};
async function run(command,args,log) {
    const child=cp.spawn(command,args,{cwd:root,env,stdio:['ignore','pipe','pipe']});let output='';
    child.stdout.on('data',x=>output+=x);child.stderr.on('data',x=>output+=x);
    const code=await new Promise((resolve,reject)=>{child.on('error',reject);child.on('close',resolve);});
    if(log)fs.writeFileSync(path.join(base,log),output);assert.equal(code,0,output);return output;
}
async function build() {
    const prior=JSON.parse(fs.readFileSync(path.join(root,'research/results/alias-storage-2026-11-11.json')));
    assert.equal(hash(before),prior.compilerSha256,'alias-correct baseline changed');
    fs.copyFileSync(path.join(root,'target/bulk-copy-validation/debug/foster.exe'),after);
    fs.copyFileSync(path.join(root,'target/research/alias-storage-2026-11-11/before-compiler.exe'),reference);
    assert.equal(hash(reference),prior.beforeCompilerSha256,'historical reference changed');
    await run('node',['research/experiments/callable-specialization/benchmark.cjs','--native-only',
        '--compiler',after,'--before-compiler',before,'--output',base,'--build-only'],'build.log');
    fs.mkdirSync(path.join(base,'reference'),{recursive:true});
    await run(reference,['build',path.join(base,'consumer'),'--native','-o',path.join(base,'reference/benchmark.exe')],'reference-build.log');
    const inputs=['compiler','bytecode','runtime','library'].flatMap(d=>files(path.join(root,d))).filter(f=>/\.(rs|fos)$/.test(f));
    const provenance={beforeCompilerSha256:hash(before),afterCompilerSha256:hash(after),referenceCompilerSha256:hash(reference),
        sourceHashes:Object.fromEntries(inputs.map(f=>[path.relative(root,f).replaceAll('\\','/'),hash(f)])),
        nativeHashes:Object.fromEntries(['before','after','reference'].flatMap(v=>['benchmark.exe','program.obj'].map(f=>[v+'/'+f,hash(path.join(base,v,f))])))};
    fs.writeFileSync(path.join(base,'provenance.json'),JSON.stringify(provenance,null,2)+'\n');
    console.log('Built all three native variants and Java.');
}
function checkProvenance() {
    const p=JSON.parse(fs.readFileSync(path.join(base,'provenance.json')));
    for(const [file,value] of Object.entries(p.sourceHashes))assert.equal(hash(path.join(root,file)),value,file);
    for(const [file,value] of Object.entries(p.nativeHashes))assert.equal(hash(path.join(base,file)),value,file);
    for(const [file,key] of [[before,'beforeCompilerSha256'],[after,'afterCompilerSha256'],[reference,'referenceCompilerSha256']])assert.equal(hash(file),p[key]);
    return p;
}
async function measure() {
    const provenance=checkProvenance(),built=JSON.parse(fs.readFileSync(path.join(base,'build-results.json')));
    const results={...built,timestamp:new Date().toISOString(),provenance,forks:12,samples:[]};
    const backends=['java','reference','before','after'];
    for(let fork=0;fork<results.forks;fork++)for(let j=0;j<backends.length;j++) {
        const backend=backends[(fork+j)%backends.length];
        const output=await run(backend==='java'?'java':path.join(base,backend,'benchmark.exe'),
            backend==='java'?['-Xms256m','-Xmx256m','-cp',path.join(base,'classes'),'TakerSpeed']:[],backend+'-'+fork+'.log');
        const rows=output.split(/\r?\n/).filter(l=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(l)).map(l=>{
            const [workload,n,elapsed,sum]=l.split(',');return {fork,backend,workload,iterations:+n,elapsedNs:+elapsed,checksum:+sum,nsPerParse:+elapsed/+n};
        });
        assert.equal(rows.length,20,output);
        for(const [workload,value] of Object.entries(expected)) {
            const batch=rows.filter(r=>r.workload===workload);assert.equal(batch.length,5);
            for(const r of batch){assert(Number.isSafeInteger(r.checksum));assert(r.iterations>0&&r.elapsedNs>0);assert.equal(r.checksum,r.iterations*value);}
        }
        results.samples.push(...rows);
        fs.writeFileSync(path.join(base,'results.json'),JSON.stringify(results,null,2)+'\n');
        console.log(JSON.stringify({fork,backend,scan256Ns:median(rows.filter(r=>r.workload==='scan256').map(r=>r.nsPerParse))}));
    }
    results.summary=[];
    for(const workload of Object.keys(expected))for(const backend of backends) {
        const forks=Array.from({length:results.forks},(_,f)=>median(results.samples.filter(s=>s.workload===workload&&s.backend===backend&&s.fork===f).map(s=>s.nsPerParse)));
        results.summary.push({workload,backend,medianNs:median(forks),minForkMedianNs:Math.min(...forks),maxForkMedianNs:Math.max(...forks),forkMedianNs:forks});
    }
    fs.writeFileSync(path.join(base,'results.json'),JSON.stringify(results,null,2)+'\n');
}
async function verify() {
    const deps=path.join(root,'target/bulk-copy-validation/debug/deps');
    const library=fs.readdirSync(deps).filter(n=>/^libfoster-[a-z0-9]+\.rlib$/.test(n)).map(n=>path.join(deps,n)).sort((a,b)=>fs.statSync(b).mtimeMs-fs.statSync(a).mtimeMs)[0];
    const exe=path.join(base,'after-analysis.exe');
    await run('rustc',['--edition=2024',path.join(__dirname,'native_analysis.rs'),'--extern',`foster=${library}`,
        '-L',`dependency=${deps}`,'-L','native=C:/Users/jason/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/windows_x86_64_msvc-0.52.6/lib','-o',exe],'analysis-build.log');
    await run(exe,[path.join(base,'consumer'),path.join(base,'after')],'analysis.log');
    assert.equal(hash(path.join(base,'after/program.obj')),hash(path.join(base,'after/verified-program.obj')));
    const prior=path.join(root,'target/research/alias-storage-2026-11-11');
    // The retained analyzer was built before this optimization from the same sources.
    await run(path.join(base,'before-analysis.exe'),[path.join(base,'consumer'),path.join(base,'before')],'before-analysis.log');
    assert.equal(hash(path.join(base,'before/program.obj')),hash(path.join(base,'before/verified-program.obj')));
    console.log('Both analyzed native objects match the timed objects.');
}
async function report() {
    const r=JSON.parse(fs.readFileSync(path.join(base,'results.json')));assert.equal(r.samples.length,960);checkProvenance();
    r.comparison=Object.keys(expected).map(workload=>{
        const get=b=>r.summary.find(x=>x.backend===b&&x.workload===workload).medianNs;
        return {workload,referenceNs:get('reference'),beforeNs:get('before'),afterNs:get('after'),javaNs:get('java'),
            timeReduction:1-get('after')/get('before'),afterOverReference:get('after')/get('reference'),afterOverJava:get('after')/get('java')};
    });
    const logResults=file=>[...fs.readFileSync(path.join(root,'target',file),'utf8').matchAll(/^test result: ok\.[^\r\n]+/gm)].map(m=>m[0]);
    const suite=fs.readFileSync(path.join(root,'target/scanner-recovery-native-suite.log'),'utf8');
    const targeted=fs.readFileSync(path.join(root,'target/scanner-recovery-callable-regressions.log'),'utf8');
    const statuses=new Map();
    for(const log of [suite,targeted]) for(const match of log.matchAll(/^test (\S+) \.\.\. (ok|FAILED|ignored)/gm)) statuses.set(match[1],match[2]);
    assert([...statuses.values()].every(status=>status!=='FAILED'));
    assert.equal([...statuses.values()].filter(status=>status==='ok').length,157);
    assert.equal([...statuses.values()].filter(status=>status==='ignored').length,3);
    assert.equal(logResults('scanner-recovery-callable-regressions.log').length,1);
    r.validation={nativeSuite:{passed:157,failed:0,ignored:3,
        method:'Full native suite plus rerun of both callable tests after adapting the structural fallback assertion to the outlined helper and adding the mixed borrowed-result regression.',
        structuralAssertionUpdate:'The original assertion required call_indirect inside apply. It now verifies an indirect call either there or in its imported snapshot helper; executable cleanup and poll-count checks are unchanged.',
        targetedSummary:logResults('scanner-recovery-callable-regressions.log')},
        documentation:logResults('scanner-recovery-documentation.log'),checkedBatches:r.samples.length};
    assert.equal(r.validation.documentation.length,1);
    r.codeVerification=['before','after'].map(v=>{assert.equal(hash(path.join(base,v,'program.obj')),hash(path.join(base,v,'verified-program.obj')));return {variant:v,objectSha256:hash(path.join(base,v,'program.obj')),regeneratedObjectMatches:true};});
    r.implementation='Preserve scalar snapshot eligibility from the existing logical callable contract in explicit native metadata. Give only these POD snapshots private SSA identities; guarded by-value targets consume SSA directly. Outline reference ABI materialization and indirect invocation into a small fallback helper, preserving the environment/ordinary argument positions before the additional code pointer. This prevents loop-hoisted stack addresses and register pressure in the caller. Reference-typed contracts and pointer-valued inputs still forward original storage. Original call-completion failure boundaries, descriptor/code guards, ownership actions, and polls remain; no memory access is marked readonly/invariant.';
    r.codeEvidence=JSON.parse(fs.readFileSync(path.join(base,'code-evidence.json')));
    const census=JSON.parse(fs.readFileSync(path.join(base,'census.json')));
    for(const c of census.results) {
        assert(c.allocationLedgerBalanced);
        assert.equal(c.objectSha256,hash(path.join(base,c.variant,'program.obj')));
    }
    for(const workload of Object.keys(expected)) {
        const counters=census.results.map(c=>c.summary.find(s=>s.workload===workload).perParse);
        for(const key of ['copyCalls','copiedBytes','frees']) assert(counters.every(c=>c[key]===counters[0][key]));
        for(const key of ['allocations','allocatedBytes']) assert(counters.every(c=>Math.abs(c[key]-counters[0][key])<0.02));
    }
    r.allocationCensus={...census,diagnosticOnly:true,elapsedTimesExcluded:true};
    const initial=JSON.parse(fs.readFileSync(path.join(base,'initial-private-homes/report.json')));
    r.ablation={privateHomesOnly:{comparison:initial.comparison.find(c=>c.workload==='scan256'),
        forks:initial.forks,compilerSha256:initial.provenance.afterCompilerSha256,
        conclusion:'Private homes alone recovered part of the loss. SSA forwarding plus outlining the address-taking fallback was required to recover the remaining stack/register overhead.'}};
    const scan=r.comparison.find(c=>c.workload==='scan256');
    r.recovery={historicalRegression:scan.beforeNs/scan.referenceNs-1,
        currentVersusHistorical:scan.afterNs/scan.referenceNs-1,
        lostTimeRecovered:(scan.beforeNs-scan.afterNs)/(scan.beforeNs-scan.referenceNs)};
    r.limitations=['Single Windows AMD64 host and Java 21. Repeated ASCII inputs with result checksums; Unicode throughput parity is not claimed.',
        'Historical reference predates alias-correctness fixes and is used only to judge recovered performance. Before and after both preserve current aliasing semantics.',
        'Twelve forks rotate four backends, with five checked batches per workload. Builds, verification and correctness tests finish before normal timing.'];
    r.reproduction=['node research/experiments/scanner-alias-recovery/compare.cjs build','node research/experiments/scanner-alias-recovery/compare.cjs verify',
        'node research/experiments/scanner-alias-recovery/compare.cjs measure',
        'node research/experiments/scanner-alias-recovery/census.cjs',
        'node research/experiments/scanner-alias-recovery/compare.cjs report'];
    fs.writeFileSync(path.join(root,'research/results/scanner-alias-recovery-2026-11-11.json'),JSON.stringify(r,null,2)+'\n');
    console.log(JSON.stringify(r.comparison,null,2));
}
({build,verify,measure,report}[process.argv[2]]||(()=>{throw Error('Choose build, verify, measure, or report');}))().catch(e=>{console.error(e);process.exitCode=1;});
