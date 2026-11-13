// Verify analyzed objects exactly match the normal benchmark executables.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process');
const crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/compiler-architecture-2026-11-11');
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
    fs.copyFileSync(path.join(root,'target/research/scanner-storage-proofs-2026-11-11/after-analysis.exe'),path.join(base,'before-analysis.exe'));
    const deps=path.join(root,'target/bulk-copy-validation/debug/deps');
    const library=fs.readdirSync(deps).filter(f=>/^libfoster-[a-z0-9]+\.rlib$/.test(f)).map(f=>path.join(deps,f)).sort((a,b)=>fs.statSync(b).mtimeMs-fs.statSync(a).mtimeMs)[0];
    await run('rustc',['--edition=2024',path.join(__dirname,'native_analysis.rs'),
        '--extern','foster='+library,'-L','dependency='+deps,'-L','native=C:/Users/jason/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/windows_x86_64_msvc-0.52.6/lib',
        '-o',path.join(base,'after-analysis.exe')],'analysis-build.log');
    const evidence=[];
    for(const variant of ['before','after']) {
        const dir=path.join(base,variant);
        await run(path.join(base,variant+'-analysis.exe'),[path.join(base,'consumer'),dir],variant+'-analysis.log');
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
    const normalize=variant=>{
        const functions=fs.readFileSync(path.join(base,variant,'optimized.ir'),'utf8').split('; function #').slice(1);
        let reads=0,parameters=0;const polls=new Map();
        const trace=functions.map(text=>{
            const lines=text.split(/\r?\n/),identity=lines[0],ops=[],effects=[],sites=new Map();
            let block=-1,index=0,kept=0;
            for(const line of lines.slice(1)) {
                const header=line.match(/^  b(\d+)\((.*)\):$/);
                if(header){block=+header[1];index=0;kept=0;parameters+=(header[2].match(/v\d+:/g)||[]).length;ops.push('b'+block);continue;}
                const ownership=line.match(/^; ownership b(\d+):(\d+) (.*)$/);
                if(ownership){const site=sites.get(ownership[1]+':'+ownership[2]);if(site?.poll)polls.set(identity+':'+site.poll,ownership[3]);else if(site!==undefined)effects.push('b'+ownership[1]+':'+site+' '+ownership[3]);continue;}
                if(!/^    \S/.test(line))continue;
                const op=line.trim();
                if(/^(jump|branch|return|unreachable)\b/.test(op)){
                    ops.push(op.startsWith('jump')?op.match(/^jump b\d+/)[0]
                        :op.startsWith('branch')?op.match(/^(branch v\d+) b(\d+)\(.*\) b(\d+)\(/).slice(1).join(':'):op);
                    continue;
                }
                if(/runtime foster_rt_v5_ref_load_(i8|i32|i64|f64|ptr)\(/.test(op)){reads++;index++;continue;}
                if(/runtime foster_rt_v5_cancellation_point\(\)/.test(op)){const poll=op.match(/^v\d+/)[0];sites.set(block+':'+index,{poll});polls.set(identity+':'+poll,null);index++;continue;}
                sites.set(block+':'+index,kept);index++;kept++;ops.push(op);
            }
            return {identity,ops,effects};
        });
        return {reads,parameters,trace,polls};
    };
    const before=normalize('before'),after=normalize('after');
    assert.deepEqual(after.trace,before.trace,'instructions other than reference reads/polls or their ownership plans changed');
    let commonPolls=0;for(const [id,effects] of after.polls){assert(before.polls.has(id),'unexpected new poll: '+id);assert.deepEqual(effects,before.polls.get(id),'retained poll cleanup changed: '+id);commonPolls++;}
    const livenessEvidence={before:{referenceReads:before.reads,blockParameters:before.parameters},after:{referenceReads:after.reads,blockParameters:after.parameters},
        otherInstructionsAndOwnershipIdentical:true,excludedOperations:['infallible reference reads','compiler cancellation polls'],pollCounts:{before:before.polls.size,after:after.polls.size,commonWithIdenticalCleanup:commonPolls},traceSha256:crypto.createHash('sha256').update(JSON.stringify(after.trace)).digest('hex')};
    for(const current of evidence[1].versions) {
        const previous=evidence[0].versions.find(v=>v.name===current.name);assert(previous);
        assert(current.wordLoadSites<=previous.wordLoadSites,'scanner poll sites increased');
    }
    const scalarPollEvidence=['before','after'].map(variant=>{
        const sections=fs.readFileSync(path.join(base,variant,'physical.ir'),'utf8').split('; function ').slice(1);
        const symbols=functionSymbols(path.join(base,variant,'program.obj'));
        const ids=evidence.find(e=>e.variant===variant).versions.filter(v=>!v.name.endsWith('_generic')).map(v=>symbols.indexOf(v.name));
        assert(ids.every(id=>id>=0));
        const bodies=sections.filter(body=>ids.includes(+body.split(/\r?\n/)[0]));
        assert.equal(bodies.length,2,'expected two specialized scan bodies');
        return {variant,bodies:bodies.map(body=>{
            const blocks=body.split(/(?=^block\d+)/m).slice(1);
            const count=cold=>blocks.filter(block=>block.split(/\r?\n/)[0].includes('cold:')===cold)
                .reduce((n,block)=>n+(block.match(/load\.i64 notrap aligned v3(?:\r?\n|$)/g)||[]).length,0);
            return {physicalFunction:+body.split(/\r?\n/)[0],scanIndexHotReads:count(false),scanIndexColdReads:count(true),
                scanIndexStores:(body.match(/store\.i64 notrap aligned v\d+, v3(?:\r?\n|$)/g)||[]).length};
        })};
    });
    scalarPollEvidence[1].bodies.forEach((body,i)=>{
        const prior=scalarPollEvidence[0].bodies[i];
        // The paired bodies occupy the same version position; numeric helper IDs may change.
        assert.equal(body.scanIndexStores,prior.scanIndexStores,'scan publication stores changed');
        // The remaining callable-environment release is opaque and must remain a barrier.
        assert(body.scanIndexHotReads<=prior.scanIndexHotReads,'scan index hot reloads increased');
        assert(body.scanIndexColdReads>0,'successful poll-edge refresh missing');
    });
    fs.writeFileSync(path.join(base,'code-evidence.json'),JSON.stringify({livenessEvidence,evidence,scalarPollEvidence},null,2)+'\n');
    console.log(JSON.stringify(evidence,null,2));
}
main().catch(e=>{console.error(e);process.exitCode=1;});
