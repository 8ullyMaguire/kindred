// The SAME re-rank spec the Rust server interprets. This function is a pure
// interpreter: weighted sum over named components, each capped, then a total
// order (score, kudos, id). `scripts/parity.mjs` runs this against fixtures
// produced by the Rust tests, so the two cannot drift silently.
export const DEFAULT_SPEC = {
  version: 1,
  fields: ['tag_overlap', 'neighbourhood', 'collab', 'popularity', 'quality', 'recency', 'length_fit'],
  caps: { popularity: 0.35, collab: 0.25 },
  defaults: {
    tag_overlap: 0.26,
    neighbourhood: 0.2,
    collab: 0.16,
    popularity: 0.12,
    quality: 0.09,
    recency: 0.09,
    length_fit: 0.08,
  },
  tie_break: ['score', 'kudos', 'id'],
};

export function resolveWeights(spec, overrides) {
  const out = { ...spec.defaults };
  if (overrides) {
    for (const [k, v] of Object.entries(overrides)) {
      if (spec.fields.includes(k) && typeof v === 'number' && Number.isFinite(v)) out[k] = v;
    }
  }
  return out;
}

export function scoreItem(item, spec, weights) {
  const c = (item && item.components) || {};
  let total = 0;
  for (const field of spec.fields) {
    const w = weights[field];
    if (!w) continue;
    const raw = Number(c[field] ?? 0);
    const cap = spec.caps && spec.caps[field] !== undefined ? spec.caps[field] : 1;
    total += w * Math.min(raw, cap);
  }
  return total;
}

export function rerank(pool, spec = DEFAULT_SPEC, weights = null) {
  const w = weights || resolveWeights(spec, null);
  const scored = pool.map((item, index) => ({
    item,
    score: scoreItem(item, spec, w),
    kudos: Number(item.kudos || 0),
    id: Number(item.id || 0),
    index,
  }));
  scored.sort((a, b) => {
    if (b.score !== a.score) return b.score - a.score;
    if (b.kudos !== a.kudos) return b.kudos - a.kudos;
    if (a.id !== b.id) return a.id - b.id;
    return a.index - b.index;
  });
  return scored.map((s) => ({ ...s.item, rerank_score: s.score }));
}
