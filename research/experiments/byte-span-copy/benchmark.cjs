// Windows runtime comparison. Requires Java 21+ and a current Foster compiler,
// and sibling taker/taker and taker_foster repositories.
const fs=require('node:fs'),path=require('node:path'),os=require('node:os'),crypto=require('node:crypto');
const {spawn}=require('node:child_process');
const {performance}=require('node:perf_hooks');
const assert=require('node:assert/strict');
const options={};
for(let i=2;i<process.argv.length;i++){
 const key=process.argv[i];
 assert(['--native-only','--build-only','--skip-build','--compiler','--before-compiler','--taker','--before-taker','--output','--forks'].includes(key),`unknown option ${key}`);
 if(['--native-only','--build-only','--skip-build'].includes(key))options[key]=true;
 else {assert(process.argv[i+1]&&!process.argv[i+1].startsWith('--'),`missing value for ${key}`);const value=process.argv[++i];if(key==='--forks'){assert(/^\d+$/.test(value)&&Number(value)>=1&&Number(value)<=99,'--forks must be an integer from 1 to 99');options[key]=Number(value);}else options[key]=path.resolve(value);}
}
const repo=path.resolve(__dirname, '../../..'),exe=options['--compiler']||path.join(repo,'target/release/foster.exe');
const output=options['--output']||path.join(repo,'target','research','taker-runtime-'+Date.now());
const taker=options['--taker']||path.resolve(repo,'../taker_foster');
const beforeTaker=options['--before-taker'];
const before=options['--before-compiler']||(beforeTaker?exe:undefined);
const consumer=path.join(output,'consumer'),classes=path.join(output,'classes');
for(const dir of [path.join(consumer,'src'),classes,path.join(output,'before'),path.join(output,'after')])fs.mkdirSync(dir,{recursive:true});
const dependency=path.relative(consumer,taker).replaceAll('\\','/');
fs.writeFileSync(path.join(consumer,'foster.toml'),`[package]\nname = "runtime-benchmark"\n[dependencies]\ntaker = { path = "${dependency}" }\n`);
fs.copyFileSync(path.join(repo,'benchmarks/taker/main.fos'),path.join(consumer,'src/main.fos'));
// A source-library comparison can use the same compiler for both snapshots.
// Keep independent manifests so the baseline never resolves the updated library.
const beforeConsumer=beforeTaker?path.join(output,'consumer-before'):consumer;
if(beforeTaker){
 fs.mkdirSync(path.join(beforeConsumer,'src'),{recursive:true});
 const dependency=path.relative(beforeConsumer,beforeTaker).replaceAll('\\','/');
 fs.writeFileSync(path.join(beforeConsumer,'foster.toml'),`[package]\nname = "runtime-benchmark"\n[dependencies]\ntaker = { path = "${dependency}" }\n`);
 fs.copyFileSync(path.join(repo,'benchmarks/taker/main.fos'),path.join(beforeConsumer,'src/main.fos'));
}

function run(command,args,log,env=process.env){return new Promise((resolve,reject)=>{const start=performance.now();let text='';const child=spawn(command,args,{cwd:repo,env,stdio:['ignore','pipe','pipe']});const timer=setTimeout(()=>child.kill(),180000);child.on('error',reject);child.stdout.on('data',b=>text+=b);child.stderr.on('data',b=>text+=b);child.on('close',code=>{clearTimeout(timer);if(log)fs.writeFileSync(path.join(output,log),text);resolve({code,text,wallMs:performance.now()-start});});});}
function javaFiles(dir){return fs.readdirSync(dir,{withFileTypes:true}).flatMap(e=>e.isDirectory()?javaFiles(path.join(dir,e.name)):e.name.endsWith('.java')?[path.join(dir,e.name)]:[]);}
function fosterFiles(dir){return fs.readdirSync(dir,{withFileTypes:true}).flatMap(e=>e.isDirectory()?fosterFiles(path.join(dir,e.name)):e.name.endsWith('.fos')?[path.join(dir,e.name)]:[]);}
const hash=file=>crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const median=xs=>{const a=[...xs].sort((a,b)=>a-b),i=Math.floor(a.length/2);return a.length%2?a[i]:(a[i-1]+a[i])/2;};
(async()=>{
 console.log('Output:',output);
 const sources=javaFiles(path.resolve(repo,'../taker/taker/src/main/java'));
 let step=options['--skip-build']?{code:0,text:'reusing classes'}:await run('javac',['--release','21','-d',classes,...sources,path.join(repo,'benchmarks/taker/TakerSpeed.java')],'java-build.log');assert.equal(step.code,0,step.text);
 const bytecode=path.join(output,'benchmark.fbc');
 if(!options['--native-only']){step=await run(exe,['build',consumer,'-o',bytecode],'foster-build.log');assert.equal(step.code,0,step.text);}
 const nativeEnv={...process.env,RUSTC:process.env.RUSTC||'C:/Users/jason/.cargo/bin/rustc.exe',FOSTER_NATIVE_CACHE_DIR:process.env.FOSTER_NATIVE_CACHE_DIR||path.join(repo,'target/native-runtime-cache')};
 const native=options['--skip-build']?{code:0,text:'reusing native'}:await run(exe,['build',consumer,'--native','-o',path.join(output,'after','benchmark.exe')],'native-build.log',nativeEnv);
 if(options['--native-only']||before)assert.equal(native.code,0,native.text);
 let previous;
 if(before){previous=options['--skip-build']?{code:0,text:'reusing baseline'}:await run(before,['build',beforeConsumer,'--native','-o',path.join(output,'before','benchmark.exe')],'native-before-build.log',nativeEnv);assert.equal(previous.code,0,previous.text);}
 const inputs=[...sources,...fosterFiles(path.join(taker,'src')),path.join(taker,'foster.toml'),path.join(repo,'benchmarks/taker/main.fos'),path.join(repo,'benchmarks/taker/TakerSpeed.java')];
 const beforeInputs=beforeTaker?[...sources,...fosterFiles(path.join(beforeTaker,'src')),path.join(beforeTaker,'foster.toml'),path.join(repo,'benchmarks/taker/main.fos'),path.join(repo,'benchmarks/taker/TakerSpeed.java')]:undefined;
 const results={timestamp:new Date().toISOString(),cpu:os.cpus()[0].model.trim(),platform:`${os.platform()} ${os.release()} ${os.arch()}`,nativeExeSha256:hash(path.join(output,'after','benchmark.exe')),beforeNativeExeSha256:before?hash(path.join(output,'before','benchmark.exe')):undefined,nativeObjectSha256:hash(path.join(output,'after','program.obj')),beforeNativeObjectSha256:before?hash(path.join(output,'before','program.obj')):undefined,compilerSha256:hash(exe),beforeCompilerSha256:before?hash(before):undefined,sourceHashes:Object.fromEntries(inputs.sort().map(file=>[path.relative(repo,file).replaceAll('\\','/'),hash(file)])),beforeSourceHashes:beforeInputs?Object.fromEntries(beforeInputs.sort().map(file=>[path.relative(repo,file).replaceAll('\\','/'),hash(file)])):undefined,javaVersion:(await run('java',['-version'])).text,nativeBuild:{code:native.code,wallMs:native.wallMs,error:native.text.split(/\r?\n/).filter(l=>l.startsWith('error:')).join('\n')},beforeNativeBuild:previous?{code:previous.code,wallMs:previous.wallMs}:undefined,forks:options['--forks']||3,samples:[]};
 const backends=['java'];if(!options['--native-only'])backends.push('foster-vm');if(before)backends.push('foster-native-before');if(native.code===0)backends.push('foster-native');
 const save=()=>fs.writeFileSync(path.join(output,'results.json'),JSON.stringify(results,null,2)+'\n');
 if(options['--skip-build']){const built=JSON.parse(fs.readFileSync(path.join(output,'build-results.json'),'utf8'));for(const key of ['compilerSha256','beforeCompilerSha256','nativeExeSha256','beforeNativeExeSha256','nativeObjectSha256','beforeNativeObjectSha256'])assert.equal(results[key],built[key],key);assert.deepEqual(results.sourceHashes,built.sourceHashes);results.nativeBuild=built.nativeBuild;results.beforeNativeBuild=built.beforeNativeBuild;}
 if(options['--build-only']){fs.writeFileSync(path.join(output,'build-results.json'),JSON.stringify(results,null,2)+'\n');save();return;}
 for(let fork=0;fork<results.forks;fork++){
  const start=fork%backends.length;const order=[...backends.slice(start),...backends.slice(0,start)];
  for(const backend of order){
   const command=backend==='java'?'java':backend==='foster-vm'?exe:path.join(output,backend==='foster-native-before'?'before':'after','benchmark.exe');
   const args=backend==='java'?['-Xms256m','-Xmx256m','-cp',classes,'TakerSpeed']:backend==='foster-vm'?['run',bytecode]:[];
   const measured=await run(command,args,`${backend}-${fork}.log`);assert.equal(measured.code,0,measured.text);
   const rows=measured.text.split(/\r?\n/).filter(l=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(l)).map(line=>{const [workload,iterations,elapsedNs,checksum]=line.split(',');return {fork,backend,workload,iterations:Number(iterations),elapsedNs:Number(elapsedNs),checksum:Number(checksum),nsPerParse:Number(elapsedNs)/Number(iterations)};});
   assert.equal(rows.length,20,measured.text);
   for(const [workload,expected] of Object.entries({literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789})){
    const batch=rows.filter(r=>r.workload===workload);assert.equal(batch.length,5,workload);
    for(const row of batch){assert(Number.isSafeInteger(row.checksum));assert(row.iterations>0&&row.elapsedNs>0);assert.equal(row.checksum,expected*row.iterations);}
   }
   results.samples.push(...rows);save();
   console.log(JSON.stringify({fork,backend,wallSeconds:measured.wallMs/1000,nsPerParse:Object.fromEntries(['literal16','integer9','scan256','trimmed_integer'].map(w=>[w,median(rows.filter(r=>r.workload===w).map(r=>r.nsPerParse))]))}));
  }
 }
 results.summary=[];
 for(const workload of ['literal16','integer9','scan256','trimmed_integer'])for(const backend of backends){const all=results.samples.filter(s=>s.workload===workload&&s.backend===backend);const forks=Array.from({length:results.forks},(_,i)=>median(all.filter(s=>s.fork===i).map(s=>s.nsPerParse)));results.summary.push({workload,backend,medianNs:median(forks),minForkMedianNs:Math.min(...forks),maxForkMedianNs:Math.max(...forks),forkMedianNs:forks});}
 save();console.log(JSON.stringify(results.summary,null,2));
})().catch(e=>{console.error(e);process.exitCode=1;});
