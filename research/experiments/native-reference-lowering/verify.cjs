// After normal timings: count identical Foster objects with the previous
// investigation's counted runtime. Never include these elapsed times in results.
const fs = require('node:fs'), path = require('node:path'), cp = require('node:child_process');
const crypto = require('node:crypto'), assert = require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/native-reference-lowering-2026-11-10');
const previous=path.join(root,'target/research/scanner-deep-dive-2026-11-10');
const dir=path.join(base,'verification');fs.mkdirSync(dir,{recursive:true});
const hash=file=>crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const original=fs.readFileSync(path.join(previous,'current/runtime-library.txt'),'utf8');
const counted=path.join(previous,'census/libfoster_native_runtime.rlib');
const deps=JSON.parse(fs.readFileSync(path.join(path.dirname(original),'dependencies.json')));
const common=['--edition=2024','--extern','may='+deps.may,'--extern','mimalloc='+deps.mimalloc,...deps.search_paths.flatMap(p=>['-L',p])];
const columns=['allocations','allocatedBytes','frees','copyCalls','copiedBytes','refLoadI64','refLoadPointer','refStoreI64','refLoadI32','refLoadI8'];
const expected={literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789};
const records=[];
for(const variant of ['before','after']) {
    const input=path.join(base,variant),plain=fs.readFileSync(path.join(input,'runtime-library.txt'),'utf8');
    assert.equal(hash(plain),hash(original),'counted runtime must derive from the same production archive');
    const object=path.join(input,'program.obj');
    let source=fs.readFileSync(path.join(input,'entry-source.rs'),'utf8');
    const needle='let value = unsafe { foster_native_entry() };';assert.equal(source.split(needle).length,2);
    source=source.replace(needle,needle+' scan_census_finished();');
    const entry=path.join(dir,variant+'-entry.rs'),exe=path.join(dir,variant+'.exe');fs.writeFileSync(entry,source);
    const linked=cp.spawnSync('C:/Users/jason/.cargo/bin/rustc.exe',[...common,'--extern','foster_native_runtime='+counted,entry,'-C','opt-level=2','-C','link-arg='+object,'-o',exe],{cwd:root,encoding:'utf8'});
    fs.writeFileSync(path.join(dir,variant+'-link.log'),linked.stdout+linked.stderr);assert.equal(linked.status,0,linked.stdout+linked.stderr);
    const run=cp.spawnSync(exe,[],{cwd:root,encoding:'utf8',maxBuffer:8*1024*1024});
    fs.writeFileSync(path.join(dir,variant+'.log'),run.stdout+run.stderr);assert.equal(run.status,0,run.stdout+run.stderr);
    const rows=run.stderr.split(/\r?\n/).filter(l=>l.startsWith('CENSUS ')).map(l=>JSON.parse(l.slice(7))).map(r=>{
        const [workload,n,,sum]=r.row.split(',');assert.equal(+sum,+n*expected[workload]);
        return {workload,iterations:+n,counters:r.counters,perParse:r.counters.map(x=>x/+n)};
    });
    assert.equal(rows.length,20);assert(run.stderr.includes('CENSUS_END'));
    const summary=Object.keys(expected).map(workload=>({workload,perParse:Object.fromEntries(columns.map((name,i)=>[name,rows.filter(r=>r.workload===workload).map(r=>r.perParse[i]).sort((a,b)=>a-b)[2]]))}));
    if(variant==='after')assert(!fs.readFileSync(object).includes(Buffer.from('foster_rt_v5_ref_load_'))&&!fs.readFileSync(object).includes(Buffer.from('foster_rt_v5_ref_store_')));
    records.push({variant,objectSha256:hash(object),rows,summary});console.log(variant,JSON.stringify(summary));
}
const aliases=[];
for(const variant of ['before','after']) {
    const compiler=path.join(base,variant+'-compiler.exe'),fixture=path.join(__dirname,'readonly_alias.fos');
    const vm=cp.spawnSync(compiler,['run',fixture],{cwd:root,encoding:'utf8'});assert.equal(vm.status,0,vm.stdout+vm.stderr);assert.equal(vm.stdout.trim(),'42');
    const exe=path.join(dir,variant+'-readonly-alias.exe');
    const build=cp.spawnSync(compiler,['build',fixture,'--native','-o',exe],{cwd:root,env:{...process.env,FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')},encoding:'utf8'});assert.equal(build.status,0,build.stdout+build.stderr);
    const native=cp.spawnSync(exe,[],{cwd:root,encoding:'utf8'});assert.notEqual(native.status,0);assert(native.stderr.includes('read-only scalar alias changed by callback'));
    aliases.push({variant,vmResult:42,nativeStatus:native.status,nativeError:native.stderr.trim()});
}
fs.writeFileSync(path.join(base,'reference-census.json'),JSON.stringify({columns,records,readonlyAlias:aliases,productionRuntimeSha256:hash(original),countedRuntimeSha256:hash(counted),countedRuntimeSourceSha256:hash(path.join(previous,'census/runtime.rs'))},null,2)+'\n');
