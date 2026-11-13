// Diagnostic for the erased pure-callable dispatch regression. Run timing only
// after other tests/builds finish. The regressed executable is retained from
// the preceding audit; its compiler snapshot is not reconstructed here.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process');
const assert=require('node:assert/strict'),crypto=require('node:crypto');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/alias-storage-2026-11-11');
const source=path.join(__dirname,'pure-callable.fos'),fixed=path.join(base,'fixed-pure.exe');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const median=xs=>[...xs].sort((a,b)=>a-b)[Math.floor(xs.length/2)];
function run(exe,args=[]) {
    const start=process.hrtime.bigint(),r=cp.spawnSync(exe,args,{cwd:root,encoding:'utf8',env:{...process.env,FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')}});
    assert.equal(r.status,0,r.stderr);return {milliseconds:Number(process.hrtime.bigint()-start)/1e6,checksum:r.stdout.trim()};
}
if(process.argv[2]==='build')run(path.join(base,'after-compiler.exe'),['build',source,'--native','-o',fixed]);
else if(process.argv[2]==='measure') {
    const variants={baseline:path.join(root,'target/readonly-alias-audit/baseline-pure.exe'),regressed:path.join(base,'regressed-pure.exe'),fixed};
    const samples=[];
    for(const exe of Object.values(variants))assert.equal(run(exe).checksum,'200000030000000');
    const names=Object.keys(variants);
    for(let fork=0;fork<9;fork++)for(let i=0;i<names.length;i++) {
        const variant=names[(fork+i)%names.length],sample={variant,fork,...run(variants[variant])};
        assert.equal(sample.checksum,'200000030000000');samples.push(sample);
    }
    const report={sourceSha256:hash(source),executableHashes:Object.fromEntries(Object.entries(variants).map(([k,v])=>[k,hash(v)])),samples,
        medianMs:Object.fromEntries(names.map(n=>[n,median(samples.filter(s=>s.variant===n).map(s=>s.milliseconds))])),
        limitations:['Process wall time includes startup. Nine rotated forks following one warmup each; 20 million calls per process.',
            'Regressed executable retained from the preceding audit; comparison is diagnostic, not a rebuilt compiler-source ablation.']};
    fs.writeFileSync(path.join(base,'pure-results.json'),JSON.stringify(report,null,2)+'\n');console.log(report.medianMs);
} else throw Error('Choose build or measure');
