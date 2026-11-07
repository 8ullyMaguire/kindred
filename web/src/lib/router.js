import { writable } from 'svelte/store';

export const location = writable({
  path: window.location.pathname,
  search: window.location.search,
});

export function readBoot() {
  const el = document.getElementById('app');
  if (!el || !el.dataset.boot) return null;
  try {
    return JSON.parse(el.dataset.boot);
  } catch {
    return null;
  }
}

export function navigate(to, { replace = false } = {}) {
  const url = new URL(to, window.location.origin);
  if (url.origin !== window.location.origin) {
    window.location.assign(url.href);
    return;
  }
  if (replace) window.history.replaceState({}, '', url.href);
  else window.history.pushState({}, '', url.href);
  location.set({ path: url.pathname, search: url.search });
  window.scrollTo({ top: 0, behavior: 'instant' });
}

// Same-origin anchors become client-side navigation; AO3 links and anything
// with data-external are left to the browser.
export function startRouter() {
  window.addEventListener('popstate', () => {
    location.set({ path: window.location.pathname, search: window.location.search });
  });
  document.addEventListener('click', (event) => {
    if (event.defaultPrevented || event.button !== 0) return;
    if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const anchor = event.target.closest('a');
    if (!anchor) return;
    if (anchor.target === '_blank' || anchor.hasAttribute('download')) return;
    if (anchor.dataset.external !== undefined) return;
    const href = anchor.getAttribute('href');
    if (!href || href.startsWith('#') || href.startsWith('mailto:')) return;
    const url = new URL(href, window.location.origin);
    if (url.origin !== window.location.origin) return;
    if (serverOnly(url.pathname)) return;
    event.preventDefault();
    navigate(url.pathname + url.search);
  });
}

// Pages the server renders in full. Intercepting these would leave the client
// with no payload, so a click on one is a real navigation.
const SERVER_ONLY = [
  '/neighbours', '/underrated', '/surprise', '/path', '/author', '/media',
  '/themes', '/leaderboard', '/rank', '/eval', '/mirror', '/arena', '/algo',
  '/my-ranking', '/skipped', '/choose', '/related', '/new', '/block',
  '/profiles', '/profile', '/crawl', '/feed',
];

function serverOnly(pathname) {
  return SERVER_ONLY.some((p) => pathname === p || pathname.startsWith(p + '/'));
}

export function params(pathname, pattern) {
  const got = pathname.split('/').filter(Boolean);
  const want = pattern.split('/').filter(Boolean);
  if (got.length !== want.length) return null;
  const out = {};
  for (let i = 0; i < want.length; i++) {
    if (want[i].startsWith(':')) out[want[i].slice(1)] = decodeURIComponent(got[i]);
    else if (want[i] !== got[i]) return null;
  }
  return out;
}

export function query(search) {
  return new URLSearchParams(search || '');
}
