<script>
  import { onMount } from 'svelte';
  import { api } from '../lib/api.js';
  import WorkBlurb from '../components/WorkBlurb.svelte';

  let { q = '', sort = '', boot } = $props();

  let query = $state(q ?? '');
  let sortBy = $state(sort || boot?.sort || 'relevance');
  let works = $state(boot?.works ?? []);
  let total = $state(boot?.total ?? boot?.works?.length ?? 0);
  let facets = $state(boot?.facets ?? []);
  let understood = $state(boot?.understood ?? []);
  let degraded = $state(boot?.degraded ?? null);
  let rankingNote = $state(boot?.ranking_note ?? null);
  let page = $state(boot?.page ?? 1);
  let pageError = $state(boot?.error ?? null);
  let loading = $state(false);
  let error = $state(null);

  const sorts = [
    ['relevance', 'Best match'],
    ['kudos', 'Kudos'],
    ['hits', 'Hits'],
    ['bookmarks', 'Bookmarks'],
    ['words', 'Word count'],
    ['updated', 'Recently updated'],
  ];

  // The same list the parser keeps. The box offers the language rather than guessing at
  // it: a second copy of "which words are filters" is how `words:>5000` ends up phrased
  // as text and quietly returns the wrong corpus.
  const fields = boot?.fields ?? [];

  let suggestions = $state([]);
  let tagSuggestions = $state([]);
  let suggestTimer = null;

  // Tag fields resolve to canonical names in the snapshot, so the box has to offer the
  // name the filter will actually match. AO3 autocompletes for the same reason.
  const tagFields = new Set([
    'tag', 'fandom', 'relationship', 'character', 'freeform', 'warning', 'category',
  ]);

  function onInput(event) {
    query = event.target.value;
    const last = query.split(/\s+/).pop() ?? '';
    const head = last.split(':')[0];
    const value = last.includes(':') ? last.split(':').slice(1).join(':') : '';

    if (last.includes(':') && tagFields.has(head.toLowerCase())) {
      suggestions = [];
      clearTimeout(suggestTimer);
      if (value.replace(/"/g, '').length >= 2) {
        suggestTimer = setTimeout(async () => {
          try {
            const r = await fetch(
              `/api/v1/tags/suggest?q=${encodeURIComponent(value.replace(/"/g, ''))}&limit=6`,
            );
            const body = await r.json();
            tagSuggestions = body.suggestions ?? [];
          } catch {
            tagSuggestions = [];
          }
        }, 180);
      } else {
        tagSuggestions = [];
      }
      return;
    }

    tagSuggestions = [];
    if (last.length >= 2 && !last.includes(':')) {
      suggestions = fields
        .filter((f) => f.field.startsWith(last.toLowerCase()))
        .slice(0, 4);
    } else {
      suggestions = [];
    }
  }

  function applyTag(name) {
    const parts = query.split(/\s+/);
    const head = parts[parts.length - 1].split(':')[0];
    parts[parts.length - 1] = `${head}:"${name}"`;
    query = parts.join(' ') + ' ';
    tagSuggestions = [];
  }

  function applySuggestion(field) {
    const parts = query.split(/\s+/);
    parts[parts.length - 1] = field;
    query = parts.join(' ') + ' ';
    suggestions = [];
  }

  function submit(event) {
    // A plain GET keeps the page shareable and the history sane; the server does the
    // parsing so a shared link renders the same results to everyone.
    if (!event) return;
  }

  onMount(() => {
    if (boot || !q) return;
    load(1);
  });

  async function load(toPage) {
    loading = true;
    error = null;
    pageError = null;
    try {
      const body = await api.search(query, 25, { sort: sortBy, page: toPage });
      works = body.works;
      total = body.total;
      facets = body.facets ?? [];
      understood = body.understood ?? [];
      degraded = body.degraded ?? null;
      rankingNote = body.ranking_note ?? null;
      page = body.page ?? toPage;
    } catch (e) {
      pageError = e.message;
      works = [];
      total = 0;
    } finally {
      loading = false;
    }
  }

  function changeSort(event) {
    sortBy = event.target.value;
    const url = new URL(window.location.href);
    url.searchParams.set('sort', sortBy);
    window.history.replaceState({}, '', url);
    if (query.trim()) load(1);
  }

  function facetLink(kind, name) {
    const field = {
      fandoms: 'fandom',
      relationships: 'relationship',
      characters: 'character',
      freeforms: 'freeform',
      warnings: 'warning',
      categories: 'category',
      ratings: 'rating',
    }[kind];
    const token = `${field}:"${name}"`;
    return `?q=${encodeURIComponent((query ? query + ' ' : '') + token)}`;
  }
</script>

<section class="search-page">
  <h2 class="heading">Search</h2>
  <form class="seed-form" action="/search" method="get" role="search" onsubmit={submit}>
    <label for="search-q">Words, or <code>field:value</code> filters</label>
    <div class="row">
      <input
        id="search-q"
        type="search"
        name="q"
        value={query}
        oninput={onInput}
        placeholder='coffee shop au fandom:"Harry Potter" words:&gt;50000 -warning:"Major Character Death"'
        autocomplete="off"
        aria-describedby="search-help"
      />
      <button type="submit">Search</button>
    </div>
    <input type="hidden" name="sort" value={sortBy} />
    {#if tagSuggestions.length}
      <ul class="suggestions" role="listbox">
        {#each tagSuggestions as t (t.kind + t.name)}
          <li>
            <button type="button" onclick={() => applyTag(t.name)}>
              {t.name} <span class="muted">{t.kind} · {t.works}</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
    {#if suggestions.length}
      <ul class="suggestions" role="listbox">
        {#each suggestions as s (s.field)}
          <li>
            <button type="button" onclick={() => applySuggestion(s.field)}>
              <code>{s.field}</code> <span class="muted">{s.example}</span>
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </form>

  <details class="search-help" id="search-help">
    <summary>What can I type?</summary>
    <ul class="field-rail">
      {#each fields as f (f.field)}
        <li><code>{f.field}</code> <span class="muted">{f.example}</span></li>
      {/each}
    </ul>
    <p class="hint">
      Terms are ANDed; put a <code>-</code> in front to exclude one. Join alternatives with
      <code>|</code> and group with <code>( … )</code> —
      <code>(fandom:"Harry Potter" | fandom:"Naruto") -warning:"Major Character Death"</code>
      — and a field can wrap the group: <code>fandom:("Harry Potter" | "Naruto")</code>.
      A bare word searches titles, authors and summaries; <code>coffee*</code> finds
      coffees and coffeehouse. Quote anything with spaces: <code>fandom:"Harry Potter"</code>.
      Text inside an <code>|</code> cannot be scored by relevance, so those results are
      ordered by kudos.
    </p>
  </details>

  {#if degraded}<p class="hint notice">{degraded}</p>{/if}
  {#if rankingNote}<p class="hint">{rankingNote}</p>{/if}

  {#if loading}
    <p class="muted">Searching…</p>
  {:else if pageError}
    <div class="notice error" role="alert">{pageError}</div>
  {:else if !q}
    <p class="muted">Type a word, or a filter like <code>freeform:"slow burn"</code>.</p>
  {:else if total === 0}
    <div class="empty" data-empty="search">
      <p>No works match <strong>{q}</strong> in this mirror.</p>
      <p class="hint">Drop a term, or widen a number: <code>words:&gt;50000</code> instead of <code>words:&gt;200000</code>.</p>
    </div>
  {:else}
    <div class="search-meta">
      <p class="meta-line">
        <strong>{total}</strong> {total === 1 ? 'work' : 'works'}
        {#if understood.length}
          <span class="muted">· understood as {understood.join(' and ')}</span>
        {/if}
      </p>
      <label class="sort">
        Sort
        <select value={sortBy} onchange={changeSort}>
          {#each sorts as [value, label] (value)}
            <option {value}>{label}</option>
          {/each}
        </select>
      </label>
    </div>

    {#if facets.length}
      <div class="facets" aria-label="Narrow by tag">
        {#each facets as f (f.kind + f.name)}
          <a class="facet" href={facetLink(f.kind, f.name)}>
            {f.name} <span class="count">{f.count}</span>
          </a>
        {/each}
      </div>
    {/if}

    <ul class="work index group">
      {#each works as work (work.id)}
        <WorkBlurb {work} />
      {/each}
    </ul>

    {#if total > works.length}
      <nav class="pager" aria-label="Pages">
        {#if page > 1}
          <button type="button" onclick={() => load(page - 1)}>Previous</button>
        {/if}
        <span class="muted">page {page} of {Math.ceil(total / 25)}</span>
        {#if page * 25 < total}
          <button type="button" onclick={() => load(page + 1)}>Next</button>
        {/if}
      </nav>
    {/if}
  {/if}
</section>
