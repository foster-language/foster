const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const repo=path.resolve(__dirname,'../../..'),root=path.join(repo,'target/research/taker-actor-regression');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const result=JSON.parse(fs.readFileSync(path.join(root,'results.json'),'utf8'));
for(const build of result.builds){
 const object=fs.readFileSync(path.join(repo,path.dirname(build.executable),'program.obj'));
 assert.equal(hash(path.join(repo,path.dirname(build.executable),'program.obj')),build.objectSha256);
 build.objectBytes=object.length;
 for(let i=0;i<object.readUInt16LE(2);i++){
  const section=20+object.readUInt16LE(16)+40*i;
  if(object.toString('ascii',section,section+8).replace(/\0/g,'')==='.text')build.nativeTextBytes=object.readUInt32LE(section+16);
 }
 assert(build.nativeTextBytes>0);
 if(build.backend==='after'){
  let functions=0;const table=object.readUInt32LE(8),count=object.readUInt32LE(12);
  for(let i=0;i<count;){const symbol=table+18*i,section=object.readInt16LE(symbol+12),type=object.readUInt16LE(symbol+14);
   if(section>0&&(type&0x30)===0x20){assert.equal(object.readUInt32LE(symbol+8)%16,0,'unaligned function');functions++;}
   i+=1+object.readUInt8(symbol+17);
  }
  assert(functions>0);build.alignedFunctionSymbols=functions;
 }
}
assert.equal(result.samples.length,1080);assert.equal(result.processes.length,54);assert.equal(result.summary.length,24);
assert.equal(result.compilerHashes.preActor,'713cb65c1da67995e1babf948bcd8bba4c4cab8c1a790b80670f27ebfef41b8e');
assert.equal(result.compilerHashes.before,'c1221c24aae4266d3b1461973293f5d311f36ddc15963d5733acf8fb590a7058');
assert.equal(result.compilerHashes.after,hash(path.join(root,'compiler.exe')));
assert.equal(new Set(result.builds.filter(b=>b.backend!=='preActor').map(b=>b.runtimeLibrarySha256)).size,1);
const old=JSON.parse(fs.readFileSync(path.join(repo,'research/results/taker-actor-budget.json'),'utf8'));
const files=['compiler/native/src/native/legalize/function.rs','compiler/native/src/native/program.rs','compiler/native/src/native/operations.rs','compiler/native/src/native/cleanup.rs','compiler/native/src/native/physical.rs','compiler/native/src/native/boundary_tests.rs','compiler/native/src/native/runtime.rs','runtime/src/host.rs','runtime/src/poll_state.rs','bytecode/src/native/abi.rs','tests/fixtures/programs/native_poll_order.fos','research/experiments/actor-regression/rustc_capture.rs','research/experiments/actor-regression/benchmark.cjs'];
result.implementationHashes=Object.fromEntries(files.map(f=>[f,hash(path.join(repo,f))]));
for(const f of ['runtime/src/host.rs','runtime/src/poll_state.rs','bytecode/src/native/abi.rs'])assert.equal(result.implementationHashes[f],old.implementationHashes[f],`actor runtime changed: ${f}`);
result.baseline={description:'Preceding uncommitted actor-budget implementation based on 995973d',trackedPatchSha256:hash(path.join(root,'before.patch'))};
result.preActorControl={description:'Failure/scheduling-separation implementation before actor specialization',compilerSha256:result.compilerHashes.preActor};
const names=new Set();
for(const file of ['native-tests.log','fresh-formatted-test.log','abi-tests.log','runtime-tests.log','documentation-tests.log']){
 const text=fs.readFileSync(path.join(root,file),'utf8');assert.match(text,/test result: ok\./);assert.doesNotMatch(text,/test result: FAILED/);
 for(const m of text.matchAll(/^test (.+) \.\.\. ok$/gm))names.add(m[1]);
}
assert.equal(names.size,143);
result.validation={uniqueRustTests:names.size,tests:[...names].sort(),takerRegressionGroups:8,optimizationModes:2,actorOptimizationModes:2,fixtureCheckedRunAndFormatted:true};
result.reproduction={};
for(const [tag,directory] of [['before','repro-before'],['after','.']]){
 result.reproduction[tag]=Array.from({length:4},(_,i)=>Object.fromEntries(['native','clif','obj'].map(ext=>[ext,hash(path.join(root,directory,`repeat-${i}.${ext}`))])));
}
assert.equal(new Set(result.reproduction.before.map(r=>r.native)).size,1);
assert.equal(new Set(result.reproduction.before.map(r=>r.clif)).size,4);
assert.equal(new Set(result.reproduction.before.map(r=>r.obj)).size,4);
for(const ext of ['native','clif','obj'])assert.equal(new Set(result.reproduction.after.map(r=>r[ext])).size,1);
result.method={variants:3,buildsPerCompilerPerMode:3,forksPerBuild:3,batchesPerWorkloadPerProcess:5,summary:'median of three build medians, each the median of three process medians',order:'three-way rotation by build and fork; each variant occupies each position equally',nativeOnly:true,actor:'one coroutine, one worker, no installed cancellation control or probe, no competing actors',documentation:'Unchanged test source linked against fresh release library and compiler'};
result.determinismOnlyCheckpoint={compilerSha256:hash(path.join(root,'determinism-only-compiler.exe')),results:JSON.parse(fs.readFileSync(path.join(root,'determinism-only-results.json'),'utf8')),note:'Canonical cleanup alone did not uniformly improve timings; final implementation also marks actual failure exits cold.'};
result.coldOnlyCheckpoint={compilerSha256:hash(path.join(root,'cold-only-compiler.exe')),results:JSON.parse(fs.readFileSync(path.join(root,'cold-only-results.json'),'utf8')),note:'Cold classification improved scanning but did not uniformly improve scalar cases; final implementation also shares identical ordered cleanup tails.'};
result.sharedTailCheckpoint={compilerSha256:hash(path.join(root,'shared-tail-compiler.exe')),results:JSON.parse(fs.readFileSync(path.join(root,'shared-tail-results.json'),'utf8')),note:'Original-control comparison before function alignment; scalar placement remained variable.'};
fs.writeFileSync(path.join(repo,'research/results/taker-actor-regression.json'),JSON.stringify(result,null,2)+'\n');
for(const mode of ['ordinary','actor'])for(const workload of ['literal16','integer9','scan256','trimmed_integer']){
 const get=backend=>result.summary.find(s=>s.mode===mode&&s.workload===workload&&s.backend===backend);
 console.log(JSON.stringify({mode,workload,before:get('before'),after:get('after'),reductionPercent:100*(1-get('after').medianNs/get('before').medianNs)}));
 console.log(JSON.stringify({mode,workload,preActor:get('preActor'),after:get('after'),reductionVsPreActorPercent:100*(1-get('after').medianNs/get('preActor').medianNs)}));
}
console.log(JSON.stringify({tests:names.size,beforeObjects:new Set(result.builds.filter(b=>b.backend==='before').map(b=>b.objectSha256)).size,afterObjects:new Set(result.builds.filter(b=>b.backend==='after').map(b=>b.objectSha256)).size,runtimeArchive:result.builds[0].runtimeLibrarySha256}));
