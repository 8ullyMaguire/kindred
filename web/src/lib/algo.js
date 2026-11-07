// The named algorithms, and the two-line rule that decides one.
//
// The server resolves ?algo= to a weight vector (src/tune.rs, mirrored in
// rerank.spec.json as `algorithms`). The browser does the same thing from the same
// document, so a reader can switch algorithm and watch the list re-order without a
// round trip — and `web/scripts/parity.mjs` proves the two agree.

export const ALGOS = [
  { name: 'together', label: 'Together (default)', hint: 'shares your tags and your readers' },
  { name: 'overlap', label: 'More of exactly this', hint: 'tag overlap dominates' },
  { name: 'apart', label: 'Same readers, different shelf', hint: 'collaboration over tags' },
  { name: 'shelf', label: 'Popular and liked', hint: 'well-known, well-kudosed' },
  { name: 'fresh', label: 'Fresh', hint: 'recently updated first' },
  { name: 'deep-cut', label: 'Deep cut', hint: 'quality over popularity' },
  { name: 'canon', label: 'Canon', hint: 'the biggest works' },
  { name: 'serendipity', label: 'Serendipity', hint: 'neighbourhood and recency, little tag overlap' },
];

const KEY = 'kindred.algo';

export function loadAlgo() {
  try {
    return localStorage.getItem(KEY) || '';
  } catch {
    return '';
  }
}

export function saveAlgo(name) {
  try {
    if (name) localStorage.setItem(KEY, name);
    else localStorage.removeItem(KEY);
  } catch {
    /* private mode: remembering is a convenience, not a requirement */
  }
}

/** The weights a named algorithm uses, from the spec the server also serves. */
export function algoWeights(spec, name) {
  if (!name) return null;
  const w = spec?.algorithms?.[name];
  return w ? { ...w } : null;
}
