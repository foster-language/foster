// Save the production-default comparison beside its report after all runs finish.
const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),os=require('node:os');
const {spawnSync}=require('node:child_process');
const repo=path.resolve(__dirname,'../../..'),root=path.join(repo,'target/research/mimalloc-default');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const result=JSON.parse(fs.readFileSync(path.join(root,'comparison/results.json'),'utf8'));
if(result.summary?.length!==12||result.samples.length!==420)throw Error('Incomplete benchmark');
result.hardware={cpu:os.cpus()[0].model,platform:`${os.platform()} ${os.release()} ${os.arch()}`};
result.compilers={before:{codeRevision:'e1036ac697ab23145d51b529bbc7df0ce3aa9680',sha256:hash(path.join(root,'../taker-cursor-access-final/compiler.exe'))},after:{baseRevision:'780475f79918a32ea7fdaf890ce3f1c63b1aacc6',change:'native mimalloc default (working tree)',sha256:hash(path.join(root,'compiler.exe'))}};
result.takerRevision='b41699487bc707fed75f981933de13b48f8d08d7';
result.allocator={before:'System',after:'mimalloc',wrapper:'0.1.52',sys:'0.1.49',bundled:'3.3.2',features:[],selection:'ordinary generated executable entry shim; no experimental injection wrapper'};
result.javaVersion=spawnSync('C:/Program Files/Java/jdk-21/bin/java.exe',['-version'],{encoding:'utf8'}).stderr.trim();
result.rustVersion=spawnSync('C:/Users/jason/.cargo/bin/rustc.exe',['-vV'],{encoding:'utf8'}).stdout.trim();
result.tests={cache:4,allocatorSelection:1,nativeExecution:31,runtime:18,agentDocumentation:2,takerRegressionGroups:8,takerOptimizationModes:2};
result.sourceHashes={};
function record(f){result.sourceHashes[path.relative(repo,f).replaceAll('\\','/')]=hash(f);}
function walk(dir){for(const e of fs.readdirSync(dir,{withFileTypes:true})){const f=path.join(dir,e.name);if(e.isDirectory())walk(f);else if(e.name.endsWith('.fos')||e.name==='foster.toml')record(f);}}
walk(path.resolve(repo,'../taker_foster/src'));
for(const name of ['../taker_foster/foster.toml','benchmarks/taker/main.fos','benchmarks/taker/TakerSpeed.java','compiler/native/src/native/runtime.rs','compiler/native/src/native/runtime_cache.rs','compiler/native/src/native/allocator_test.rs','runtime/src/lib.rs','runtime/src/tests.rs','runtime/Cargo.toml','runtime/native-build.toml','runtime/native-build.lock','Cargo.lock'])record(path.resolve(repo,name));
fs.writeFileSync(path.join(repo,'research/results/taker-mimalloc-default.json'),JSON.stringify(result,null,2)+'\n');
for(const workload of ['literal16','integer9','scan256','trimmed_integer']){
 const get=b=>result.summary.find(s=>s.workload===workload&&s.backend===b);
 console.log(JSON.stringify({workload,system:get('system'),mimalloc:get('mimalloc'),java:get('java'),reductionPercent:100*(1-get('mimalloc').medianNs/get('system').medianNs),speedup:get('system').medianNs/get('mimalloc').medianNs,javaGap:get('mimalloc').medianNs/get('java').medianNs}));
}
