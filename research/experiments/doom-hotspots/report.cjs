// Add reproducible provenance, validation and source-backed interpretation.
const fs=require('node:fs'),path=require('node:path'),cp=require('node:child_process'),crypto=require('node:crypto'),os=require('node:os'),assert=require('node:assert/strict');
const root=path.resolve(__dirname,'../../..'),base=path.join(root,'target/research/doom-hotspots-2026-11-12');
const hash=f=>crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const output=path.join(root,'research/results/doom-hotspots-2026-11-12.json'),r=JSON.parse(fs.readFileSync(output));
const log=f=>fs.readFileSync(path.join(root,'target',f),'utf8').trim();
const summary=f=>[...log(f).matchAll(/^test result: ok\.[^\r\n]+/gm)].map(m=>m[0]);
const full=summary('borrowed-bool-native.log'),focused=summary('doom-fixes-focused.log'),docs=summary('doom-fixes-documentation.log');
assert(full[0].includes('184 passed; 0 failed; 4 ignored'));assert(focused[0].includes('2 passed; 0 failed'));assert(docs[0].includes('2 passed; 0 failed'));
assert(log('doom-bool-repro-vm.log')==='42');assert(log('doom-bool-repro-native.log').includes('expected Bool/i8'));
assert(log('doom-bool-repro-fixed.log').endsWith('42'));assert(log('doom-c-bytes-fixed.log').endsWith('100\n7\n42')||log('doom-c-bytes-fixed.log').replaceAll('\r','').endsWith('100\n7\n42'));
r.validation={fullNativeAfterBooleanFix:full,focusedAfterBothFinalFixes:focused,documentationAfterBothFixes:docs,
    nativeCoverageNote:'The full 184-test suite ran after the Boolean fix. After the additional C argument fix, both new regressions ran in native optimized/unoptimized success and failure modes with allocation ledgers. They cover 185 distinct enabled native tests in total; a second complete-suite run after the packet change is not claimed.',
    doomProjectTests:log('doom-hotspots-project-tests.log'),originalDoomBuild:log('doom-original-fixed-build.log'),
    originalDoomRun:fs.readFileSync(path.join(base,'original-verified.log'),'utf8').trim(),
    minimalBooleanBefore:{vm:log('doom-bool-repro-vm.log'),native:log('doom-bool-repro-native.log')},minimalBooleanAfter:log('doom-bool-repro-fixed.log'),
    packetRegressionAfter:log('doom-c-bytes-fixed.log')};
r.compilerFixes=[
    {problem:'Native branch legalization retained a borrowed Boolean iterator element as a pointer instead of reading its value.',
     change:'Branches load borrowed scalar pointees before testing and before either edge releases owners. Assertions receive the same scalar conversion.',
     files:['compiler/native/src/native/legalize/function.rs','compiler/native/src/native/legalize/instructions.rs','tests/fixtures/programs/native_borrowed_bool_conditions.fos'],
     coverage:'if, while, value selection, empty/mixed Boolean lists, callback alias mutation, true/false assertions and failure cleanup; VM/native agreement in both optimization modes.'},
    {problem:'CArgumentsBytes interpreted a borrowed Bytes address using the byte-buffer header layout, preventing native Doom from building.',
     change:'Resolve the native reference receiver first, then use the actual Bytes value and layout. Preserve packet encoding, snapshots and cleanup.',
     files:['compiler/native/src/native/c_arguments.rs','tests/fixtures/programs/native_borrowed_c_argument_bytes.fos'],
     coverage:'Embedded NUL, byte 255, UTF-8 lambda plus terminator, empty input, buffer growth, preserved source/reply snapshots and failure cleanup.'}
];
r.revertedWrapperScalarReplacementRestored=false;
r.experimentHashes=Object.fromEntries(fs.readdirSync(__dirname).filter(f=>/\.(rs|cjs|py|ps1|fos)$/.test(f)).map(f=>[f,hash(path.join(__dirname,f))]));
r.environment={cpu:os.cpus()[0].model,os:`${os.platform()} ${os.release()} ${os.arch()}`,
    graphics:fs.readFileSync(path.join(base,'normal-0.log'),'utf8').split(/\r?\n/).filter(l=>/> (Vendor|Renderer|Version):/.test(l))};
const sources=cp.execFileSync('rg',['--files','compiler','bytecode','runtime','host','library'],{cwd:root,encoding:'utf8'}).trim().split(/\r?\n/).filter(f=>/\.(rs|fos)$/.test(f));
const gameSources=cp.execFileSync('rg',['--files','../foster-doom/src','../foster-raylib/src'],{cwd:root,encoding:'utf8'}).trim().split(/\r?\n/).filter(f=>f.endsWith('.fos'));
r.sourceHashes=Object.fromEntries([...sources,...gameSources,...fs.readdirSync(path.join(base,'consumer/src')).filter(f=>f.endsWith('.fos')).map(f=>path.relative(root,path.join(base,'consumer/src',f))),...fs.readdirSync(base).filter(f=>f.endsWith('.dll')).map(f=>path.relative(root,path.join(base,f)))].map(f=>[f.replaceAll('\\','/'),hash(path.resolve(root,f))]));
r.artifactHashes=Object.fromEntries(['profile.exe','doom.exe','program.obj','entry-source.rs','native.map','symbols.tsv','timings.json',...Array.from({length:7},(_,i)=>`profile-${i}.json`)].map(f=>[f,hash(path.join(base,f))]));
const t=r.timings.median;
r.interpretation={
    medianStageMs:{wholeFrame:t.msPerFrame,simulationAndAudio:t.updateMsPerFrame,renderCommands:t.drawMsPerFrame,renderScopeOutsideCommands:t.presentationMsPerFrame},
    stageCaution:'These are medians of each stage separately; they need not sum exactly. Render-command time includes bridge calls and driver execution/waits, not just Foster CPU work. Outside-command time includes BeginDrawing and scoped EndDrawing/presentation/events.',
    steadyState:'Rendering dominates the observed frame budget; simulation/audio is a small fraction. Main-thread waiting/window-system samples are prominent. CPU location samples cannot establish GPU saturation or identify the caller of each wait without stacks.',
    startup:'Mesh preparation takes about 0.30 seconds. renderer.float_bytes iterates a new Bytes value for every scalar. Float.to_f32_le_bytes currently encodes eight Int bytes, slices four, then BytesIterator emits individual octets; vertex also creates a nine-Float temporary list. Samples identify this packing path, allocation/free and memory copying.',
    control:'Every final normal/profile run completes 1200 active gameplay frames with seed 7, two kills and 50 HP. The last 1140 frames are the steady sampling phase; no game-over idle screen dominates the profile.'
};
for(const p of r.profiles)assert(p.metrics.ACTIVE===1200&&p.metrics.kills===2&&p.metrics.HP===50);
r.recommendations=[
    {priority:1,target:'Startup mesh serialization',proposal:'Allocate the final packed buffer once and append binary32 words directly, avoiding eight-byte Int encoding, slicing, per-scalar Bytes iteration and the nine-element temporary list.',
     preserve:'Exact little-endian vertex layout, binary32 rounding/subnormals/signed zero/canonical NaN, buffer ownership and GPU upload lifetime.',
     limit:'Targets startup and map changes; meshes already upload once, so it is not a per-frame optimization.'},
    {priority:2,target:'Frame command submission and FFI serialization',proposal:'Measure draw/HUD call counts, pre-size fixed C argument packets in generated bindings, batch compatible HUD/mesh operations and investigate typed matrix/vector argument packing.',
     preserve:'Resource leases, callbacks, failure propagation, exact draw order and scoped graphics cleanup.',
     limit:'Bridge, allocation and copy self samples support investigating overhead, but render-command wall time also includes driver work; no speedup or exclusive bridge percentage is inferred.'},
    {priority:3,target:'Presentation and window/driver behavior',proposal:'Use a GPU/presentation trace and controlled window focus to distinguish GPU execution, command synchronization and event/presentation waits.',
     limit:'The CPU sampler reports locations including waits, not GPU timings. A faster GPU or disabled synchronization is not justified by these measurements alone.'},
    {priority:4,target:'Gameplay simulation',proposal:'Defer broad AI/ownership rewrites for this five-enemy workload. Profile a separate higher-enemy-count or collision stress scene if simulation scalability becomes the target.',
     limit:'Simulation/audio averages only a few hundredths of a millisecond here. Inline poll/reference checks can be charged to generated callers, but out-of-line helpers are not prominent sampled hotspots.'}
];
r.initializationFailure={status:'0xC0000008',phase:'Window initialization, before any PROFILE_FRAMES marker',
    cause:'Unconfirmed; no attribution to the compiler, raylib or Windows is established.',
    evidence:'An earlier split-timer batch completed four runs, then one process failed during window initialization. That incomplete batch is preserved under split-timer-initial-attempts and was not used as the final five-run timing set. Three immediate repeat runs, the final five normal runs and final seven profiles completed.',
    repeatChecks:JSON.parse(fs.readFileSync(path.join(base,'repeat.json')))};
r.reproduction=[
    'Build the checkout compiler and matching foster rlib; set FOSTER_NATIVE_CACHE_DIR=target/native-runtime-cache.',
    'python research/experiments/doom-hotspots/prepare.py',
    'Format/check target/research/doom-hotspots-2026-11-12/consumer with the checkout compiler.',
    'Use the existing capture.exe RUSTC wrapper with FOSTER_RESEARCH_ACTOR=0 and FOSTER_RESEARCH_RUSTC pointing to rustc; build the consumer natively as doom.exe in the experiment directory.',
    'Compile symbols.rs against the matching foster rlib and emit symbols.tsv for the exact consumer.',
    'node research/experiments/doom-hotspots/profile.cjs relink',
    'With builds/tests stopped: node research/experiments/doom-hotspots/profile.cjs measure',
    'Run sample.ps1 seven times with profile.exe, native.map and --benchmark, saving profile-0.json through profile-6.json.',
    'node research/experiments/doom-hotspots/profile.cjs analyze',
    'node research/experiments/doom-hotspots/report.cjs'
];
fs.writeFileSync(output,JSON.stringify(r,null,2)+'\n');
console.log(JSON.stringify({timings:r.timings.median,frameSamples:r.phases.frames.samples,startupSamples:r.phases.startup.samples,validation:{full,focused,docs},initializationFailure:r.initializationFailure.status},null,2));
