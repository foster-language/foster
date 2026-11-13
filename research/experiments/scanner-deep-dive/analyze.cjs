const fs = require('node:fs'), path = require('node:path'), crypto = require('node:crypto');
const assert = require('node:assert/strict');
const root = path.resolve(__dirname,'../../..'), output = path.join(root,'target/research/scanner-deep-dive-2026-11-10');
const hash = file => crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const selected = ['matching_prefix_end','referenced_index','local_index','value_callback','inline_range','lower_predicate$closure'];
const analysis = {native:[]};
for (const variant of ['current','local-checkpoint']) {
    const dir = path.join(output,variant), asm = fs.readFileSync(path.join(dir,'assembly.txt'),'utf8');
    assert.equal(hash(path.join(dir,'program.obj')),hash(path.join(dir,'verified-program.obj')),'analyzed library and timed object differ');
    const symbols = fs.readFileSync(path.join(dir,'symbols.tsv'),'utf8').trim().split(/\r?\n/).map(l=>l.split('\t'));
    const bodies = [...asm.matchAll(/^[0-9a-f]+ <foster_body_(\d+)>:/gm)].map(m=>+m[1]).sort((a,b)=>a-b);
    assert.deepEqual(bodies,symbols.map(s=>+s[0]).sort((a,b)=>a-b));
    const headers = [...asm.matchAll(/^([0-9a-f]+) <([^>]+)>:/gm)];
    for (const [id,source,name] of symbols.filter(s=>selected.includes(s[2]))) {
        for (const prefix of ['foster_body_','foster_region_']) {
            const index = headers.findIndex(m=>m[2]===prefix+id); if(index<0) continue;
            const text = asm.slice(headers[index].index,headers[index+1]?.index);
            const instructions = text.split(/\r?\n/).filter(l=>/^\s+[0-9a-f]+: /.test(l));
            const relocations = [...text.matchAll(/IMAGE_REL_AMD64_\w+\s+(\S+)/g)].map(m=>m[1]);
            const calls = instructions.filter(l=>/\bcallq?\b/.test(l));
            const references = relocations.filter(s=>/ref_load|ref_store/.test(s));
            const file = `${name.replaceAll('$','_')}-${prefix.slice(7,-1)}.asm`;
            fs.writeFileSync(path.join(dir,file),text);
            const ir = fs.readFileSync(path.join(dir,'optimized.ir'),'utf8');
            const chunk = ir.split(/(?=^; function #)/m).find(c=>c.startsWith(`; function #${source} `) && c.includes(`\nfunction ${name}(`));
            assert(chunk,'missing optimized source body: '+name);
            const uses = new Map();
            for(const m of chunk.matchAll(/\bv(\d+)\b|Value\((\d+)\)/g)) { const v=+(m[1]||m[2]); uses.set(v,(uses.get(v)||0)+1); }
            const loads = [...chunk.matchAll(/^\s+v(\d+):[^\n=]*= runtime (foster_rt_v5_ref_load_\w+)\(/gm)].map(m=>({value:+m[1],helper:m[2],referencesIncludingDefinition:uses.get(+m[1])}));
            analysis.native.push({variant,name,source:+source,symbol:prefix+id,instructions:instructions.length,calls:calls.length,referenceHelperReferences:references,relocations,referenceLoads:loads.length,unusedReferenceLoads:loads.filter(l=>l.referencesIncludingDefinition===1)});
        }
    }
}
if(fs.existsSync(path.join(output,'results.json'))) {
    const result = JSON.parse(fs.readFileSync(path.join(output,'results.json')));
    analysis.matrix = result.summary.filter(r=>r.workload.endsWith('_256'));
    analysis.slopes = result.summary.filter(r=>r.workload.endsWith('_4096')).map(long=>{
        const short = result.summary.find(r=>r.backend===long.backend && r.workload===long.workload.replace(/4096$/,'16'));
        return {backend:long.backend,mode:long.workload.replace(/_4096$/,''),nsPerAdditionalByte:(long.medianNs-short.medianNs)/4080};
    });
}
if(fs.existsSync(path.join(output,'stock/results.json'))) analysis.stock = JSON.parse(fs.readFileSync(path.join(output,'stock/results.json'))).summary;
for (const [key,file] of [['javaAllocation','java-allocation.log'],['javaNoEscapeAnalysisAllocation','java-no-ea-allocation.log']]) {
    if(fs.existsSync(path.join(output,file))) analysis[key] = fs.readFileSync(path.join(output,file),'utf8').split(/\r?\n/).filter(l=>l.startsWith('ALLOC,')).map(l=>{
        const [,workload,n,bytes]=l.split(',');return {workload,iterations:+n,allocatedBytes:+bytes,bytesPerParse:+bytes/+n};
    });
}
fs.writeFileSync(path.join(output,'analysis.json'),JSON.stringify(analysis,null,2)+'\n');
console.log(JSON.stringify({matrix:analysis.matrix,slopes:analysis.slopes,stock:analysis.stock,native:analysis.native.map(({relocations,...rest})=>rest)},null,2));
