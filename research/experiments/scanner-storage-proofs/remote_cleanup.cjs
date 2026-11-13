// Compare the observed remote/arithmetic failure with the frozen prior compiler.
// CLI builds are unoptimized, as in the failing suite case. These normal-runtime
// runs supplement, rather than replace, the allocation-instrumented Rust test.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-storage-proofs-2026-11-11/remote-cleanup');
fs.mkdirSync(base,{recursive:true});
const unit=fs.readFileSync(path.join(root,'compiler/native/src/native/runtime.rs'),'utf8');
const start=unit.indexOf('fn failures_release_native_frames_and_transferred_arguments()');assert(start>=0);
const source=unit.slice(start).match(/r#"([\s\S]*?)"#,/)?.[1];assert(source?.includes('func crash'));
const file=path.join(base,'main.fos');fs.writeFileSync(file,source);
const env={...process.env,FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')};
const results={description:'Normal-runtime unoptimized CLI builds of the same remote cleanup source; both compilers use the current identical Foster library.',runs:[]};
for(const variant of ['before','after']) {
    const compiler=path.join(base,'..',variant+'-compiler.exe'),exe=path.join(base,variant+'.exe');
    const built=cp.spawnSync(compiler,['build',file,'--native','--no-optimize','-o',exe],{cwd:root,env,encoding:'utf8'});
    fs.writeFileSync(path.join(base,variant+'-build.log'),built.stdout+built.stderr);assert.equal(built.status,0,built.stderr);
}
for(let round=0;round<100;round++)for(const variant of round%2?['after','before']:['before','after']) {
    const run=cp.spawnSync(path.join(base,variant+'.exe'),['remote','arithmetic'],{cwd:root,env,encoding:'utf8',timeout:15000});
    results.runs.push({variant,round,status:run.status,signal:run.signal,stdout:run.stdout.trim(),stderr:run.stderr.trim(),error:run.error?.message});
    fs.writeFileSync(path.join(base,'results.json'),JSON.stringify(results,null,2)+'\n');
    if(run.status!==0||run.stdout.trim()!=='live caller') {
        console.log(JSON.stringify(results.runs.at(-1)));process.exitCode=1;return;
    }
}
console.log('Remote/arithmetic: 100 successful runs per compiler.');
