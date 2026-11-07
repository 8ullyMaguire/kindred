// Runs the browser re-rank interpreter over the fixtures the Rust test wrote.
// Usage: node scripts/parity.mjs   (after `cargo test rerank_parity`)
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';
import { rerank } from '../src/lib/rerank.js';

const here = dirname(fileURLToPath(import.meta.url));
const path = join(here, '..', '.parity-fixtures.json');

let doc;
try {
  doc = JSON.parse(readFileSync(path, 'utf8'));
} catch {
  console.error(`parity: cannot read ${path}; run \`cargo test rerank_parity\` first`);
  process.exit(2);
}

let checked = 0;
let failed = 0;
for (const [i, fixture] of doc.pools.entries()) {
  const out = rerank(fixture.pool, doc.spec, doc.weights);
  const ids = out.map((item) => item.id);
  const scores = out.map((item) => item.rerank_score);
  const idsOk = JSON.stringify(ids) === JSON.stringify(fixture.ids);
  const scoresOk =
    scores.length === fixture.scores.length &&
    scores.every((s, j) => Math.abs(s - fixture.scores[j]) < 1e-9);
  if (!idsOk || !scoresOk) {
    failed += 1;
    console.error(`parity: pool ${i} drifted (ids ${idsOk ? 'ok' : 'DIFF'}, scores ${scoresOk ? 'ok' : 'DIFF'})`);
    if (failed === 1) {
      console.error('  rust  ', fixture.ids.slice(0, 8).join(','));
      console.error('  browser', ids.slice(0, 8).join(','));
    }
  }
  checked += 1;
}

// Named algorithms are weight vectors in the spec, so the browser must land on the
// same order when handed one. This is what makes ?algo= a URL you can share and
// re-rank client-side without the server agreeing to be trusted.
let algoChecked = 0;
for (const testCase of doc.algorithm_cases ?? []) {
  const weights = doc.spec.algorithms[testCase.algo];
  if (!weights) {
    failed += 1;
    console.error(`parity: algorithm ${testCase.algo} is in the fixtures but not the spec`);
    continue;
  }
  const out = rerank(testCase.pool, doc.spec, weights);
  const ids = out.map((item) => item.id);
  const scores = out.map((item) => item.rerank_score);
  const idsOk = JSON.stringify(ids) === JSON.stringify(testCase.ids);
  const scoresOk =
    scores.length === testCase.scores.length &&
    scores.every((s, j) => Math.abs(s - testCase.scores[j]) < 1e-9);
  if (!idsOk || !scoresOk) {
    failed += 1;
    console.error(
      `parity: algorithm ${testCase.algo} drifted (ids ${idsOk ? 'ok' : 'DIFF'}, scores ${scoresOk ? 'ok' : 'DIFF'})`,
    );
  }
  algoChecked += 1;
}

if (failed) {
  console.error(`parity FAILED: ${failed} mismatches over ${checked} pools + ${algoChecked} algorithm cases`);
  process.exit(1);
}
console.log(
  `parity ok: ${checked} pools, ${algoChecked} algorithm cases, spec version ${doc.spec.version}`,
);
