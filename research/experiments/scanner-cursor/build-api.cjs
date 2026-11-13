// Build the benchmark through current compiler APIs while embedded CLI tools rebuild.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process'),assert=require('node:assert/strict'),crypto=require('node:crypto');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/scanner-cursor-2026-11-12');
const deps=path.join(root,'target/bulk-copy-validation/debug/deps');
const latest=prefix=>fs.readdirSync(deps).filter(n=>n.startsWith(prefix)&&n.endsWith('.rlib')).map(n=>path.join(deps,n)).sort((a,b)=>fs.statSync(b).mtimeMs-fs.statSync(a).mtimeMs)[0];
const core=latest('libfoster_compiler_core-'),native=latest('libfoster_compiler_native-');
const driver=path.join(base,'api-compiler.exe');
function run(cmd,args,env,log) {
    const r=cp.spawnSync(cmd,args,{cwd:root,encoding:'utf8',maxBuffer:16*1024*1024,env});
    fs.writeFileSync(path.join(base,log),r.stdout+r.stderr);assert.equal(r.status,0,r.stdout+r.stderr);
}
fs.mkdirSync(path.join(base,'after'),{recursive:true});
run('rustc',['--edition=2024',path.join(__dirname,'native_build.rs'),'--extern','foster_compiler_core='+core,'--extern','foster_compiler_native='+native,'-L','dependency='+deps,'-L','native=C:/Users/jason/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/windows_x86_64_msvc-0.52.6/lib','-o',driver],process.env,'api-compiler-build.log');
const env={...process.env,RUSTC:path.join(root,'target/research/scanner-deep-dive-2026-11-10/capture.exe'),FOSTER_RESEARCH_RUSTC:'C:/Users/jason/.cargo/bin/rustc.exe',FOSTER_RESEARCH_ACTOR:'0',FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache'),SCANNER_EMIT_IR:'1'};
run(driver,[path.join(base,'consumer'),path.join(base,'after/scanner.exe')],env,'api-benchmark-build.log');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
fs.writeFileSync(path.join(base,'api-build.json'),JSON.stringify({timestamp:new Date().toISOString(),core,native,coreSha256:hash(core),nativeSha256:hash(native),driverSha256:hash(driver),objectSha256:hash(path.join(base,'after/program.obj'))},null,2)+'\n');
console.log('Current compiler API benchmark built.');
