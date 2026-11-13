// Diagnostic only: identical captured objects, relinked with the existing
// counted runtime. These elapsed times must never enter normal timing results.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process');
const crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-alias-recovery-2026-11-11');
const prior=path.join(root,'target/research/scanner-deep-dive-2026-11-10');
const original=fs.readFileSync(path.join(prior,'current/runtime-library.txt'),'utf8');
const counted=path.join(prior,'census/libfoster_native_runtime.rlib');
const deps=JSON.parse(fs.readFileSync(path.join(path.dirname(original),'dependencies.json')));
const common=['--edition=2024','--extern','may='+deps.may,'--extern','mimalloc='+deps.mimalloc,...deps.search_paths.flatMap(p=>['-L',p])];
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const columns=['allocations','allocatedBytes','frees','copyCalls','copiedBytes','refLoadI64','refLoadPointer','refStoreI64','refLoadI32','refLoadI8'];
const expected={literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789};
const dir=path.join(base,'census');fs.mkdirSync(dir,{recursive:true});const results=[];
for(const variant of ['reference','before','after']) {
    const input=path.join(base,variant),runtime=fs.readFileSync(path.join(input,'runtime-library.txt'),'utf8');assert.equal(hash(runtime),hash(original));
    const object=path.join(input,'program.obj');let source=fs.readFileSync(path.join(input,'entry-source.rs'),'utf8');
    const needle='let value = unsafe { foster_native_entry() };';assert.equal(source.split(needle).length,2);
    source=source.replace(needle,needle+' scan_census_finished();');
    const entry=path.join(dir,variant+'.rs'),exe=path.join(dir,variant+'.exe');fs.writeFileSync(entry,source);
    const linked=cp.spawnSync('rustc',[...common,'--extern','foster_native_runtime='+counted,entry,'-C','opt-level=2','-C','link-arg='+object,'-o',exe],{cwd:root,encoding:'utf8'});
    assert.equal(linked.status,0,linked.stderr);
    const run=cp.spawnSync(exe,[],{cwd:root,encoding:'utf8',maxBuffer:8*1024*1024});fs.writeFileSync(path.join(dir,variant+'.log'),run.stdout+run.stderr);
    assert.equal(run.status,0,run.stderr);assert(run.stderr.includes('CENSUS_END'));
    const rows=run.stderr.split(/\r?\n/).filter(l=>l.startsWith('CENSUS ')).map(l=>JSON.parse(l.slice(7))).map(r=>{
        const [workload,n,,sum]=r.row.split(',');assert.equal(+sum,+n*expected[workload]);return {workload,iterations:+n,perParse:r.counters.map(x=>x/+n)};
    });assert.equal(rows.length,20);
    const summary=Object.keys(expected).map(workload=>({workload,perParse:Object.fromEntries(columns.map((name,i)=>[name,rows.filter(r=>r.workload===workload).map(r=>r.perParse[i]).sort((a,b)=>a-b)[2]]))}));
    results.push({variant,objectSha256:hash(object),allocationLedgerBalanced:true,rows,summary});
}
const report={columns,results,runtimeArchiveSha256:hash(original),countedRuntimeSha256:hash(counted)};
fs.writeFileSync(path.join(base,'census.json'),JSON.stringify(report,null,2)+'\n');
console.log(JSON.stringify(results.map(r=>({variant:r.variant,scan:r.summary.find(s=>s.workload==='scan256')})),null,2));
