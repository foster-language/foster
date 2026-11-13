// Static code evidence only. Timing is collected separately by compare.cjs.
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-alias-recovery-2026-11-11');
const evidence=[];
for(const variant of ['before','after']) {
    const dir=path.join(base,variant),symbols=fs.readFileSync(path.join(dir,'symbols.tsv'),'utf8').trim().split(/\r?\n/).map(x=>x.split('\t'));
    const symbol=symbols.find(x=>x[2]==='matching_prefix_end');assert(symbol);
    const assembly=fs.readFileSync(path.join(dir,'assembly.txt'),'utf8').split(/(?=^[0-9a-f]+ <)/m).find(s=>s.includes(`<foster_region_${symbol[0]}>:`));assert(assembly);
    fs.writeFileSync(path.join(dir,'scanner-region.asm'),assembly);
    const lines=assembly.split(/\r?\n/);
    const ir=fs.readFileSync(path.join(dir,'optimized.ir'),'utf8').split(/(?=^; function #)/m).find(s=>s.includes('\nfunction matching_prefix_end('));assert(ir);
    evidence.push({variant,scannerSymbol:`foster_region_${symbol[0]}`,
        machineInstructions:lines.filter(l=>/^\s+[0-9a-f]+: /.test(l)).length,
        stackOperandInstructions:lines.filter(l=>/\(%rsp\)/.test(l)).length,
        zeroStackStores:lines.filter(l=>/movl\s+\$0,.*\(%rsp\)/.test(l)).length,
        nativeBlocks:[...ir.matchAll(/^  b\d+\(/gm)].length,
        nativeCancellationPoints:[...ir.matchAll(/= runtime foster_rt_v5_cancellation_point/g)].length,
        nativeReferenceLoadSites:[...ir.matchAll(/= runtime foster_rt_v5_ref_load_/g)].length});
}
assert.equal(evidence[0].nativeCancellationPoints,evidence[1].nativeCancellationPoints);
assert.equal(evidence[0].nativeReferenceLoadSites,evidence[1].nativeReferenceLoadSites);
assert(evidence[1].stackOperandInstructions<evidence[0].stackOperandInstructions);
fs.writeFileSync(path.join(base,'code-evidence.json'),JSON.stringify(evidence,null,2)+'\n');
console.log(JSON.stringify(evidence,null,2));
