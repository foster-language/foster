// Build and validate first; collect normal timings without concurrent builds,
// tests or instrumentation. Both Foster compilers compile the same source tree.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process');
const crypto=require('node:crypto'),os=require('node:os'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/call-region-sweep-2026-11-12');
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
    const compiler=path.join(root,'target/bulk-copy-validation/debug/foster.exe');
    for(const v of ['before','after'])fs.copyFileSync(compiler,path.join(base,v+'-compiler.exe'));
    const consumer=path.join(base,'consumer');fs.mkdirSync(path.join(consumer,'src'),{recursive:true});
    const dependency=path.relative(consumer,path.resolve(root,'../taker_foster')).replaceAll('\\','/');
    fs.writeFileSync(path.join(consumer,'foster.toml'),`[package]\nname = "scanner-loop-sweep"\n[dependencies]\ntaker = { path = "${dependency}" }\n`);
    fs.copyFileSync(path.join(__dirname,'sweep.fos'),path.join(consumer,'src/main.fos'));
    await run(compiler,['fmt',path.join(consumer,'src/main.fos'),'--check'],'fmt.log');
    await run(compiler,['check',consumer],'check.log');
    const test=path.join(root,'target/bulk-copy-validation/debug/deps/foster_compiler_native-c919b462cb7895f9.exe');
    env.FOSTER_CALL_REGION_SWEEP_DIR=base;
    await run(test,['native::runtime::managed_result_census::build_call_region_length_sweep','--exact','--ignored','--nocapture'],'ablation-build.log');
    await run(compiler,['build',consumer,'--native','-o',path.join(base,'normal/scanner.exe')],'normal-build.log');
    assert.equal(hash(path.join(base,'after/program.obj')),hash(path.join(base,'normal/program.obj')),'enabled ablation must match the normal latest compiler');
    for(const v of ['before','after'])assert.equal(hash(path.join(base,v,'program.obj')),hash(path.join(base,v,'verified-program.obj')));
    const prior=JSON.parse(fs.readFileSync(path.join(root,'research/results/compiler-architecture-2026-11-11.json')));
    assert.equal(hash(compiler),prior.compilerHashes.after,'latest production compiler changed; rebuild and review provenance');
    const changed=Object.entries(prior.sourceHashes).filter(([f,h])=>/^(compiler|bytecode|runtime|library)\//.test(f)&&hash(path.resolve(root,f))!==h).map(([f])=>f);
    assert.deepEqual(changed,['compiler/native/src/native/managed_result_census.rs'],'only the test-only experiment builder may differ from the latest measured compiler');
    fs.mkdirSync(path.join(base,'classes'),{recursive:true});fs.mkdirSync(path.join(base,'library-classes'),{recursive:true});
    const javaSources=files(path.resolve(root,'../taker/taker/src/main/java')).filter(f=>f.endsWith('.java'));
    await run(javac,['--release','21','-d',path.join(base,'library-classes'),...javaSources],'java-library-build.log');
    const driver=path.join(root,'research/experiments/scanner-deep-dive/ScannerDive.java');
    await run(javac,['--release','21','-cp',path.join(base,'library-classes'),'-d',path.join(base,'classes'),driver],'java-build.log');
    const sources=[...javaSources,...files(path.resolve(root,'../taker_foster/src')),path.join(__dirname,'sweep.fos'),driver];
    const compilerSources=['compiler','bytecode','runtime','library'].flatMap(d=>files(path.join(root,d))).filter(f=>/\.(rs|fos)$/.test(f));
    const provenance={timestamp:new Date().toISOString(),cpu:os.cpus()[0].model,platform:`${os.platform()} ${os.release()} ${os.arch()}`,
        ablation:{before:'call regions disabled',after:'call regions enabled',samePreparedProgram:true,normalObjectMatches:true,revertedWrapperScalarReplacement:false},
        javaVersion:await run(java,['-version']),forks,lengths,
        sourceHashes:Object.fromEntries([...sources,...compilerSources].map(f=>[path.relative(root,f).replaceAll('\\','/'),hash(f)])),
        compilerHashes:Object.fromEntries(['before','after'].map(v=>[v,hash(path.join(base,v+'-compiler.exe'))])),
        artifacts:Object.fromEntries(['before','after'].flatMap(v=>['scanner.exe','program.obj'].map(f=>[v+'/'+f,hash(path.join(base,v,f))])))};
    fs.writeFileSync(path.join(base,'build.json'),JSON.stringify(provenance,null,2)+'\n');
    console.log('Built call-region off/on variants and Java; enabled object matches normal compiler.');
}
async function measure() {
    const built=JSON.parse(fs.readFileSync(path.join(base,'build.json')));
    for(const [f,h] of Object.entries(built.sourceHashes))assert.equal(hash(path.resolve(root,f)),h,f);
    for(const [f,h] of Object.entries(built.artifacts))assert.equal(hash(path.join(base,f)),h,f);
    for(const [v,h] of Object.entries(built.compilerHashes))assert.equal(hash(path.join(base,v+'-compiler.exe')),h,v);
    const result={...built,samples:[]};const backends=['java','before','after'];
    for(let fork=0;fork<forks;fork++)for(let j=0;j<3;j++) {
        const backend=backends[(fork+j)%3];
        const output=await run(backend==='java'?java:path.join(base,backend,'scanner.exe'),
            backend==='java'?['-Xms256m','-Xmx256m','-cp',classpath,'ScannerDive']:[],backend+'-'+fork+'.log');
        const rows=output.split(/\r?\n/).filter(line=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(line)).map(line=>{
            const [workload,n,elapsed,sum]=line.split(',');const length=+workload.match(/_(\d+)$/)[1];
            assert(lengths.includes(length));assert(+n>0&&+elapsed>0&&Number.isSafeInteger(+sum));assert.equal(+sum,+n*length);
            return {backend,fork,workload,iterations:+n,elapsedNs:+elapsed,checksum:+sum,nsPerParse:+elapsed/+n};
        });
        assert.equal(rows.length,backend==='java'?120:160);
        assert.equal(new Set(rows.map(row=>row.workload)).size,backend==='java'?24:32);
        result.samples.push(...rows);fs.writeFileSync(path.join(base,'results.json'),JSON.stringify(result,null,2)+'\n');
        console.log(JSON.stringify({fork,backend,fullText256:median(rows.filter(row=>row.workload==='full_text_256').map(row=>row.nsPerParse))}));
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
