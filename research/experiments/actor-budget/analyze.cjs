const fs = require('node:fs'), path = require('node:path'), crypto = require('node:crypto'), assert = require('node:assert/strict');
const repo = path.resolve(__dirname, '../../..'), root = path.join(repo, 'target/research/taker-actor-budget');
const hash = f => crypto.createHash('sha256').update(fs.readFileSync(f)).digest('hex');
const read = f => JSON.parse(fs.readFileSync(path.join(root, f), 'utf8'));
const ordinary = read('run/results.json'), actor = read('actor-run/results.json');
for (const r of [ordinary, actor]) {
  assert.equal(r.samples.length, 420);
  assert.equal(r.summary.length, 12);
  assert.equal(r.beforeCompilerSha256, '713cb65c1da67995e1babf948bcd8bba4c4cab8c1a790b80670f27ebfef41b8e');
  assert.equal(r.compilerSha256, hash(path.join(root, 'compiler.exe')));
}
assert.deepEqual(ordinary.sourceHashes, actor.sourceHashes);
const logs = ['native-tests.log', 'actor_budget_dispatch-tests.log', 'coalesced_polls-tests.log', 'failure_cache-tests.log', 'polling-tests-tests.log', 'boundary_tests-tests.log', 'abi-tests.log', 'runtime-tests.log', 'documentation-tests.log'];
const tests = new Set();
for (const log of logs) {
  const s = fs.readFileSync(path.join(root, log), 'utf8');
  assert.match(s, /test result: ok\./);
  assert.doesNotMatch(s, /test result: FAILED/);
  for (const m of s.matchAll(/^test (.+) \.\.\. ok$/gm)) tests.add(m[1]);
}
assert.equal(tests.size, 95);
const previous = JSON.parse(fs.readFileSync(path.join(repo, 'research/results/taker-failure-scheduling.json'), 'utf8'));
const implementationHashes = {};
for (const f of Object.keys(previous.implementationHashes)) implementationHashes[f] = hash(path.join(repo, f));
assert.equal(implementationHashes['compiler/native/src/native/operations.rs'], previous.implementationHashes['compiler/native/src/native/operations.rs']);
const result = {
  description: 'Specialized coroutine-only native budget service; unchanged polling frequency and 1024-tick actor budget',
  baseline: { description: 'Previous uncommitted failure/scheduling separation, based on 995973d', compilerSha256: ordinary.beforeCompilerSha256, implementationHashes: previous.implementationHashes, trackedPatchSha256: hash(path.join(root, 'before.patch')) },
  implementationHashes,
  actorWrapperSha256: hash(path.join(__dirname, 'actor_rustc.rs')),
  rejectedNativeDispatch: { compilerSha256: hash(path.join(root, 'prototype-compiler.exe')), ordinary: read('prototype-ordinary.json'), partialActor: read('prototype-actor-partial.json'), note: 'Initial native-CFG dispatch prototype; actor run stopped early after regressions. Exploratory evidence, not the final implementation.' },
  actorMethod: 'Unchanged Taker native entry runs in a single May coroutine with one worker, no actor control and no embedding probe. Failure checked inside coroutine before exit; scalar result returned. Same wrapper for both compilers. Actor-run Java remains ordinary Java and is not an actor comparison.',
  validation: { uniqueRustTests: tests.size, tests: [...tests].sort(), logs, takerRegressionGroups: 8, takerOptimizationModes: 2, takerActorOptimizationModes: 2, documentationMethod: 'Unchanged tests compiled directly against fresh release library and compiler' },
  ordinary, actor,
};
fs.writeFileSync(path.join(repo, 'research/results/taker-actor-budget.json'), JSON.stringify(result, null, 2) + '\n');
for (const [mode, r] of Object.entries({ ordinary, actor })) {
  for (const workload of ['literal16', 'integer9', 'scan256', 'trimmed_integer']) {
    const get = backend => r.summary.find(s => s.backend === backend && s.workload === workload);
    console.log(JSON.stringify({ mode, workload, before: get('foster-native-before'), after: get('foster-native'), reductionPercent: 100 * (1 - get('foster-native').medianNs / get('foster-native-before').medianNs), java: get('java') }));
  }
}
