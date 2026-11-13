// Normal timings run only after builds/tests finish. Frozen baseline uses the
// preceding fixed compiler, with precise cleanup summaries and no wrapper scalars.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process');
const crypto=require('node:crypto'),os=require('node:os'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-cursor-2026-11-12');
const old=path.join(root,'target/research/scanner-regression-2026-11-12');
const javaHome=process.env.SCANNER_JAVA_HOME||'C:/Program Files/Java/jdk-21';
const java=path.join(javaHome,'bin/java.exe'),javac=path.join(javaHome,'bin/javac.exe');
const classpath=[path.join(base,'classes'),path.join(base,'library-classes')].join(path.delimiter);
const lengths=[1,16,256,4096],forks=7;
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const files=d=>fs.readdirSync(d,{withFileTypes:true}).flatMap(e=>e.isDirectory()?files(path.join(d,e.name)):[path.join(d,e.name)]);
const median=xs=>{const a=[...xs].sort((a,b)=>a-b),i=Math.floor(a.length/2);return a.length%2?a[i]:(a[i-1]+a[i])/2;};
const env={...process.env,RUSTC:path.join(root,'target/research/scanner-deep-dive-2026-11-10/capture.exe'),
    FOSTER_RESEARCH_RUSTC:'C:/Users/jason/.cargo/bin/rustc.exe',FOSTER_RESEARCH_ACTOR:'0',
    FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')};
async function run(command,args,log) {
    const child=cp.spawn(command,args,{cwd:root,env,stdio:['ignore','pipe','pipe']});let output='';
    child.stdout.on('data',x=>output+=x);child.stderr.on('data',x=>output+=x);
    const status=await new Promise((resolve,reject)=>{child.on('error',reject);child.on('close',resolve);});
    if(log)fs.writeFileSync(path.join(base,log),output);assert.equal(status,0,output);return output;
}
async function build() {
    fs.mkdirSync(base,{recursive:true});
    const previous=JSON.parse(fs.readFileSync(path.join(root,'research/results/scanner-regression-2026-11-12.json')));
    const allowed=new Set(['../taker_foster/src/chars.fos','../taker_foster/src/taker.fos','../taker_foster/src/main.fos','library/core/string.fos','compiler/native/src/native/references_test.rs','compiler/native/src/native/inference/instructions.rs','compiler/native/src/native/call_regions.rs','compiler/native/src/native/call_regions_test.rs']);
    const changedSources=[];
    for(const [file,h] of Object.entries(previous.sourceHashes))if(hash(path.resolve(root,file))!==h){assert(allowed.has(file),'Unexpected baseline source change: '+file);changedSources.push(file);}
    fs.mkdirSync(path.join(base,'before'),{recursive:true});fs.mkdirSync(path.join(base,'after'),{recursive:true});
    for(const file of ['scanner.exe','program.obj','entry-source.rs','runtime-library.txt'])fs.copyFileSync(path.join(old,'after',file),path.join(base,'before',file));
    assert.equal(hash(path.join(base,'before/program.obj')),previous.artifacts['after/program.obj']);
    assert.equal(hash(path.join(base,'before/scanner.exe')),previous.artifacts['after/scanner.exe']);
    fs.copyFileSync(path.join(root,'target/bulk-copy-validation/debug/foster.exe'),path.join(base,'after-compiler.exe'));
    const consumer=path.join(base,'consumer');fs.mkdirSync(path.join(consumer,'src'),{recursive:true});
    fs.copyFileSync(path.join(root,'research/experiments/scanner-regression/sweep.fos'),path.join(consumer,'src/main.fos'));
    fs.writeFileSync(path.join(consumer,'foster.toml'),'[package]\nname = "scanner-loop-sweep"\n[dependencies]\ntaker = { path = "../../../../../taker_foster" }\n');
    assert.equal(hash(path.join(consumer,'src/main.fos')),previous.sourceHashes['research/experiments/scanner-regression/sweep.fos']);
    await run(path.join(base,'after-compiler.exe'),['check',consumer],'after-check.log');
    await run(path.join(base,'after-compiler.exe'),['build',consumer,'--native','-o',path.join(base,'after/scanner.exe')],'after-build.log');
    fs.mkdirSync(path.join(base,'classes'),{recursive:true});fs.mkdirSync(path.join(base,'library-classes'),{recursive:true});
    const javaSources=files(path.resolve(root,'../taker/taker/src/main/java')).filter(f=>f.endsWith('.java'));
    const driver=path.join(root,'research/experiments/scanner-deep-dive/ScannerDive.java');
    for(const f of [...javaSources,driver])assert.equal(hash(f),previous.sourceHashes[path.relative(root,f).replaceAll('\\','/')]);
    await run(javac,['--release','21','-d',path.join(base,'library-classes'),...javaSources],'java-library-build.log');
    await run(javac,['--release','21','-cp',path.join(base,'library-classes'),'-d',path.join(base,'classes'),driver],'java-build.log');
    const sources=[...javaSources,...files(path.resolve(root,'../taker_foster/src')),path.join(consumer,'src/main.fos'),driver,
        path.join(root,'tests/fixtures/programs/native_scalar_prefix.fos'),path.join(root,'tests/runtime/core_host.rs')];
    const compilerSources=['compiler','bytecode','runtime','library'].flatMap(d=>files(path.join(root,d))).filter(f=>/\.(rs|fos)$/.test(f));
    const provenance={timestamp:new Date().toISOString(),cpu:os.cpus()[0].model,platform:`${os.platform()} ${os.release()} ${os.arch()}`,
        javaVersion:await run(java,['-version']),forks,lengths,baselineReport:'research/results/scanner-regression-2026-11-12.json',
        baselineReportSha256:hash(path.join(root,'research/results/scanner-regression-2026-11-12.json')),
        changedBaselineSources:changedSources,
        sourceHashes:Object.fromEntries([...sources,...compilerSources].map(f=>[path.relative(root,f).replaceAll('\\','/'),hash(f)])),
        compilerSha256:hash(path.join(base,'after-compiler.exe')),
        artifacts:Object.fromEntries(['before','after'].flatMap(v=>['scanner.exe','program.obj'].map(f=>[v+'/'+f,hash(path.join(base,v,f))]))),
        scalarReplacement:'Reverted managed Input/Matched/ParseResult scalar replacement remains absent. Production Rust changes canonicalize String constructor types and preserve their existing call-region eligibility through the same managed layout; storage, ownership and escape proofs are unchanged.'};
    fs.writeFileSync(path.join(base,'build.json'),JSON.stringify(provenance,null,2)+'\n');
    console.log('Prepared fixed baseline, cursor optimization and Java.');
}
async function measure() {
    const built=JSON.parse(fs.readFileSync(path.join(base,'build.json')));
    for(const [f,h] of Object.entries(built.sourceHashes))assert.equal(hash(path.resolve(root,f)),h,f);
    for(const [f,h] of Object.entries(built.artifacts))assert.equal(hash(path.join(base,f)),h,f);
    assert.equal(hash(path.join(base,'after-compiler.exe')),built.compilerSha256);
    const result={...built,samples:[]};const backends=['java','before','after'];
    for(let fork=0;fork<forks;fork++)for(let j=0;j<backends.length;j++) {
        const backend=backends[(fork+j)%backends.length];
        const output=await run(backend==='java'?java:path.join(base,backend,'scanner.exe'),
            backend==='java'?['-Xms256m','-Xmx256m','-cp',classpath,'ScannerDive']:[],backend+'-'+fork+'.log');
        const rows=output.split(/\r?\n/).filter(line=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(line)).map(line=>{
            const [workload,n,elapsed,sum]=line.split(',');const length=+workload.match(/_(\d+)$/)[1];
            assert(lengths.includes(length));assert(+n>0&&+elapsed>0&&Number.isSafeInteger(+sum));assert.equal(+sum,+n*length);
            return {backend,fork,workload,iterations:+n,elapsedNs:+elapsed,checksum:+sum,nsPerParse:+elapsed/+n};
        });
        assert.equal(rows.length,backend==='java'?120:160);
        result.samples.push(...rows);fs.writeFileSync(path.join(base,'results.json'),JSON.stringify(result,null,2)+'\n');
        console.log(JSON.stringify({fork,backend,fullText1:median(rows.filter(row=>row.workload==='full_text_1').map(row=>row.nsPerParse)),fullText4096:median(rows.filter(row=>row.workload==='full_text_4096').map(row=>row.nsPerParse))}));
    }
    result.summary=[];
    for(const backend of backends)for(const workload of new Set(result.samples.filter(r=>r.backend===backend).map(r=>r.workload))) {
        const forkMedians=Array.from({length:forks},(_,fork)=>median(result.samples.filter(r=>r.backend===backend&&r.workload===workload&&r.fork===fork).map(r=>r.nsPerParse)));
        result.summary.push({backend,workload,medianNs:median(forkMedians),forkMedians});
    }
    fs.writeFileSync(path.join(base,'results.json'),JSON.stringify(result,null,2)+'\n');
    console.log(JSON.stringify(result.summary.filter(r=>r.workload.startsWith('full_text_')),null,2));
}
({build,measure}[process.argv[2]]||(()=>{throw Error('Choose build or measure');}))().catch(e=>{console.error(e);process.exitCode=1;});
