// What this browser has looked at, and nothing more (ROADMAP R3).
//
// It lives in localStorage, it never leaves the machine except as an explicit `hide=`
// list on a surprise request, and it is cleared by one call with no request to the
// server — which is the only honest way to offer "forget my history" on a site with no
// accounts.
//
// The shape is deliberately small: ids, titles and a timestamp, capped. A history that
// grows without a cap is a liability with no payoff; thirty works is enough to keep a
// surprise surprising and to say "you have been reading a lot of one fandom".

const KEY = "kindred.seen.v1";
const CAP = 30;

function read() {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter((e) => e && typeof e.id === "number") : [];
  } catch {
    // A corrupted entry is not worth an error page: start over.
    return [];
  }
}

function write(list) {
  try {
    localStorage.setItem(KEY, JSON.stringify(list.slice(0, CAP)));
  } catch {
    // Private mode, quota, a browser that says no. The site works without it.
  }
}

export function seen() {
  return read();
}

export function record(id, title = "") {
  const n = Number(id);
  if (!Number.isFinite(n)) return;
  const list = read().filter((e) => e.id !== n);
  list.unshift({ id: n, title, at: Date.now() });
  write(list);
}

export function clear() {
  try {
    localStorage.removeItem(KEY);
  } catch {
    /* nothing to do */
  }
}

/// The ids to keep out of a surprise, as the query parameter the server reads.
export function hideParam(limit = 30) {
  const ids = read()
    .slice(0, limit)
    .map((e) => e.id);
  return ids.length ? ids.join(",") : "";
}

/// The one thing the page can say about a history without asking the server.
export function summary() {
  const list = read();
  if (!list.length) return "";
  const last = list[0];
  return `${list.length} work${list.length === 1 ? "" : "s"} seen in this browser, most recent: ${
    last.title || `#${last.id}`
  }`;
}
