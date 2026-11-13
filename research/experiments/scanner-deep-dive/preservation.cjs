const fs = require('node:fs'), path = require('node:path'), cp = require('node:child_process');
const assert = require('node:assert/strict');
const root = path.resolve(__dirname,'../../..'), output = path.join(root,'target/research/scanner-deep-dive-2026-11-10');
const compiler = path.join(root,'target/bulk-copy-validation/debug/foster.exe');
const source = fs.readFileSync(path.join(root,'research/experiments/call-regions/preservation.fos'),'utf8').replaceAll('\r\n','\n');
const extra = `    let observed = take_while((c: &CodePoint) -> {
        println(c)
        c != '!'
    })
    let cursor = input("aλ🙂!tail")
    let result = observed(cursor)
    branch result {
        ParseResult.Match(found) -> {
            assert(found.value == "aλ🙂")
            assert(found.input.position == 3 && found.input.byte_position == 7)
            assert(cursor.position == 0 && cursor.byte_position == 0)
        }
        ParseResult.Failed(_) -> { assert(false) }
    }
`;
const env = {...process.env,FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')};
for (const variant of ['current','local-checkpoint']) {
    const dir = path.join(output,variant,'preservation'); fs.mkdirSync(path.join(dir,'src'),{recursive:true});
    const dep = variant === 'current' ? path.resolve(root,'../taker_foster') : path.join(output,'taker-local-checkpoint');
    fs.writeFileSync(path.join(dir,'foster.toml'),`[package]\nname = "scanner-preservation"\n[dependencies]\ntaker = { path = "${path.relative(dir,dep).replaceAll('\\','/')}" }\n`);
    fs.writeFileSync(path.join(dir,'src/main.fos'),source.replace('    42\n}',extra+'    42\n}'));
    for (const [label,args] of [['vm',['run',dir]],['build',['build',dir,'--native','-o',path.join(dir,'preservation.exe')]],['native',[]]]) {
        const result = cp.spawnSync(label==='native' ? path.join(dir,'preservation.exe') : compiler,args,{env,encoding:'utf8',cwd:root});
        fs.writeFileSync(path.join(output,`${variant}-preservation-${label}.log`),result.stdout+result.stderr);
        assert.equal(result.status,0,result.stdout+result.stderr);
        if (label!=='build') assert.equal(result.stdout.replaceAll('\r','').trim(),'a\nλ\n🙂\n!\n42');
    }
}
console.log('Unicode, rejected suffix, callback count, cursor positions, overflow, frames: both VM/native variants return 42');
