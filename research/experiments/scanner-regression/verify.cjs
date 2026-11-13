// Verify analyzed objects exactly match the normal benchmark executables.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process');
const crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-regression-2026-11-12');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
// COFF text symbols retain ObjectModule function declaration order. Derive IDs
// rather than assuming helper declaration counts stay fixed as the IR shrinks.
function functionSymbols(file) {
    const b=fs.readFileSync(file);assert.equal(b.readUInt16LE(0),0x8664);
    const offset=b.readUInt32LE(8),count=b.readUInt32LE(12),strings=offset+count*18,names=[];
    for(let i=0;i<count;) {
        const at=offset+i*18;
        const start=b.readUInt32LE(at)===0?strings+b.readUInt32LE(at+4):at;
        const end=b.indexOf(0,start),limit=start===at?at+8:b.length;
        const name=b.subarray(start,end>=0&&end<limit?end:limit).toString();
        if(b.readUInt16LE(at+14)&0x20)names.push(name);
        i+=1+b[at+17];
    }
    return names;
}
async function run(command,args,log) {
    const p=cp.spawn(command,args,{cwd:root,env:{...process.env,FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')},stdio:['ignore','pipe','pipe']});let output='';
    p.stdout.on('data',x=>output+=x);p.stderr.on('data',x=>output+=x);
    const status=await new Promise((resolve,reject)=>{p.on('error',reject);p.on('close',resolve);});
    if(log)fs.writeFileSync(path.join(base,log),output);assert.equal(status,0,output);return output;
}
async function main() {
    const deps=path.join(root,'target/bulk-copy-validation/debug/deps');
    const library=fs.readdirSync(deps).filter(f=>/^libfoster-[a-z0-9]+\.rlib$/.test(f)).map(f=>path.join(deps,f)).sort((a,b)=>fs.statSync(b).mtimeMs-fs.statSync(a).mtimeMs)[0];
    await run('rustc',['--edition=2024',path.join(__dirname,'native_analysis.rs'),
        '--extern','foster='+library,'-L','dependency='+deps,'-L','native=C:/Users/jason/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/windows_x86_64_msvc-0.52.6/lib',
        '-o',path.join(base,'after-analysis.exe')],'analysis-build.log');
    const evidence=[];
    for(const variant of ['before','regressed','after']) {
        const dir=path.join(base,variant);
        if(variant==='after')await run(path.join(base,variant+'-analysis.exe'),[path.join(base,'consumer'),dir],variant+'-analysis.log');
        assert.equal(hash(path.join(dir,'program.obj')),hash(path.join(dir,'verified-program.obj')),variant+' analyzed object differs');
        const assembly=await run('C:/Program Files/LLVM/bin/llvm-objdump.exe',['-dr',path.join(dir,'program.obj')],variant+'/assembly.txt');
        const sections=assembly.split(/(?=^[0-9a-f]+ <)/m);
        const symbol=fs.readFileSync(path.join(dir,'symbols.tsv'),'utf8').split(/\r?\n/).map(s=>s.split('\t')).find(s=>s[2]==='matching_prefix_end');assert(symbol);
        const name='foster_region_'+symbol[0];
        const wrapper=sections.find(s=>s.includes(`<${name}>:`));assert(wrapper);
        fs.writeFileSync(path.join(dir,'scanner-wrapper.asm'),wrapper);
        const prefix=wrapper.match(/foster_loop_(\d+)_generic/)?.[0].replace('_generic','_');
        const bodies=prefix?sections.filter(s=>new RegExp(`<${prefix}[^>]+>:`).test(s)):[wrapper];
        const details=bodies.map(s=>{
            const name=s.match(/<([^>]+)>:/)[1];fs.writeFileSync(path.join(dir,name+'.asm'),s);
            return {name,machineInstructions:s.split(/\r?\n/).filter(l=>/^\s+[0-9a-f]+: /.test(l)).length,
                predicateGuardReferences:[...s.matchAll(/IMAGE_REL_AMD64_REL32\s+\.refptr\.foster_callable_/g)].length,
                codePointValidationConstants:[...s.matchAll(/\$(1114111|55296|57343),/g)].length,
                wordLoadSites:[...s.matchAll(/\tmovzwq\t/g)].length,
                atomicReferenceCountSites:[...s.matchAll(/\tlock\r?$/gm)].length};
        });
        evidence.push({variant,scannerSymbol:name,objectSha256:hash(path.join(dir,'program.obj')),analyzedObjectMatches:true,versions:details});
        if(variant==='after') {
            const selected=details.filter(d=>!d.name.endsWith('_generic'));
            assert(prefix&&selected.length>0&&selected.length<=2,'scanner versions missing');
            assert(selected.every(d=>d.predicateGuardReferences===0),'per-character predicate dispatch remains');
            assert(selected.every(d=>d.codePointValidationConstants===0),'byte range proof did not eliminate redundant CodePoint validation');
        }
    }
    assert.equal(hash(path.join(base,'before/optimized.ir')),hash(path.join(base,'after/optimized.ir')),'logical native IR and ownership/polls changed');
    const counts=variant=>{
        const sections=fs.readFileSync(path.join(base,variant,'physical.ir'),'utf8').split('; function ').slice(1);
        return sections.map(s=>({id:+s.split(/\r?\n/)[0],blocks:(s.match(/^block\d+/gm)||[]).length,
            branches:(s.match(/\bbrif /g)||[]).length,calls:(s.match(/\bcall(?:_indirect)? /g)||[]).length,
            stores:(s.match(/\bstore(?:\.[a-z0-9]+)? /g)||[]).length}));
    };
    const before=counts('before'),after=counts('after');assert.equal(after.length,before.length);
    let changed=0;for(let i=0;i<after.length;i++){
        assert.equal(after[i].id,before[i].id);assert(after[i].blocks<=before[i].blocks);
        if(after[i].blocks!==before[i].blocks)changed++;
    }
    assert.equal(changed,0,'callable provenance must not change the input CFG');
    const totals=rows=>Object.fromEntries(['blocks','branches','calls','stores'].map(k=>[k,rows.reduce((n,x)=>n+x[k],0)]));
    const summaries=v=>fs.readFileSync(path.join(base,v,'function-summaries.tsv'),'utf8').trim().split(/\r?\n/).slice(1).map(s=>s.split('\t'));
    assert.equal(fs.readFileSync(path.join(base,'regressed/function-summaries.tsv'),'utf8'),fs.readFileSync(path.join(base,'after/function-summaries.tsv'),'utf8'),'precise callable cleanup summaries changed');
    assert.equal(hash(path.join(base,'after/program.obj')),hash(path.join(base,'no-new-merges/program.obj')),'production fix differs from isolated no-new-merges ablation');
    const old=summaries('before'),current=summaries('after');assert.equal(old.length,current.length);
    let summariesChanged=0;for(let i=0;i<old.length;i++){
        assert.equal(old[i][0],current[i][0]);
        for(let j=1;j<6;j++)assert(old[i][j]!=='false'||current[i][j]==='false','effect became less precise');
        if(old[i].join()!==current[i].join())summariesChanged++;
    }
    const summaryTotals=rows=>Object.fromEntries(['mutation','destruction','reentry','failure','scheduling'].map((k,i)=>[k,rows.filter(x=>x[i+1]==='true').length]));
    fs.writeFileSync(path.join(base,'code-evidence.json'),JSON.stringify({evidence,logicalIrOwnershipAndPollsIdentical:true,preciseSummariesIdenticalToRegressed:true,productionMatchesIsolatedFix:true,
        revertedWrapperScalarReplacementRestored:false,physical:{before:totals(before),after:totals(after),functionsWithChangedBlockCounts:changed},
        summaries:{before:summaryTotals(old),after:summaryTotals(current),changed:summariesChanged}},null,2)+'\n');
    console.log(JSON.stringify({before:totals(before),after:totals(after),summariesChanged},null,2));
}
main().catch(e=>{console.error(e);process.exitCode=1;});
