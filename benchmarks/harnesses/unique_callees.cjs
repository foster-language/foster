// Build first, then run paired samples without overlapping compilation and timing.
// node benchmarks/harnesses/unique_callees.cjs BEFORE AFTER OUTPUT_DIRECTORY
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const assert = require('node:assert/strict');
const {spawnSync} = require('node:child_process');
const {performance} = require('node:perf_hooks');
const {createHash} = require('node:crypto');

const root = path.resolve(__dirname, '../..');
const [before, after, output] = process.argv.slice(2, 5).map(p => path.resolve(p));
assert(before && after && output, 'expected BEFORE AFTER OUTPUT_DIRECTORY');
fs.mkdirSync(output, {recursive: true});
process.env.FOSTER_NATIVE_CACHE_DIR ||= path.join(output, 'runtime-cache');
const compilers = {before, after};
const hash = file => createHash('sha256').update(fs.readFileSync(file)).digest('hex');
const median = samples => [...samples].sort((a, b) => a - b)[Math.floor(samples.length / 2)];
const invoke = (exe, args) => {
  const start = performance.now();
  const result = spawnSync(exe, args, {cwd: root, encoding: 'utf8', timeout: 180000});
  assert.equal(result.status, 0, result.stderr || String(result.error));
  return {ms: performance.now() - start, result: result.stdout.trim()};
};
const selected = process.argv.slice(5);
const uniqueCount = Number(process.env.FOSTER_UNIQUE_BENCH_ITERATIONS || 2000000);
assert(Number.isSafeInteger(uniqueCount) && uniqueCount > 0 && uniqueCount <= 20000000, 'invalid unique iteration count');
const uniqueExpected = (BigInt(uniqueCount) * (BigInt(uniqueCount) + 1n) / 2n).toString();
const allCases = [
  {name: 'record_unique_call', count: uniqueCount, expected: uniqueExpected},
  {name: 'record_unique_call_alloc', count: uniqueCount, expected: uniqueExpected},
  {name: 'record_flow_loop', count: 2000000, expected: '2000001000000'},
  {name: 'record_flow_branch', count: 2000000, expected: '2000002000000'},
  {name: 'record_flow_call', count: 2000000, expected: '2000001000000'},
  {name: 'record_flow_call_reuse', count: 2000000, expected: '2000001000000'},
  {name: 'record_flow_alias', count: 2000000, expected: '2000001000000'},
  {name: 'scalar', count: 2000000, expected: '1999999000000'},
];
assert(selected.every(name => allCases.some(c => c.name === name)), 'unknown benchmark case');
const cases = allCases.filter(c => selected.length === 0 || selected.includes(c.name));
const report = {
  date: new Date().toISOString(), cpu: os.cpus()[0].model,
  platform: `${os.platform()} ${os.release()} ${os.arch()}`,
  compilerPaths: compilers,
  driverSourceHash: hash(path.join(root, 'tools/profiling/uniqueness_compiler.rs')),
  compilerHashes: Object.fromEntries(Object.entries(compilers).map(([k, v]) => [k, hash(v)])),
  note: 'Release compilers, optimized native executables. All artifacts built before runtime timing. Three alternating build pairs after cache warmup; nine alternating execution pairs after two warmups. Timings include process startup, printing, and cleanup. Every result checked.',
  cases: [],
};
for (const spec of cases) {
  let source = fs.readFileSync(path.join(root, 'benchmarks/native_runtime', `${spec.name}.fos`), 'utf8');
  if (spec.count) source = source.replace('index < 100000', `index < ${spec.count}`);
  const input = path.join(output, `${spec.name}.fos`);
  fs.writeFileSync(input, source);
  const row = {...spec, sourceHash: hash(input), variants: {}};
  for (const [variant, compiler] of Object.entries(compilers)) {
    const executable = path.join(output, `${spec.name}-${variant}.exe`);
    invoke(compiler, ['build', input, '--native', '-o', executable]);
    assert.equal(invoke(executable, []).result, spec.expected);
    row.variants[variant] = {executable, executableBytes: fs.statSync(executable).size, buildMs: [], runtimeMs: []};
  }
  for (let sample = 0; sample < 3; sample++) {
    for (const variant of sample % 2 ? ['after', 'before'] : ['before', 'after']) {
      const entry = row.variants[variant];
      entry.buildMs.push(invoke(compilers[variant], ['build', input, '--native', '-o', entry.executable]).ms);
    }
  }
  report.cases.push(row);
}
// Keep the measurement phase free of compilation and linking.
for (const row of report.cases) {
  for (let warmup = 0; warmup < 2; warmup++) {
    for (const entry of Object.values(row.variants)) assert.equal(invoke(entry.executable, []).result, row.expected);
  }
  for (let sample = 0; sample < 9; sample++) {
    for (const variant of sample % 2 ? ['after', 'before'] : ['before', 'after']) {
      const entry = row.variants[variant];
      const result = invoke(entry.executable, []);
      assert.equal(result.result, row.expected);
      entry.runtimeMs.push(result.ms);
    }
  }
  for (const entry of Object.values(row.variants)) {
    entry.medianBuildMs = median(entry.buildMs);
    entry.medianRuntimeMs = median(entry.runtimeMs);
  }
  row.speedup = row.variants.before.medianRuntimeMs / row.variants.after.medianRuntimeMs;
  console.log(JSON.stringify({name: row.name, speedup: row.speedup, beforeMs: row.variants.before.medianRuntimeMs, afterMs: row.variants.after.medianRuntimeMs}));
}
fs.writeFileSync(path.join(output, 'results.json'), JSON.stringify(report, null, 2) + '\n');
