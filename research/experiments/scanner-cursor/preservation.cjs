const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-cursor-2026-11-12');
const compiler=path.join(base,'after-compiler.exe');
const source=fs.readFileSync(path.join(__dirname,'preservation.fos'),'utf8');
const env={...process.env,FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')};
const rows=[];
for(const failure of [false,true]) {
    const dir=path.join(base,'preservation-'+failure);fs.mkdirSync(path.join(dir,'src'),{recursive:true});
    fs.writeFileSync(path.join(dir,'foster.toml'),'[package]\nname = "cursor-preservation"\n[dependencies]\ntaker = { path = "../../../../../taker_foster" }\n');
    fs.writeFileSync(path.join(dir,'src/main.fos'),failure?source.replace('println(c)','if c == \'λ\' panic("callback stopped")\n            println(c)'):source);
    for(const optimize of [false,true]) {
        const exe=path.join(dir,'scan-'+optimize+'.exe');
        const options=optimize?[]:['--no-optimize'];
        for(const [backend,args] of [['vm',['run',dir,...options]],['build',['build',dir,'--native','-o',exe,...options]],['native',[]]]) {
            const run=cp.spawnSync(backend==='native'?exe:compiler,args,{cwd:root,env,encoding:'utf8'});
            const log=`preservation-${failure}-${optimize}-${backend}.log`;
            fs.writeFileSync(path.join(base,log),run.stdout+run.stderr);
            if(backend==='build')assert.equal(run.status,0,run.stdout+run.stderr);
            else {
                assert.equal(run.stdout.replaceAll('\r','').trim(),failure?'a\n9\n7':'a\nλ\n🙂\n!\n100\n9\n7\n42',log);
                if(failure){assert.notEqual(run.status,0);assert(run.stderr.includes('callback stopped'),log);}
                else assert.equal(run.status,0,run.stdout+run.stderr);
            }
            rows.push({failure,optimize,backend,status:run.status,log});
        }
    }
}
fs.writeFileSync(path.join(base,'preservation.json'),JSON.stringify(rows,null,2)+'\n');
console.log('VM/native, optimized/unoptimized: Unicode, nonzero starts, independent frames, callback order and failure cleanup passed.');
