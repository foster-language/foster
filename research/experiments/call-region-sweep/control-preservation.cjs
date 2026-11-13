// Run the existing preservation source with both sides of the same ablation.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/call-region-sweep-2026-11-12');
const output=path.join(base,'preservation-control'),consumer=path.join(output,'consumer');
fs.mkdirSync(path.join(consumer,'src'),{recursive:true});
fs.copyFileSync(path.join(base,'current/preservation/src/main.fos'),path.join(consumer,'src/main.fos'));
const env={...process.env,FOSTER_CALL_REGION_SWEEP_DIR:output,
    RUSTC:path.join(root,'target/research/scanner-deep-dive-2026-11-10/capture.exe'),
    FOSTER_RESEARCH_RUSTC:'C:/Users/jason/.cargo/bin/rustc.exe',FOSTER_RESEARCH_ACTOR:'0',
    FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')};
const test=path.join(root,'target/bulk-copy-validation/debug/deps/foster_compiler_native-c919b462cb7895f9.exe');
const build=cp.spawnSync(test,['native::runtime::managed_result_census::build_call_region_length_sweep','--exact','--ignored','--nocapture'],{cwd:root,env,encoding:'utf8'});
fs.writeFileSync(path.join(output,'build.log'),build.stdout+build.stderr);assert.equal(build.status,0,build.stdout+build.stderr);
for(const variant of ['before','after']) {
    const run=cp.spawnSync(path.join(output,variant,'scanner.exe'),[],{cwd:root,env,encoding:'utf8'});
    fs.writeFileSync(path.join(output,variant+'.log'),run.stdout+run.stderr);
    assert.equal(run.status,0,run.stderr);assert.equal(run.stdout.replaceAll('\r','').trim(),'a\nλ\n🙂\n!\n42');
}
console.log('Call regions off/on: Unicode, rejected suffix, callback count, cursor positions, overflow and frames agree with VM.');
