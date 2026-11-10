// Relink captured throughput code, then analyze separately collected self samples.
// node profile.cjs relink|analyze <comparison-directory>
const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto');
const assert=require('node:assert/strict'),{spawnSync}=require('node:child_process');
const repo=path.resolve(__dirname,'../../..'),base=path.resolve(process.argv[3]);
const timing=path.join(base,'after'),root=path.join(base,'profile');
const hash=file=>crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
function text(file){
 const b=fs.readFileSync(file),pe=b.readUInt32LE(0x3c),n=b.readUInt16LE(pe+6),start=pe+24+b.readUInt16LE(pe+20);
 for(let i=0;i<n;i++){const p=start+i*40;if(b.subarray(p,p+8).toString().split('\0')[0]==='.text'){
  const size=b.readUInt32LE(p+16),offset=b.readUInt32LE(p+20);
  return{sha256:crypto.createHash('sha256').update(b.subarray(offset,offset+size)).digest('hex'),size,rva:b.readUInt32LE(p+12)};
 }}throw Error('missing .text');
}
if(process.argv[2]==='relink'){
 fs.mkdirSync(root,{recursive:true});
 const library=fs.readFileSync(path.join(timing,'runtime-library.txt'),'utf8');
 const dep=JSON.parse(fs.readFileSync(path.join(path.dirname(library),'dependencies.json'),'utf8'));
 fs.copyFileSync(path.join(timing,'entry-source.rs'),path.join(root,'entry.rs'));
 fs.copyFileSync(path.join(timing,'program.obj'),path.join(root,'program.obj'));
 const args=['--extern','may='+dep.may,'--extern','mimalloc='+dep.mimalloc];
 for(const p of dep.search_paths)args.push('-L',p);
 args.push('--extern','foster_native_runtime='+library,'--edition=2024',path.join(root,'entry.rs'),'-C','opt-level=2','-C','link-arg='+path.join(root,'program.obj'),'-C','link-arg=/MAP:'+path.join(root,'native.map'),'-o',path.join(root,'benchmark.exe'));
 const r=spawnSync('C:/Users/jason/.cargo/bin/rustc.exe',args,{cwd:repo,encoding:'utf8'});
 fs.writeFileSync(path.join(root,'link.log'),r.stdout+r.stderr);assert.equal(r.status,0,r.stderr);
 const identity={timing:text(path.join(timing,'benchmark.exe')),diagnostic:text(path.join(root,'benchmark.exe'))};
 assert.deepEqual(identity.timing,identity.diagnostic);
 fs.writeFileSync(path.join(root,'identity.json'),JSON.stringify({ ...identity,objectSha256:hash(path.join(timing,'program.obj')),runtimeArchiveSha256:hash(library)},null,2)+'\n');
 console.log(identity);
}else{
 assert.equal(process.argv[2],'analyze');
 const identity=JSON.parse(fs.readFileSync(path.join(root,'identity.json'),'utf8'));assert.deepEqual(identity.timing,identity.diagnostic);
 const names=new Map(fs.readFileSync(path.join(root,'symbols.tsv'),'utf8').trim().split(/\r?\n/).map(l=>{const[id,sourceId,name,specialization]=l.split('\t');return[+id,{sourceId:+sourceId,name,specialization}]}));
 const map=fs.readFileSync(path.join(root,'native.map'),'utf8');
 const mapped=[...new Set([...map.matchAll(/\bfoster_body_(\d+)\b/g)].map(m=>+m[1]))].sort((a,b)=>a-b);
 assert.deepEqual(mapped,[...names.keys()].sort((a,b)=>a-b));
 const regional=[...new Set([...map.matchAll(/\bfoster_region_(\d+)\b/g)].map(m=>+m[1]))];
 for(const id of regional)assert(names.has(id),'regional body lacks source identity: '+id);
 const profiles=[],self={};let samples=0,batches=0;
 for(const file of fs.readdirSync(root).filter(f=>/^profile-\d+\.json$/.test(f)).sort()){
  const p=JSON.parse(fs.readFileSync(path.join(root,file),'utf8'));
  assert.equal(p.exitCode,0);assert.equal(p.contextFailures,0);assert.equal(p.instructionPointers.length,p.samples);assert.equal(p.symbols.length,p.samples);
  const rows=p.stdout.split(/\r?\n/).filter(l=>/^[a-z0-9_]+,\d+,\d+,\d+$/.test(l));assert.equal(rows.length,20);
  for(const row of rows){const[w,n,,sum]=row.split(',');assert.equal(+sum,+n*({literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789})[w]);}
  batches+=rows.length;samples+=p.samples;profiles.push({file,...p});for(const[s,n]of Object.entries(p.self))self[s]=(self[s]||0)+n;
 }
 assert(profiles.length>=3);
 const patterns={allocationFree:'mi_|^foster_rt_v5_(alloc|dealloc)$|___rust_(alloc|dealloc|realloc)',memoryCopySet:'^(memmove|memcpy|memset)$',generatedCleanup:'^foster_drop_',contextLookup:'^foster_rt_v5_execution_state_v2$|ContextStack(6co_ctx|7current)|LOCALMAP.*tls',checkedReferences:'^foster_rt_v5_ref_(load|store)',pollServices:'^foster_rt_v5_(cancellation_point|poll_slow|schedule)',failureHelpers:'^foster_rt_v5_failure_pending',unresolved:'^unresolved|^0x'};
 const groups=Object.fromEntries(Object.entries(patterns).map(([k,p])=>{const re=new RegExp(p),n=Object.entries(self).filter(([s])=>re.test(s)).reduce((a,[,n])=>a+n,0);return[k,{samples:n,percent:100*n/samples}]}));
 assert.equal(groups.unresolved.samples,0);
 const top=Object.entries(self).sort((a,b)=>b[1]-a[1]).map(([symbol,n])=>({symbol,...names.get(+symbol.match(/^foster_(?:body|region)_(\d+)$/)?.[1]),regional:symbol.startsWith('foster_region_'),samples:n,percent:100*n/samples}));
 const result={timestamp:new Date().toISOString(),samples,profileChecksums:batches,mappedBodies:mapped.length,mappedRegionalBodies:regional.length,sourceSymbols:Object.fromEntries(names),identity,groups,top,profiles,patterns,method:'Main-thread instruction-pointer self samples across setup, calibration, warmup and all workloads; no stacks or per-workload attribution. Profiling excluded from throughput timing.'};
 fs.writeFileSync(path.join(base,'profile-results.json'),JSON.stringify(result,null,2)+'\n');
 console.log(JSON.stringify({samples,groups,top:top.slice(0,24)},null,2));
}
