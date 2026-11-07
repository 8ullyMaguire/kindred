const int = new Intl.NumberFormat('en-US');

export function fmtInt(n) {
  if (n === null || n === undefined || Number.isNaN(Number(n))) return '—';
  return int.format(Number(n));
}

export function words(n) {
  if (!n) return '—';
  return int.format(n);
}

export function chapterLabel(raw, complete) {
  if (!raw) return complete ? '—' : '—';
  return raw;
}

export function readingTime(n) {
  if (!n || n < 500) return '';
  const minutes = Math.round(n / 250);
  const h = Math.floor(minutes / 60);
  const m = minutes % 60;
  return h > 0 ? `${h}h ${m}m read` : `${m}m read`;
}

export function percent(x) {
  return `${Math.round((x || 0) * 100)}%`;
}

export function dateLabel(raw) {
  return raw || 'date unknown';
}

export function ratingLabel(raw) {
  switch ((raw || '').toLowerCase()) {
    case 'general audiences':
      return 'General Audiences';
    case 'teen and up audiences':
      return 'Teen And Up Audiences';
    case 'mature':
      return 'Mature';
    case 'explicit':
      return 'Explicit';
    default:
      return raw || 'Not Rated';
  }
}

export function ratingClass(raw) {
  switch ((raw || '').toLowerCase()) {
    case 'general audiences':
      return 'rating-general-audience';
    case 'teen and up audiences':
      return 'rating-teen';
    case 'mature':
      return 'rating-mature';
    case 'explicit':
      return 'rating-explicit';
    default:
      return 'rating-notrated';
  }
}

export function warningClass(name) {
  switch ((name || '').toLowerCase()) {
    case 'graphic depictions of violence':
      return 'warning-violence';
    case 'major character death':
      return 'warning-death';
    case 'rape/non-con':
      return 'warning-rape';
    case 'underage sex':
    case 'underage':
      return 'warning-underage';
    case 'no archive warnings apply':
      return 'warning-none';
    default:
      return 'warning-chooses';
  }
}

// AO3's tag links are plain text with commas. A tag chip is a different
// vocabulary; keeping the link, not the chip, is what makes the page read as AO3.
export function tagHref(tag) {
  return `/tags/${tag.id}`;
}
