export const PRESETS = {
  full: {
    label: 'Balanced',
    weights: {
      tag_overlap: 0.26,
      neighbourhood: 0.2,
      collab: 0.16,
      popularity: 0.12,
      quality: 0.09,
      recency: 0.09,
      length_fit: 0.08,
    },
  },
  adventurous: {
    label: 'Adventurous',
    weights: {
      tag_overlap: 0.14,
      neighbourhood: 0.34,
      collab: 0.2,
      popularity: 0.04,
      quality: 0.1,
      recency: 0.12,
      length_fit: 0.06,
    },
  },
  comfort: {
    label: 'Comfort reads',
    weights: {
      tag_overlap: 0.4,
      neighbourhood: 0.16,
      collab: 0.14,
      popularity: 0.12,
      quality: 0.04,
      recency: 0.06,
      length_fit: 0.08,
    },
  },
  quality: {
    label: 'Hidden gems',
    weights: {
      tag_overlap: 0.24,
      neighbourhood: 0.14,
      collab: 0.1,
      popularity: 0.02,
      quality: 0.28,
      recency: 0.1,
      length_fit: 0.12,
    },
  },
};

export const SIGNAL_LABELS = {
  tag_overlap: 'Shared tags',
  neighbourhood: 'Tag neighbourhood',
  collab: 'Also bookmarked by',
  popularity: 'Popularity',
  quality: 'Kudos per word',
  recency: 'Recently updated',
  length_fit: 'Length match',
};

const KEY = 'kindred.tune.v1';

export function loadWeights(spec) {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === 'object' ? parsed : null;
  } catch {
    return null;
  }
}

export function saveWeights(weights) {
  try {
    localStorage.setItem(KEY, JSON.stringify(weights));
  } catch {
    /* storage disabled */
  }
}

export function normalise(weights) {
  const sum = Object.values(weights).reduce((a, b) => a + b, 0);
  if (!sum) return { ...weights };
  const out = {};
  for (const [k, v] of Object.entries(weights)) out[k] = v / sum;
  return out;
}

export function encodeTune(weights) {
  return btoa(JSON.stringify(Object.fromEntries(Object.entries(weights).map(([k, v]) => [k, Math.round(v * 1000) / 1000]))))
    .replaceAll('+', '-')
    .replaceAll('/', '_')
    .replaceAll('=', '');
}

export function decodeTune(raw) {
  if (!raw) return null;
  try {
    const padded = raw.replaceAll('-', '+').replaceAll('_', '/');
    return JSON.parse(atob(padded));
  } catch {
    return null;
  }
}
