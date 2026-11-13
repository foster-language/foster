// Build all variants first. Run `node .../benchmark.cjs build`, then `... measure`.
// Diagnostic ASCII kernels intentionally do not replace the Unicode Taker API.
const fs = require('node:fs'), path = require('node:path'), os = require('node:os');
const cp = require('node:child_process'), crypto = require('node:crypto'), assert = require('node:assert/strict');
const root = path.resolve(__dirname, '../../..');
const output = path.join(root, 'target/research/scanner-deep-dive-2026-11-10');
const compiler = path.join(root, 'target/bulk-copy-validation/debug/foster.exe');
const taker = path.resolve(root, '../taker_foster');
const javaHome = process.env.SCANNER_JAVA_HOME || 'C:/Program Files/Java/jdk-21';
const java = path.join(javaHome, 'bin/java.exe'), javac = path.join(javaHome, 'bin/javac.exe');
const classpath = [path.join(output,'driver-classes'),path.join(output,'library-classes')].join(path.delimiter);
const lengths = [1, 16, 256, 4096], forks = 3;
const modes = ['full_text', 'full_count', 'prefix_text', 'reuse_input', 'ref_index', 'local_index', 'value_callback', 'inline_range'];
const hash = file => crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const files = dir => fs.readdirSync(dir, {withFileTypes:true}).flatMap(e => e.isDirectory() ? files(path.join(dir,e.name)) : [path.join(dir,e.name)]);
const median = xs => [...xs].sort((a,b) => a-b)[Math.floor(xs.length/2)];
async function run(command, args, log, env = process.env) {
    const child = cp.spawn(command, args, {cwd:root, env, stdio:['ignore','pipe','pipe']});
    let text = '';
    child.stdout.on('data', x => text += x); child.stderr.on('data', x => text += x);
    const code = await new Promise((resolve,reject) => { child.on('error',reject); child.on('close',resolve); });
    if (log) fs.writeFileSync(path.join(output,log), text);
    assert.equal(code,0,`${command}: ${text}`);
    return text;
}
function source() {
    let s = fs.readFileSync(path.join(__dirname,'kernels.fos'),'utf8');
    for (const [mode,call] of Object.entries({
        ref_index:'referenced_index(data, predicate, end)',
        local_index:'local_index(data, predicate)',
        value_callback:'value_callback(data, predicate)',
        inline_range:'inline_range(data)',
    })) {
        const signature = mode === 'value_callback' ? ', predicate: &func(CodePoint) -> Bool' : mode === 'inline_range' ? '' : ', predicate: &CharPredicate';
        s += `\nfunc batch_${mode}(data: &Bytes${signature}, iterations: Int) -> Int {\nlet sum = 0\nlet index = 0\nlet end = 0\nwhile index < iterations {\nsum = sum + ${call}\nindex = index + 1\n}\nsum\n}\n`;
    }
    s += '\nfunc main() -> Int {\nlet parser = take_while(lower_predicate())\nlet counter = count_while(lower_predicate())\nlet predicate = lower_predicate()\nlet value_predicate = (c: CodePoint) -> c >= \'a\' && c <= \'z\'\n';
    for (const length of lengths) {
        const text = 'abcdefghijklmnopqrstuvwxyz'.repeat(Math.ceil(length/26)).slice(0,length);
        s += `:case_${length} {\nlet text = "${text}"\nlet partial = text + "!"\nlet cursor = input(text)\nlet data = text.bytes\n`;
        const calls = {
            full_text:'full_text(parser, text, n)', full_count:'full_count(counter, text, n)',
            prefix_text:'prefix_text(parser, partial, n)', reuse_input:'reuse_input(parser, cursor, n)',
            ref_index:'batch_ref_index(data, predicate, n)', local_index:'batch_local_index(data, predicate, n)',
            value_callback:'batch_value_callback(data, value_predicate, n)', inline_range:'batch_inline_range(data, n)',
        };
        for (const mode of modes) {
            const captures = [...new Set(calls[mode].match(/\b(parser|counter|cursor|text|partial|data|predicate|value_predicate)\b/g))];
            s += `measure("${mode}_${length}", ${length}, [${captures.map(v=>'& '+v).join(', ')}] (n: Int) -> ${calls[mode]})\n`;
        }
        s += '}\n';
    }
    return s + '0\n}\n';
}
async function build() {
    fs.mkdirSync(output,{recursive:true});
    const snapshot = path.join(output,'taker-local-checkpoint');
    fs.mkdirSync(snapshot,{recursive:true});
    fs.cpSync(path.join(taker,'src'),path.join(snapshot,'src'),{recursive:true});
    fs.copyFileSync(path.join(taker,'foster.toml'),path.join(snapshot,'foster.toml'));
    const chars = path.join(snapshot,'src/chars.fos');
    const original = fs.readFileSync(chars,'utf8');
    const start = original.indexOf('func matching_prefix_end('), end = original.indexOf('\n/// Copies the matching scalar prefix',start);
    assert(start >= 0 && end > start);
    const body = original.slice(start,end);
    let local = body.replace('    end = cursor.byte_position','    let offset = cursor.byte_position')
        .replaceAll('while end <','while offset <').replaceAll('bytes[end]','bytes[offset]')
        .replaceAll('restore(end)','restore(offset)').replaceAll('        end = branch','        offset = branch')
        .replaceAll('-> end + 1','-> offset + 1').replace('    count\n}', '    end = offset\n    count\n}');
    assert.notEqual(local,body); assert(local.includes('end = offset'));
    fs.writeFileSync(chars,original.slice(0,start)+local+original.slice(end));
    const env = {...process.env, RUSTC:path.join(output,'capture.exe'), FOSTER_RESEARCH_RUSTC:'C:/Users/jason/.cargo/bin/rustc.exe', FOSTER_RESEARCH_ACTOR:'0', FOSTER_NATIVE_CACHE_DIR:path.join(root,'target/native-runtime-cache')};
    await run('rustc',['--edition=2024','-O',path.join(root,'research/experiments/actor-regression/rustc_capture.rs'),'-o',env.RUSTC],'capture-build.log');
    if (!process.argv.includes('--reuse-native')) for (const [variant,dependency] of [['current',taker],['local-checkpoint',snapshot]]) {
        const dir = path.join(output,variant), consumer = path.join(dir,'consumer');
        fs.mkdirSync(path.join(consumer,'src'),{recursive:true});
        fs.writeFileSync(path.join(consumer,'foster.toml'),`[package]\nname = "scanner-dive"\n[dependencies]\ntaker = { path = "${path.relative(consumer,dependency).replaceAll('\\','/')}" }\n`);
        const main = path.join(consumer,'src/main.fos'); fs.writeFileSync(main,source());
        await run(compiler,['fmt',main],`${variant}/format.log`);
        await run(compiler,['check',consumer],`${variant}/check.log`);
        await run(compiler,['build',consumer,'--native','-o',path.join(dir,'scanner.exe')],`${variant}/build.log`,env);
        await run(compiler,['build',consumer,'--native','--emit','native-ir'],`${variant}/native.ir`);
        await run('C:/Program Files/LLVM/bin/llvm-objdump.exe',['-dr',path.join(dir,'program.obj')],`${variant}/assembly.txt`);
    }
    const classes = path.join(output,'driver-classes'), libraryClasses = path.join(output,'library-classes');
    fs.mkdirSync(classes,{recursive:true}); fs.mkdirSync(libraryClasses,{recursive:true});
    const javaSources = files(path.resolve(root,'../taker/taker/src/main/java')).filter(f => f.endsWith('.java'));
    // Compile the sealed modular library first; the measurement driver lives on
    // the classpath and can use the JDK management modules without editing Taker.
    await run(javac,['--release','21','-d',libraryClasses,...javaSources],'java-library-build.log');
    await run(javac,['--release','21','-cp',libraryClasses,'-d',classes,path.join(__dirname,'ScannerDive.java')],'java-build.log');
    const inputs = [...javaSources,...files(path.join(taker,'src')),path.join(taker,'foster.toml'),...files(__dirname)].filter(f => fs.statSync(f).isFile());
    const compilerInputs = ['compiler','runtime','library'].flatMap(d => files(path.join(root,d))).filter(f => /\.(rs|fos)$/.test(f));
    const metadata = {timestamp:new Date().toISOString(),cpu:os.cpus()[0].model,platform:`${os.platform()} ${os.release()} ${os.arch()}`,compilerSha256:hash(compiler),javaVersion:await run(java,['-version']),forks,lengths,modes,sourceHashes:Object.fromEntries(inputs.map(f => [path.relative(root,f).replaceAll('\\','/'),hash(f)])),compilerSourceHashes:Object.fromEntries(compilerInputs.map(f => [path.relative(root,f).replaceAll('\\','/'),hash(f)])),variants:{}};
    for (const variant of ['current','local-checkpoint']) metadata.variants[variant] = {exe:hash(path.join(output,variant,'scanner.exe')),object:hash(path.join(output,variant,'program.obj')),source:hash(path.join(output,variant,'consumer/src/main.fos'))};
    metadata.localCheckpointSource = fs.readFileSync(chars,'utf8');
    fs.writeFileSync(path.join(output,'build.json'),JSON.stringify(metadata,null,2)+'\n');
    console.log('Built scanner variants:',output);
}
async function measure() {
    const built = JSON.parse(fs.readFileSync(path.join(output,'build.json'))), samples = [];
    assert.equal(hash(compiler),built.compilerSha256);
    for (const [file,expected] of Object.entries(built.sourceHashes)) assert.equal(hash(path.resolve(root,file)),expected,file);
    for (const [file,expected] of Object.entries(built.compilerSourceHashes)) assert.equal(hash(path.resolve(root,file)),expected,file);
    const backends = ['java','current','local-checkpoint'];
    for (let fork = 0; fork < forks; fork++) {
        const order = [...backends.slice(fork),...backends.slice(0,fork)];
        for (const backend of order) {
            const isJava = backend === 'java';
            if (!isJava) assert.equal(hash(path.join(output,backend,'scanner.exe')),built.variants[backend].exe);
            const text = await run(isJava ? java : path.join(output,backend,'scanner.exe'),isJava ? ['-Xms256m','-Xmx256m','-cp',classpath,'ScannerDive'] : [],`${backend}-${fork}.log`);
            const rows = text.split(/\r?\n/).filter(s => /^[a-z_]+_\d+,\d+,\d+,\d+$/.test(s)).map(line => {
                const [workload,iterations,elapsedNs,checksum] = line.split(',');
                const n = Number(iterations), ns = Number(elapsedNs), sum = Number(checksum), length = Number(workload.split('_').at(-1));
                assert.equal(sum,n*length); assert(n>0 && ns>0 && Number.isSafeInteger(sum));
                return {fork,backend,workload,iterations:n,elapsedNs:ns,checksum:sum,nsPerParse:ns/n};
            });
            assert.equal(rows.length,(isJava ? 6 : 8)*lengths.length*5);
            samples.push(...rows);
            fs.writeFileSync(path.join(output,'partial.json'),JSON.stringify(samples,null,2));
            console.log(JSON.stringify({fork,backend,scan256:median(rows.filter(r => r.workload==='full_text_256').map(r => r.nsPerParse))}));
        }
    }
    const summary = [];
    for (const backend of backends) for (const workload of [...new Set(samples.filter(r => r.backend===backend).map(r => r.workload))]) {
        const forkMedians = Array.from({length:forks},(_,fork) => median(samples.filter(r => r.backend===backend && r.workload===workload && r.fork===fork).map(r => r.nsPerParse)));
        summary.push({backend,workload,medianNs:median(forkMedians),forkMedians,min:Math.min(...forkMedians),max:Math.max(...forkMedians)});
    }
    const result = {...built,samples,summary};
    fs.writeFileSync(path.join(output,'results.json'),JSON.stringify(result,null,2)+'\n');
    fs.writeFileSync(path.join(root,'research/results/scanner-deep-dive-2026-11-10.json'),JSON.stringify(result,null,2)+'\n');
    console.log(JSON.stringify(summary.filter(r => r.workload.endsWith('_256')),null,2));
}
async function diagnostics() {
    const args = ['-Xms256m','-Xmx256m','-cp',classpath,'ScannerDive','--alloc'];
    await run(java,args,'java-allocation.log');
    await run(java,['-XX:-DoEscapeAnalysis',...args],'java-no-ea-allocation.log');
    await run(java,['-XX:+UnlockDiagnosticVMOptions','-XX:+PrintInlining',...args],'java-inlining.log');
}
({build,measure,diagnostics}[process.argv[2]] || (() => {throw Error('Choose build, measure, or diagnostics');}))().catch(e => {console.error(e);process.exitCode=1;});
