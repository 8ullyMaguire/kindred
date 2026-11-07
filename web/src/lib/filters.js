export const RATINGS = [
  'General Audiences',
  'Teen And Up Audiences',
  'Mature',
  'Explicit',
  'Not Rated',
];

export const WARNINGS = [
  'Graphic Depictions Of Violence',
  'Major Character Death',
  'Rape/Non-Con',
  'Underage Sex',
  'No Archive Warnings Apply',
  'Creator Chose Not To Use Archive Warnings',
];

export function defaultFilters() {
  return {
    ratings: [],
    excludeWarnings: [],
    minWords: 0,
    maxWords: 0,
    completion: 'any',
    language: '',
  };
}

export function activeFilterCount(f) {
  let n = 0;
  if (f.ratings.length) n++;
  if (f.excludeWarnings.length) n++;
  if (f.minWords || f.maxWords) n++;
  if (f.completion !== 'any') n++;
  if (f.language) n++;
  return n;
}

export function applyFilters(items, f) {
  return items.filter((item) => {
    if (f.ratings.length) {
      const rating = (item.rating || 'Not Rated').toLowerCase();
      if (!f.ratings.some((r) => r.toLowerCase() === rating)) return false;
    }
    if (f.excludeWarnings.length) {
      const names = (item.warnings || []).map((w) => w.name.toLowerCase());
      if (f.excludeWarnings.some((w) => names.includes(w.toLowerCase()))) return false;
    }
    if (f.minWords && (item.words || 0) < f.minWords) return false;
    if (f.maxWords && (item.words || 0) > f.maxWords) return false;
    if (f.completion === 'complete' && !item.complete) return false;
    if (f.completion === 'wip' && item.complete) return false;
    if (f.language && (item.language || '').toLowerCase() !== f.language.toLowerCase()) return false;
    return true;
  });
}

export function languages(items) {
  const set = new Set();
  for (const item of items) if (item.language) set.add(item.language);
  return [...set].sort();
}
