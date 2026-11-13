// Independently prepare the same program and verify its object matches the
// executable's captured object, then inspect the selected scanner loop versions.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-cursor-2026-11-12');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const deps=path.join(root,'target/bulk-copy-validation/debug/deps');
const library=fs.readdirSync(deps).filter(f=>/^libfoster-[a-z0-9]+\.rlib$/.test(f)).map(f=>path.join(deps,f)).sort((a,b)=>fs.statSync(b).mtimeMs-fs.statSync(a).mtimeMs)[0];
function run(cmd,args,log) {
    const result=cp.spawnSync(cmd,args,{cwd:root,encoding:'utf8',maxBuffer:64*1024*1024,env:{...process.env,FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')}});
    if(log)fs.writeFileSync(path.join(base,log),result.stdout+result.stderr);
    assert.equal(result.status,0,result.stdout+result.stderr);return result.stdout;
}
const driver=path.join(base,'analysis.exe');
run('rustc',['--edition=2024',path.join(root,'research/experiments/scanner-regression/native_analysis.rs'),'--extern','foster='+library,'-L','dependency='+deps,'-L','native=C:/Users/jason/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/windows_x86_64_msvc-0.52.6/lib','-o',driver],'analysis-build.log');
run(driver,[path.join(base,'consumer'),path.join(base,'after')],'analysis.log');
assert.equal(hash(path.join(base,'after/program.obj')),hash(path.join(base,'after/verified-program.obj')));
const assembly=run('C:/Program Files/LLVM/bin/llvm-objdump.exe',['-dr',path.join(base,'after/program.obj')],'after/assembly.txt');
const sections=assembly.split(/(?=^[0-9a-f]+ <)/m);
const symbols=fs.readFileSync(path.join(base,'after/symbols.tsv'),'utf8').split(/\r?\n/).map(s=>s.split('\t')).filter(s=>s[2]?.includes('scalar_prefix_end')||s[2]==='matching_prefix_end');
assert(symbols.length>0,'scanner missing');
const scanners=symbols.map(s=>{
    const wrappers=sections.filter(a=>a.includes('<foster_body_'+s[0]+'>:')||a.includes('<foster_region_'+s[0]+'>:'));
    // Loop helpers use ObjectModule declaration IDs, not source function IDs.
    const ids=[...new Set(wrappers.flatMap(a=>[...a.matchAll(/foster_loop_(\d+)_generic/g)].map(m=>m[1])))];
    const bodies=[...wrappers,...sections.filter(a=>ids.some(id=>new RegExp('<foster_loop_'+id+'_[^>]+>:').test(a)))];
    return {id:s[0],name:s[2],bodies:bodies.map(a=>({symbol:a.match(/<([^>]+)>:/)[1],
        predicateGuardReferences:[...a.matchAll(/IMAGE_REL_AMD64_REL32\s+\.refptr\.foster_callable_/g)].length,
        codePointValidationConstants:[...a.matchAll(/\$(1114111|55296|57343),/g)].length,
        atomicReferenceCountSites:[...a.matchAll(/\tlock\r?$/gm)].length}))};
});
const selected=scanners.flatMap(s=>s.bodies).filter(b=>b.symbol.startsWith('foster_loop_')&&!b.symbol.endsWith('_generic'));
assert(selected.length>0,'known-predicate loop versions missing');
assert(selected.every(b=>b.predicateGuardReferences===0),'predicate dispatch remains inside selected loop');
const result={normalObjectMatchesIndependentCompilation:true,objectSha256:hash(path.join(base,'after/program.obj')),scanners,
    productionRustChange:'Canonical native String constructor typing and call-region eligibility through the same managed layout; effect, aliasing, cleanup and escape proofs unchanged.',callRegionsEnabled:true,managedWrapperScalarReplacement:false,
    note:'Static site counts are not dynamic operation counts. Unicode, aliasing and cleanup are verified by executable regressions.'};
fs.writeFileSync(path.join(base,'verification.json'),JSON.stringify(result,null,2)+'\n');console.log(JSON.stringify(result,null,2));
