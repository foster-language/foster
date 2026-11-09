const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),os=require('node:os'),assert=require('node:assert/strict');
const {spawn}=require('node:child_process');
const repo=path.resolve(__dirname,'../../..'),root=path.join(repo,'target/research/inline-aggregates');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const median=a=>{a=[...a].sort((x,y)=>x-y);return a[Math.floor(a.length/2)]};
const run=(exe,args,env=process.env)=>new Promise((resolve,reject)=>{const p=spawn(exe,args,{cwd:repo,env,stdio:['ignore','pipe','pipe']});let output='';const timer=setTimeout(()=>p.kill(),240000);p.stdout.on('data',b=>output+=b);p.stderr.on('data',b=>output+=b);p.on('error',reject);p.on('close',c=>{clearTimeout(timer);c===0?resolve(output):reject(new Error(output))})});
const variants={before:path.join(root,'before-compiler.exe'),after:path.join(root,'compiler.exe')};
const kinds=['micro','taker','actor'];
const source=path.join(repo,'research/experiments/inline-aggregates/main.fos');
const taker=path.resolve(repo,'../taker_foster'),consumer=path.join(root,'consumer');
const files=d=>fs.readdirSync(d,{withFileTypes:true}).flatMap(e=>e.isDirectory()?files(path.join(d,e.name)):e.name.endsWith('.fos')?[path.join(d,e.name)]:[]);
const sources=()=>Object.fromEntries([source,path.join(repo,'benchmarks/taker/main.fos'),path.join(taker,'foster.toml'),...files(path.join(taker,'src'))].sort().map(f=>[path.relative(repo,f).replaceAll('\\','/'),hash(f)]));
(async()=>{
 if(process.argv[2]==='--build'){
  const previous=fs.existsSync(path.join(root,'builds.json'))?JSON.parse(fs.readFileSync(path.join(root,'builds.json'),'utf8')):null;
  fs.mkdirSync(path.join(consumer,'src'),{recursive:true});
  fs.writeFileSync(path.join(consumer,'foster.toml'),`[package]\nname = "inline-aggregates-taker"\n[dependencies]\ntaker = { path = "${path.relative(consumer,taker).replaceAll('\\','/')}" }\n`);
  fs.copyFileSync(path.join(repo,'benchmarks/taker/main.fos'),path.join(consumer,'src/main.fos'));
  const result={timestamp:new Date().toISOString(),cpu:os.cpus()[0].model.trim(),platform:`${os.platform()} ${os.release()} ${os.arch()}`,compilerHashes:Object.fromEntries(Object.entries(variants).map(([k,f])=>[k,hash(f)])),sourceHashes:sources(),builds:[]};
  for(const kind of kinds)for(let build=0;build<2;build++)for(const [variant,compiler] of Object.entries(variants)){
   const prior=previous?.builds.find(b=>b.kind===kind&&b.build===build&&b.variant===variant);
   if(variant==='before'&&prior&&previous.compilerHashes.before===result.compilerHashes.before){assert.deepEqual(previous.sourceHashes,result.sourceHashes);assert.equal(hash(path.join(repo,prior.executable)),prior.executableSha256);result.builds.push(prior);continue;}
   const dir=path.join(root,`${kind}-${variant}-${build}`);fs.mkdirSync(dir,{recursive:true});const exe=path.join(dir,'benchmark.exe');
   const output=await run(compiler,['build',kind==='micro'?source:consumer,'--native','--optimize','-o',exe],{...process.env,RUSTC:path.join(root,'rustc-capture.exe'),FOSTER_RESEARCH_RUSTC:'C:/Users/jason/.cargo/bin/rustc.exe',FOSTER_RESEARCH_ACTOR:kind==='actor'?'1':'0',FOSTER_NATIVE_CACHE_DIR:path.join(repo,'target/research/taker-actor-regression/runtime-cache')});
   fs.writeFileSync(path.join(dir,'build.log'),output);
   const library=fs.readFileSync(path.join(dir,'runtime-library.txt'),'utf8');
   result.builds.push({kind,build,variant,executable:path.relative(repo,exe).replaceAll('\\','/'),executableSha256:hash(exe),objectSha256:hash(path.join(dir,'program.obj')),entrySha256:hash(path.join(dir,'entry-source.rs')),runtimeLibrarySha256:hash(library)});
   fs.writeFileSync(path.join(root,'builds.json'),JSON.stringify(result,null,2)+'\n');console.log(`built ${kind} ${variant} ${build}`);
  }
  assert.equal(new Set(result.builds.map(b=>b.runtimeLibrarySha256)).size,1);
  for(const kind of kinds){assert.equal(new Set(result.builds.filter(b=>b.kind===kind).map(b=>b.entrySha256)).size,1);for(const variant of Object.keys(variants))assert.equal(new Set(result.builds.filter(b=>b.kind===kind&&b.variant===variant).map(b=>b.objectSha256)).size,1);}
  return;
 }
 assert.equal(process.argv[2],'--run');const result=JSON.parse(fs.readFileSync(path.join(root,'builds.json'),'utf8'));assert.deepEqual(result.sourceHashes,sources());for(const [k,f]of Object.entries(variants))assert.equal(result.compilerHashes[k],hash(f));
 result.samples=[];result.processes=[];
 for(const kind of kinds)for(let fork=0;fork<5;fork++)for(const variant of fork%2?['after','before']:['before','after']){
  const artifact=result.builds.find(b=>b.kind===kind&&b.variant===variant&&b.build===0),exe=path.join(repo,artifact.executable);assert.equal(hash(exe),artifact.executableSha256);
  const output=await run(exe,[]);fs.writeFileSync(path.join(path.dirname(exe),`fork-${fork}.log`),output);
  const expected=kind==='micro'?{fresh:43,borrowed:43,scalar:43}:{literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789};
  const rows=output.split(/\r?\n/).filter(l=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(l)).map(l=>{const [workload,n,elapsed,sum]=l.split(',');return {kind,fork,variant,workload,iterations:+n,elapsedNs:+elapsed,checksum:+sum,nsPerIteration:+elapsed/+n}});
  assert.equal(rows.length,Object.keys(expected).length*5);
  for(const [w,e]of Object.entries(expected)){const samples=rows.filter(r=>r.workload===w);assert.equal(samples.length,5);for(const r of samples){assert(r.iterations>0&&r.elapsedNs>0);assert(Number.isSafeInteger(r.checksum));assert.equal(r.checksum,r.iterations*e)}}
  const medians=Object.fromEntries(Object.keys(expected).map(w=>[w,median(rows.filter(r=>r.workload===w).map(r=>r.nsPerIteration))]));
  result.samples.push(...rows);result.processes.push({kind,fork,variant,medians});fs.writeFileSync(path.join(root,'results.json'),JSON.stringify(result,null,2)+'\n');console.log(JSON.stringify({kind,fork,variant,medians}));
 }
 result.summary=[];
 for(const kind of kinds)for(const workload of Object.keys(result.processes.find(p=>p.kind===kind).medians)){
  const samples=v=>result.processes.filter(p=>p.kind===kind&&p.variant===v).map(p=>p.medians[workload]);const before=samples('before'),after=samples('after');
  result.summary.push({kind,workload,beforeNs:median(before),afterNs:median(after),timeChangePercent:100*(median(after)/median(before)-1),beforeProcessMedians:before,afterProcessMedians:after});
 }
 assert.equal(result.samples.length,550);
 result.method={buildsPerVariantPerKind:2,timedBuild:0,forks:5,batchesPerProcess:5,warmupBatches:2,calibrationMinimumNs:100000000,summary:'median of five process medians',order:'alternates before/after by fork',nativeOnly:true};
 fs.writeFileSync(path.join(repo,'research/results/native-inline-aggregates.json'),JSON.stringify(result,null,2)+'\n');fs.writeFileSync(path.join(root,'results.json'),JSON.stringify(result,null,2)+'\n');console.log(JSON.stringify(result.summary,null,2));
})().catch(e=>{console.error(e);process.exitCode=1});
