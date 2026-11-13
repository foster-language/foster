// Run AFTER normal timings. Relink identical Foster objects with counted runtime
// helpers; these instrumented elapsed times must never enter the timing report.
const fs = require('node:fs'), path = require('node:path'), cp = require('node:child_process');
const assert = require('node:assert/strict');
const root = path.resolve(__dirname,'../../..'), output = path.join(root,'target/research/scanner-deep-dive-2026-11-10');
const dir = path.join(output,'census'); fs.mkdirSync(dir,{recursive:true});
const original = fs.readFileSync(path.join(output,'current/runtime-library.txt'),'utf8');
const deps = JSON.parse(fs.readFileSync(path.join(path.dirname(original),'dependencies.json'),'utf8'));
let source = fs.readFileSync(path.join(path.dirname(original),'runtime.rs'),'utf8');
function replace(needle,replacement) {
    assert.equal(source.split(needle).length,2,needle);
    source = source.replace(needle,replacement);
}
const increment = index => `SCAN_COUNTERS[${index}].fetch_add(1, std::sync::atomic::Ordering::Relaxed);`;
replace('let pointer = unsafe { alloc_zeroed(layout) };',`let pointer = unsafe { alloc_zeroed(layout) }; ${increment(0)} SCAN_COUNTERS[1].fetch_add(size as u64,std::sync::atomic::Ordering::Relaxed);`);
replace('unsafe { dealloc(pointer as *mut u8, layout) };',`${increment(2)} unsafe { dealloc(pointer as *mut u8, layout) };`);
replace('unsafe { std::ptr::copy_nonoverlapping(source as *const u8, destination as *mut u8, length) };',`${increment(3)} SCAN_COUNTERS[4].fetch_add(length as u64,std::sync::atomic::Ordering::Relaxed); unsafe { std::ptr::copy_nonoverlapping(source as *const u8, destination as *mut u8, length) };`);
for(const [index,signature] of [
    [5,'fn foster_rt_v5_ref_load_i64(reference: usize) -> i64 {'],
    [6,'fn foster_rt_v5_ref_load_ptr(reference: usize) -> usize {'],
    [7,'fn foster_rt_v5_ref_store_i64(reference: usize, value: i64) -> u8 {'],
    [8,'fn foster_rt_v5_ref_load_i32(reference: usize) -> u32 {'],
    [9,'fn foster_rt_v5_ref_load_i8(reference: usize) -> u8 {'],
]) replace(signature,signature+increment(index));
replace('60 => match foster_host().monotonic_nanoseconds() {','60 => match { scan_census_clock(); foster_host().monotonic_nanoseconds() } {');
replace('pub extern "C" fn foster_rt_v5_write_string(value: usize) -> u8 {','pub extern "C" fn foster_rt_v5_write_string(value: usize) -> u8 { scan_census_row(value);');
source += `
static SCAN_COUNTERS: [std::sync::atomic::AtomicU64; 10] = [const { std::sync::atomic::AtomicU64::new(0) }; 10];
static SCAN_PAIR: std::sync::Mutex<(bool,[u64;10],[u64;10])> = std::sync::Mutex::new((false,[0;10],[0;10]));
fn scan_snapshot() -> [u64;10] { std::array::from_fn(|i| SCAN_COUNTERS[i].load(std::sync::atomic::Ordering::Relaxed)) }
fn scan_census_clock() {
    let now = scan_snapshot();
    let mut pair = SCAN_PAIR.lock().unwrap();
    if pair.0 { pair.2 = std::array::from_fn(|i| now[i]-pair.1[i]); }
    else { pair.1 = now; }
    pair.0 = !pair.0;
}
fn scan_census_row(value: usize) {
    let text = unsafe { string_value(value) };
    let fields: Vec<_> = text.split(',').collect();
    if fields.len()==4 && fields[1..].iter().all(|s| s.parse::<u64>().is_ok()) {
        assert!(!SCAN_PAIR.lock().unwrap().0);
        let delta = SCAN_PAIR.lock().unwrap().2;
        eprintln!("CENSUS {{\\\"row\\\":{:?},\\\"counters\\\":{:?}}}", text,delta);
    }
}
pub fn scan_census_finished() {
    let counters = scan_snapshot();
    assert_eq!(counters[0],counters[2],"unreclaimed Foster allocations");
    eprintln!("CENSUS_END {:?}",counters);
}
`;
fs.writeFileSync(path.join(dir,'runtime.rs'),source);
const search = deps.search_paths.flatMap(s=>['-L',s]);
const common = ['--edition=2024','--extern','may='+deps.may,'--extern','mimalloc='+deps.mimalloc,...search];
function run(args,log) {
    const r = cp.spawnSync('C:/Users/jason/.cargo/bin/rustc.exe',args,{cwd:root,encoding:'utf8'});
    fs.writeFileSync(path.join(dir,log),r.stdout+r.stderr); assert.equal(r.status,0,r.stdout+r.stderr);
}
const library = path.join(dir,'libfoster_native_runtime.rlib');
run([...common,'--crate-name','foster_native_runtime','--crate-type','rlib','-C','opt-level=2','-C','codegen-units=1',path.join(dir,'runtime.rs'),'-o',library],'runtime-build.log');
const results = [];
for(const [variant,input,executable] of [
    ['current','current','scanner.exe'],['local-checkpoint','local-checkpoint','scanner.exe'],
    ['stock-current','stock/before','benchmark.exe'],
]) {
    const sourceDir = path.join(output,input), entry = path.join(dir,variant+'-entry.rs');
    let shim = fs.readFileSync(path.join(sourceDir,'entry-source.rs'),'utf8');
    const needle = 'let value = unsafe { foster_native_entry() };'; assert.equal(shim.split(needle).length,2);
    shim = shim.replace(needle,needle+' scan_census_finished();'); fs.writeFileSync(entry,shim);
    const exe = path.join(dir,variant+'.exe');
    run([...common,'--extern','foster_native_runtime='+library,entry,'-C','opt-level=2','-C','link-arg='+path.join(sourceDir,'program.obj'),'-o',exe],variant+'-link.log');
    const r = cp.spawnSync(exe,[],{cwd:root,encoding:'utf8',maxBuffer:8*1024*1024});
    fs.writeFileSync(path.join(dir,variant+'.log'),r.stdout+r.stderr); assert.equal(r.status,0,r.stdout+r.stderr);
    const rows = r.stderr.split(/\r?\n/).filter(l=>l.startsWith('CENSUS ')).map(l=>JSON.parse(l.slice(7))).map(row=>{
        const [workload,n,,sum] = row.row.split(',');
        const expected = variant==='stock-current' ? ({literal16:16,integer9:123456789,scan256:256,trimmed_integer:123456789})[workload] : +workload.split('_').at(-1);
        assert.equal(+sum,+n*expected);
        return {workload,iterations:+n,counters:row.counters,perParse:row.counters.map(x=>x/+n)};
    });
    assert.equal(rows.length,variant==='stock-current' ? 20 : 160);
    assert(r.stderr.includes('CENSUS_END'));
    results.push({variant,rows});
    console.log('Counted identical native object:',variant);
}
fs.writeFileSync(path.join(output,'census.json'),JSON.stringify({columns:['allocations','allocatedBytes','frees','copyCalls','copiedBytes','refLoadI64','refLoadPointer','refStoreI64','refLoadI32','refLoadI8'],results},null,2)+'\n');
