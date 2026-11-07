export class ApiError extends Error {
  constructor(status, code, message) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

export async function get(path) {
  const resp = await fetch(path, { headers: { accept: 'application/json' } });
  const body = await resp.json().catch(() => null);
  if (!resp.ok) {
    const err = body && body.error ? body.error : { code: 'HTTP_ERROR', message: resp.statusText };
    throw new ApiError(resp.status, err.code, err.message);
  }
  return body;
}

export async function post(path, payload) {
  const resp = await fetch(path, {
    method: 'POST',
    headers: { 'content-type': 'application/json', accept: 'application/json' },
    body: JSON.stringify(payload),
  });
  const body = await resp.json().catch(() => null);
  if (!resp.ok) {
    const err = body && body.error ? body.error : { code: 'HTTP_ERROR', message: resp.statusText };
    throw new ApiError(resp.status, err.code, err.message);
  }
  return body;
}

export const api = {
  health: () => get('/api/v1/health'),
  stats: () => get('/api/v1/stats'),
  work: (id) => get(`/api/v1/works/${id}`),
  works: (ids) => get(`/api/v1/works?ids=${ids.join(',')}`),
  tag: (id) => get(`/api/v1/tags/${id}`),
  tags: (q, limit = 20) => get(`/api/v1/tags?q=${encodeURIComponent(q)}&limit=${limit}`),
  fandoms: (limit = 500) => get(`/api/v1/fandoms?limit=${limit}`),
  search: (q, limit = 25, opts = {}) => {
    const p = new URLSearchParams({ q, limit: String(limit) });
    if (opts.sort) p.set('sort', opts.sort);
    if (opts.page) p.set('page', String(opts.page));
    return get(`/api/v1/search?${p.toString()}`);
  },
  recommend: (seed, n = 24, tune = 'full', algo = '') =>
    get(
      `/api/v1/recommend?seed=${encodeURIComponent(seed)}&n=${n}&tune=${tune}` +
        (algo ? `&algo=${encodeURIComponent(algo)}` : ''),
    ),
  rerank: (pool, weights, spec) => post('/api/v1/rerank', { pool, weights, spec }),
  spec: () => get('/api/v1/rerank/spec'),
};
