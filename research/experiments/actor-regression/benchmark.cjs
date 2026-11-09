// Native paired comparison with independent builds as well as process forks.
const fs = require('node:fs'), path = require('node:path'), os = require('node:os'), crypto = require('node:crypto');
const {spawn} = require('node:child_process'), assert = require('node:assert/strict');
const repo = path.resolve(__dirname, '../../..'), root = path.join(repo, 'target/research/taker-actor-regression');
const action = process.argv[2]; assert(['--build-only', '--rebuild-after', '--add-control', '--run-only'].includes(action));
const hash = f => crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const median = xs => { const a = [...xs].sort((a,b)=>a-b), i = Math.floor(a.length/2); return a.length%2 ? a[i] : (a[i-1]+a[i])/2; };
const run = (exe, args, env = process.env) => new Promise((resolve, reject) => {
  const child = spawn(exe, args, {cwd:repo, env, stdio:['ignore','pipe','pipe']}); let text = '';
  const timer = setTimeout(()=>child.kill(), 180000);
  child.stdout.on('data', b=>text+=b); child.stderr.on('data', b=>text+=b);
  child.on('error', reject); child.on('close', code=>{clearTimeout(timer); assert.equal(code,0,text); resolve(text);});
});
const compilers = {preActor:path.join(root,'pre-actor-compiler.exe'), before:path.join(root,'before-compiler.exe'), after:path.join(root,'compiler.exe')};
const consumer = path.join(root,'consumer'), taker = path.resolve(repo,'../taker_foster');
const files = dir => fs.readdirSync(dir,{withFileTypes:true}).flatMap(e=>e.isDirectory()?files(path.join(dir,e.name)):e.name.endsWith('.fos')?[path.join(dir,e.name)]:[]);
const sources = () => Object.fromEntries([...files(path.join(taker,'src')),path.join(taker,'foster.toml'),path.join(repo,'benchmarks/taker/main.fos')].sort().map(f=>[path.relative(repo,f).replaceAll('\\','/'),hash(f)]));
(async()=>{
  if(action !== '--run-only') {
    const previous = action === '--build-only' ? null : JSON.parse(fs.readFileSync(path.join(root,'builds.json'),'utf8'));
    if(previous) { assert.deepEqual(previous.sourceHashes,sources()); assert.equal(previous.compilerHashes.before,hash(compilers.before)); }
    fs.mkdirSync(path.join(consumer,'src'),{recursive:true});
    fs.writeFileSync(path.join(consumer,'foster.toml'),`[package]\nname = "runtime-benchmark"\n[dependencies]\ntaker = { path = "${path.relative(consumer,taker).replaceAll('\\','/')}" }\n`);
    fs.copyFileSync(path.join(repo,'benchmarks/taker/main.fos'),path.join(consumer,'src/main.fos'));
    const result = {timestamp:new Date().toISOString(),baselineBuildsReused:!!previous,baselineBuildTimestamp:previous?.timestamp,cpu:os.cpus()[0].model.trim(),platform:`${os.platform()} ${os.release()} ${os.arch()}`,compilerHashes:Object.fromEntries(Object.entries(compilers).map(([k,f])=>[k,hash(f)])),sourceHashes:sources(),builds:[]};
    for(const mode of ['ordinary','actor']) for(let build=0;build<3;build++) for(const backend of Object.keys(compilers)) {
      const artifact=previous?.builds.find(b=>b.mode===mode&&b.build===build&&b.backend===backend);
      if(artifact && (backend!=='after' || action==='--add-control')) {
        assert.equal(previous.compilerHashes[backend],result.compilerHashes[backend]);
        assert.equal(hash(path.join(repo,artifact.executable)),artifact.executableSha256);
        result.builds.push(artifact); continue;
      }
      const directory = path.join(root, `${mode}-${backend}-${build}`); fs.mkdirSync(directory,{recursive:true});
      const executable = path.join(directory,'benchmark.exe');
      const env = {...process.env,RUSTC:path.join(root,'rustc-capture.exe'),FOSTER_RESEARCH_RUSTC:'C:/Users/jason/.cargo/bin/rustc.exe',FOSTER_RESEARCH_ACTOR:mode==='actor'?'1':'0',FOSTER_NATIVE_CACHE_DIR:path.join(root,'runtime-cache')};
      const output = await run(compilers[backend],['build',consumer,'--native','--optimize','-o',executable],env);
      fs.writeFileSync(path.join(directory,'build.log'),output);
      const library = fs.readFileSync(path.join(directory,'runtime-library.txt'),'utf8');
      result.builds.push({mode,build,backend,executable:path.relative(repo,executable).replaceAll('\\','/'),executableSha256:hash(executable),objectSha256:hash(path.join(directory,'program.obj')),entrySha256:hash(path.join(directory,'entry-source.rs')),runtimeLibrarySha256:hash(library)});
      fs.writeFileSync(path.join(root,'builds.json'),JSON.stringify(result,null,2)+'\n'); console.log(`built ${mode} ${backend} ${build}`);
    }
    assert.equal(new Set(result.builds.filter(b=>b.backend!=='preActor').map(b=>b.runtimeLibrarySha256)).size,1,'actor-specialized runtime must be identical');
    assert.equal(new Set(result.builds.filter(b=>b.backend==='preActor').map(b=>b.runtimeLibrarySha256)).size,1,'control runtime must be identical');
    for(const mode of ['ordinary','actor']) assert.equal(new Set(result.builds.filter(b=>b.mode===mode).map(b=>b.entrySha256)).size,1,'entry must be identical');
    assert.equal(new Set(result.builds.filter(b=>b.backend==='after').map(b=>b.objectSha256)).size,1,'fixed objects must be identical across builds and modes');
    for(const backend of ['preActor','before']) assert(new Set(result.builds.filter(b=>b.backend===backend).map(b=>b.objectSha256)).size>1,'baseline must reproduce build variability');
    fs.writeFileSync(path.join(root,'builds.json'),JSON.stringify(result,null,2)+'\n');
    return;
  }
  const result = JSON.parse(fs.readFileSync(path.join(root,'builds.json'),'utf8'));
  assert.equal(result.builds.length,18); assert.deepEqual(result.sourceHashes,sources());
  for(const [k,f] of Object.entries(compilers)) assert.equal(result.compilerHashes[k],hash(f));
  result.samples=[]; result.processes=[];
  const expected={literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789};
  for(const mode of ['ordinary','actor']) for(let fork=0;fork<3;fork++) for(let build=0;build<3;build++) {
    const backends=Object.keys(compilers),offset=(fork+build)%backends.length;
    for(const backend of [...backends.slice(offset),...backends.slice(0,offset)]) {
      const artifact=result.builds.find(b=>b.mode===mode&&b.build===build&&b.backend===backend), executable=path.join(repo,artifact.executable);
      assert.equal(hash(executable),artifact.executableSha256);
      const output=await run(executable,[]); fs.writeFileSync(path.join(path.dirname(executable),`fork-${fork}.log`),output);
      const rows=output.split(/\r?\n/).filter(l=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(l)).map(line=>{
        const [workload,iterations,elapsedNs,checksum]=line.split(',');
        return {mode,build,fork,backend,workload,iterations:+iterations,elapsedNs:+elapsedNs,checksum:+checksum,nsPerParse:+elapsedNs/+iterations};
      });
      assert.equal(rows.length,20);
      for(const [w,n] of Object.entries(expected)) { const batch=rows.filter(r=>r.workload===w);assert.equal(batch.length,5);for(const r of batch){assert(Number.isSafeInteger(r.checksum));assert(r.iterations>0&&r.elapsedNs>0);assert.equal(r.checksum,r.iterations*n);}}
      const medians=Object.fromEntries(Object.keys(expected).map(w=>[w,median(rows.filter(r=>r.workload===w).map(r=>r.nsPerParse))]));
      result.samples.push(...rows); result.processes.push({mode,build,fork,backend,medians});
      fs.writeFileSync(path.join(root,'results.json'),JSON.stringify(result,null,2)+'\n'); console.log(JSON.stringify({mode,build,fork,backend,medians}));
    }
  }
  result.summary=[];
  for(const mode of ['ordinary','actor']) for(const workload of Object.keys(expected)) for(const backend of Object.keys(compilers)) {
    const processMedians=result.processes.filter(p=>p.mode===mode&&p.backend===backend).map(p=>p.medians[workload]);
    const buildMedians=Array.from({length:3},(_,i)=>median(result.processes.filter(p=>p.mode===mode&&p.backend===backend&&p.build===i).map(p=>p.medians[workload])));
    result.summary.push({mode,workload,backend,medianNs:median(buildMedians),buildMedians,processMedians,minProcessMedianNs:Math.min(...processMedians),maxProcessMedianNs:Math.max(...processMedians)});
  }
  assert.equal(result.samples.length,1080);
  fs.writeFileSync(path.join(root,'results.json'),JSON.stringify(result,null,2)+'\n'); console.log(JSON.stringify(result.summary,null,2));
})().catch(e=>{console.error(e);process.exitCode=1;});
