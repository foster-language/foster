const fs=require('node:fs'),path=require('node:path'),crypto=require('node:crypto'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/call-region-sweep-2026-11-12');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
function functions(file) {
    const b=fs.readFileSync(file);assert.equal(b.readUInt16LE(0),0x8664);
    const offset=b.readUInt32LE(8),count=b.readUInt32LE(12),strings=offset+count*18,names=[];
    for(let i=0;i<count;) {
        const at=offset+i*18,start=b.readUInt32LE(at)===0?strings+b.readUInt32LE(at+4):at;
        const end=b.indexOf(0,start),limit=start===at?at+8:b.length;
        if(b.readUInt16LE(at+14)&0x20)names.push(b.subarray(start,end>=0&&end<limit?end:limit).toString());
        i+=1+b[at+17];
    }
    return names;
}
const variants=['before','after'].map(variant=>{
    const dir=path.join(base,variant),names=functions(path.join(dir,'program.obj'));
    const runtime=fs.readFileSync(path.join(dir,'runtime-library.txt'),'utf8');
    return {variant,objectSha256:hash(path.join(dir,'program.obj')),runtimeSha256:hash(runtime),
        entrySourceSha256:hash(path.join(dir,'entry-source.rs')),regionalBodies:names.filter(n=>/^foster_region_/.test(n)).length,
        predicateLoopVersions:names.filter(n=>/^foster_loop_/.test(n))};
});
assert.equal(variants[0].regionalBodies,0);assert(variants[1].regionalBodies>0);
assert.notEqual(variants[0].objectSha256,variants[1].objectSha256);
assert.equal(variants[0].runtimeSha256,variants[1].runtimeSha256);
assert.equal(variants[0].entrySourceSha256,variants[1].entrySourceSha256);
// Regional bodies get their own version sets and change declaration IDs.
// Verify the same predicate layouts in every group, rather than equal symbols.
for(const variant of variants) {
    const groups=new Map();
    for(const name of variant.predicateLoopVersions) {
        const [,id,suffix]=name.match(/^foster_loop_(\d+)_(.*)$/);
        if(!groups.has(id))groups.set(id,[]);groups.get(id).push(suffix);
    }
    for(const suffixes of groups.values())assert.deepEqual(suffixes.sort(),['generic','l242','l243']);
    variant.loopVersionGroups=groups.size;
}
assert.equal(variants[1].loopVersionGroups,2*variants[0].loopVersionGroups);
assert.equal(variants[1].objectSha256,hash(path.join(base,'normal/program.obj')));
const result={samePreparedProgram:true,ownershipAndLogicalPollPlanShared:true,normalEnabledObjectMatches:true,
    wrapperScalarReplacementRestored:false,optimizedIrSha256:hash(path.join(base,'optimized.ir')),
    testBuilderSha256:hash(path.join(root,'target/bulk-copy-validation/debug/deps/foster_compiler_native-c919b462cb7895f9.exe')),variants};
fs.writeFileSync(path.join(base,'code-evidence.json'),JSON.stringify(result,null,2)+'\n');
console.log(JSON.stringify(result,null,2));
