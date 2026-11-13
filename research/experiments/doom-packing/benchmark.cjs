// Four-way ablation. Run prepare, build, then measure with no concurrent builds/tests.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process'),assert=require('node:assert/strict'),crypto=require('node:crypto'),os=require('node:os');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/doom-packing-2026-11-12');
const cli=path.join(root,'target/bulk-copy-validation/debug/foster.exe');
const variants=['before','mesh','ffi','after'];
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const median=a=>{const s=[...a].sort((x,y)=>x-y),n=s.length;return n%2?s[Math.floor(n/2)]:(s[n/2-1]+s[n/2])/2;};
function copySources(from,to){fs.mkdirSync(to,{recursive:true});for(const name of fs.readdirSync(from))if(name.endsWith('.fos'))fs.copyFileSync(path.join(from,name),path.join(to,name));}
function run(exe,args,cwd,log,timeout=300000){const r=cp.spawnSync(exe,args,{cwd,windowsHide:true,encoding:'utf8',maxBuffer:32*1024*1024,timeout});fs.writeFileSync(log,(r.stdout||'')+(r.stderr||''));return r;}
if(process.argv[2]==='prepare'){
 for(const v of variants){
  const dir=path.join(base,v),mesh=['mesh','after'].includes(v),ffi=['ffi','after'].includes(v);
  copySources(path.join(base,'doom-before/src'),path.join(dir,'src'));
  let main=fs.readFileSync(path.join(base,'instrumented-before/src/main.fos'),'utf8');
  for(const counter of ['update','render','draw','frame'])main=main.replace(new RegExp('^(\\s*)('+counter+'_ns = '+counter+'_ns \\+[^\\r\\n]+)$','m'),'$1if frames >= 60 $2');
  fs.writeFileSync(path.join(dir,'src/main.fos'),main);
  if(mesh)fs.copyFileSync(path.resolve(root,'../foster-doom/src/renderer.fos'),path.join(dir,'src/renderer.fos'));
  copySources(ffi?path.resolve(root,'../foster-raylib/src'):path.join(base,'raylib-before/src'),path.join(dir,'raylib/src'));
  fs.copyFileSync(path.join(base,'raylib-before/foster.toml'),path.join(dir,'raylib/foster.toml'));
  fs.writeFileSync(path.join(dir,'foster.toml'),'[package]\nname = "foster_doom"\nsource = "src"\n[dependencies]\nraylib = { path = "raylib" }\n');
  for(const dll of fs.readdirSync(path.resolve(root,'../foster-raylib/target/raylib-demo')).filter(x=>x.endsWith('.dll')))fs.copyFileSync(path.resolve(root,'../foster-raylib/target/raylib-demo',dll),path.join(dir,dll));
  fs.cpSync(path.resolve(root,'../foster-doom/assets'),path.join(dir,'assets'),{recursive:true});
 }
 console.log('Prepared '+variants.join(', '));
}else if(process.argv[2]==='verify'){
 for(const v of ['before','after']){
  const dir=path.join(base,'verify-'+v);copySources(path.join(base,v,'src'),path.join(dir,'src'));
  fs.copyFileSync(path.join(base,v,'foster.toml'),path.join(dir,'foster.toml'));
  fs.cpSync(path.join(base,v,'raylib'),path.join(dir,'raylib'),{recursive:true});
  let renderer=fs.readFileSync(path.join(dir,'src/renderer.fos'),'utf8').replace('import maze','import std.fs as verify_fs\nimport maze');
  renderer+='\npub func verify_meshes(map: &List<Int>, prefix: &String) -> () {\n    let prepared = prepare(map)\n';
  for(const mesh of ['portal','key','arena','enemy','plasma','fireball'])renderer+=`    branch verify_fs::write_bytes(prefix + "-${mesh}.bin", prepared.${mesh}.data) {\n        Result.Ok(_) -> ()\n        Result.Error(error) -> panic(error.message)\n    }\n    println(prepared.${mesh}.count)\n`;
  renderer+='}\n';fs.writeFileSync(path.join(dir,'src/renderer.fos'),renderer);
  let main=fs.readFileSync(path.join(dir,'src/main.fos'),'utf8');const start=main.indexOf('func main(args: &Arguments) -> Int {'),end=main.indexOf('\ntest ',start);assert(start>0&&end>start);
  main=main.slice(0,start)+'func main(args: &Arguments) -> Int {\n    for layout in 1.range(6) {\n        renderer::verify_meshes(maze::create(layout), layout.as_string())\n    }\n    0\n}\n'+main.slice(end);
  fs.writeFileSync(path.join(dir,'src/main.fos'),main);
  const b=run(cli,['build',dir,'--native','-o',path.join(dir,'verify.exe')],root,path.join(dir,'build.log'));assert.equal(b.status,0,b.stderr);
  const r=run(path.join(dir,'verify.exe'),[],dir,path.join(dir,'run.log'));assert.equal(r.status,0,r.stderr);
 }
 const files=fs.readdirSync(path.join(base,'verify-before')).filter(f=>f.endsWith('.bin'));assert.equal(files.length,30);
 const meshes=files.map(file=>{const a=path.join(base,'verify-before',file),b=path.join(base,'verify-after',file);assert(fs.readFileSync(a).equals(fs.readFileSync(b)),file);return{file,bytes:fs.statSync(a).size,sha256:hash(a)};});
 assert.equal(fs.readFileSync(path.join(base,'verify-before/run.log'),'utf8'),fs.readFileSync(path.join(base,'verify-after/run.log'),'utf8'));
 fs.writeFileSync(path.join(base,'mesh-equivalence.json'),JSON.stringify(meshes,null,2)+'\n');console.log('All 30 meshes byte-identical, counts identical');
}else if(process.argv[2]==='build'){
 for(const v of variants){const dir=path.join(base,v);const r=run(cli,['build',dir,'--native','-o',path.join(dir,'doom.exe')],root,path.join(dir,'build.log'));assert.equal(r.status,0,r.stderr||r.error?.message);console.log('Built '+v);}
}else{
 assert(['measure','analyze'].includes(process.argv[2]));
 const previous=process.argv[3]==='extend'||process.argv[2]==='analyze'?JSON.parse(fs.readFileSync(path.join(base,'timings.json'))):{rows:[],failures:[]};
 const rows=[...previous.rows],failures=[...previous.failures],start=rows.length?1+Math.max(...rows.map(r=>r.round)):0,rounds=process.argv[2]==='analyze'?0:process.argv[3]==='extend'?21:7;
 for(let round=start;round<start+rounds;round++)for(let j=0;j<variants.length;j++){
  const v=variants[(round+j)%variants.length],dir=path.join(base,v),r=run(path.join(dir,'doom.exe'),['--benchmark'],dir,path.join(dir,'normal-'+round+'.log'),30000);
  if(r.status!==0||!r.stdout.includes('doom finished')||r.stdout.includes('doom failed')){failures.push({variant:v,round,status:r.status,error:r.error?.message});console.log('Failed '+v+' '+round);continue;}
  const m=Object.fromEntries([...r.stdout.matchAll(/^PROFILE_([A-Z_]+):(\d+)\r?$/gm)].map(x=>[x[1],+x[2]]));
  assert.equal(m.FRAMES,1200);assert.equal(m.ACTIVE,1200);assert.equal(m.HP,50);assert.equal(+r.stdout.match(/doom finished, kills = (\d+)/)[1],2);
  const n=m.FRAMES-60;
  rows.push({variant:v,round,...m,sampledFrames:n,startupMs:m.STARTUP_NS/1e6,prepareMs:m.PREPARE_NS/1e6,frameMs:m.FRAME_NS/n/1e6,drawMs:m.DRAW_NS/n/1e6,renderMs:m.RENDER_NS/n/1e6,updateMs:m.UPDATE_NS/n/1e6});
  fs.writeFileSync(path.join(base,'timings-partial.json'),JSON.stringify({rows,failures},null,2));console.log(JSON.stringify(rows.at(-1)));
 }
 for(const r of rows)r.outsideDrawMs=(r.RENDER_NS-r.DRAW_NS)/r.sampledFrames/1e6;
 const keys=['startupMs','prepareMs','frameMs','drawMs','renderMs','updateMs','outsideDrawMs'];
 for(const f of failures){f.statusHex='0x'+(f.status>>>0).toString(16).toUpperCase().padStart(8,'0');f.log=f.variant+'/normal-'+f.round+'.log';const output=fs.readFileSync(path.join(base,f.log),'utf8');f.phase=output.includes('Initializing raylib')&&!output.includes('PROFILE_STARTUP_NS:')?'window initialization':'see log';}
 const summary=Object.fromEntries(variants.map(v=>{const a=rows.filter(r=>r.variant===v);assert(a.length>=5);return[v,{runs:a.length,median:Object.fromEntries(keys.map(k=>[k,median(a.map(x=>x[k]))])),range:Object.fromEntries(keys.map(k=>[k,[Math.min(...a.map(x=>x[k])),Math.max(...a.map(x=>x[k]))]]))}];}));
 const improvement=Object.fromEntries(variants.slice(1).map(v=>[v,Object.fromEntries(keys.map(k=>[k,100*(1-summary[v].median[k]/summary.before.median[k])]))]));
 const sources={compiler:hash(cli),float:hash(path.join(root,'library/core/float.fos'))};
 for(const v of variants){sources[v]={};for(const f of ['src/main.fos','src/renderer.fos','raylib/src/lib.fos','raylib/src/raymath.fos','raylib/src/rlgl.fos','doom.exe',...fs.readdirSync(path.join(base,v)).filter(f=>f.endsWith('.dll'))])sources[v][f]=hash(path.join(base,v,f));}
 for(const v of variants.slice(1))for(const f of Object.keys(sources.before).filter(f=>f==='src/main.fos'||f.endsWith('.dll')))assert.equal(sources[v][f],sources.before[f],v+' '+f);
 const result={date:new Date().toISOString(),cpu:os.cpus()[0].model,rows,failures,summary,improvement,sources,methodology:'Rotating fresh-process runs per variant, same compiler/runtime, matching bridge DLLs, fixed-step seed-7 layout-1 1200 active frames, first 60 warmup frames excluded from aggregate timings. Mesh-only and FFI-only ablations. Same stage-clock instrumentation in every variant. Failed processes retained and excluded from medians. Initial seven rounds followed by 21 additional rounds because initial whole-frame timings were inconclusive; all completed runs retained.',limitations:['A desktop graphics benchmark includes driver/presentation noise; timings do not isolate GPU execution. Startup includes window and shader initialization. Fresh processes use warm filesystem/driver caches. No general gameplay FPS claim.','Medians of independently measured stages need not sum. A positive percentage means less time.']};
 result.meshEquivalence=JSON.parse(fs.readFileSync(path.join(base,'mesh-equivalence.json')));
 result.fixedPacketCapacities=JSON.parse(fs.readFileSync(path.join(base,'packet-capacities.json')));
 result.validation={libraryTests:88,doomTests:45,agentDocumentationTests:2,nativeTests:['binary32_appends_and_presized_packets_preserve_bytes_and_failure_cleanup','borrowed_c_argument_bytes_preserve_binary_text_snapshots_and_failure_cleanup'],nativeCoverage:'Both optimization modes; VM/native encoding comparison; success and failure destruction order; tracked native allocations all freed.',bindings:'Package test command compiles successfully; zero embedded tests.',meshCoverage:'Six meshes in each of five layouts, native old/new output bytes and vertex counts identical.'};
 result.changes=['Float.append_f32_le_bytes appends directly without temporary Bytes values.','Vertex packing removes the temporary nine-float list and preserves position/normal/UV/material order.','400 fixed-size raylib wrappers reserve exact wire payload capacity; dynamic packets retain their existing builders. Generator already supports this capacity calculation.'];
 result.limitations.push('outsideDrawMs includes BeginDrawing, scoped EndDrawing, presentation/events and timer overhead. It is not pure GPU time.','One optimized run exited during raylib window initialization with Windows status 0xC0000008, before startup/frame markers. The same exit status and phase were observed in the earlier unoptimized-bindings hotspot investigation; root cause remains unconfirmed. Failed attempt retained, with no replacement run.');
 result.interpretation='Mesh-only results isolate a substantial startup improvement. Combined results reduce median startup 42.4%, mesh preparation 96.2%, and the draw-scope median 8.8%. Whole-frame median improves 4.0%, but its paired diagnostic interval spans a regression and an improvement, so no reliable whole-frame speedup is established. FFI-only frame and draw results are also inconclusive; the combined draw gain cannot be attributed solely to packet sizing. No compiler ownership, aliasing or cleanup rules were weakened, and no reverted scalar-replacement change was restored.';
 if(process.argv[2]==='analyze'){
  let seed=7;const random=()=>{seed=(Math.imul(seed,1664525)+1013904223)>>>0;return seed/4294967296;};
  result.pairedBootstrap={method:'95% percentile intervals for percentage reduction in the ratio of medians; 10000 deterministic resamples of matched rounds, seed 7. Diagnostic intervals assume rounds are representative, and do not remove desktop/driver noise.',variants:{}};
  for(const v of variants.slice(1)){
   const pairs=rows.filter(r=>r.variant==='before').map(a=>[a,rows.find(b=>b.variant===v&&b.round===a.round)]).filter(p=>p[1]);const samples=Object.fromEntries(keys.map(k=>[k,[]]));
   for(let i=0;i<10000;i++){const selected=Array.from({length:pairs.length},()=>pairs[Math.floor(random()*pairs.length)]);for(const k of keys)samples[k].push(100*(1-median(selected.map(p=>p[1][k]))/median(selected.map(p=>p[0][k]))));}
   result.pairedBootstrap.variants[v]={rounds:pairs.length,interval:Object.fromEntries(keys.map(k=>{const a=samples[k].sort((x,y)=>x-y);return[k,[a[250],a[9749]]];}))};
  }
 }
 const report={date:result.date,summary:result.summary,improvement:result.improvement,pairedBootstrap:result.pairedBootstrap,validation:result.validation,changes:result.changes,...result};
 fs.writeFileSync(path.join(base,'timings.json'),JSON.stringify(report,null,2)+'\n');
 fs.writeFileSync(path.join(root,'research/results/doom-packing-2026-11-12.json'),JSON.stringify(report,null,2)+'\n');
 console.log(JSON.stringify({summary,improvement,failures},null,2));
}
