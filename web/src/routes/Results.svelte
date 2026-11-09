<script>
  import { onMount } from 'svelte';
  import { api } from '../lib/api.js';
  import { navigate } from '../lib/router.js';
  import { DEFAULT_SPEC, rerank, resolveWeights } from '../lib/rerank.js';
  import { applyFilters, defaultFilters, languages as collectLanguages } from '../lib/filters.js';
  import { PRESETS, decodeTune, encodeTune, loadWeights, normalise, saveWeights } from '../lib/tune.js';
  import { algoWeights, loadAlgo, saveAlgo } from '../lib/algo.js';
  import WorkBlurb from '../components/WorkBlurb.svelte';
  import TunePanel from '../components/TunePanel.svelte';
  import FilterBar from '../components/FilterBar.svelte';

  let { seed, tune, given = '', boot } = $props();

  let spec = $state(DEFAULT_SPEC);
  let seedCard = $state(boot?.seed ?? null);
  let items = $state(boot?.items ?? []);
  let meta = $state(boot?.meta ?? null);
  let algo = $state(given || loadAlgo() || '');
  let weights = $state(
    decodeTune(tune) ||
      algoWeights(spec, algo) ||
      loadWeights(spec) ||
      { ...DEFAULT_SPEC.defaults },
  );
  let filters = $state(defaultFilters());
  let shown = $state(20);
  let loading = $state(!boot);
  let error = $state(null);
  let copied = $state('');

  // The server renders these two notes into the SSR HTML; without them here the SPA replaces the
  // page on hydration and the reader loses the only explanation of why the order is what it is.
  const gravityNote = $derived.by(() => {
    const g = meta?.gravity;
    if (!g) return null;
    if (g.applied) {
      return `Ranked with a lean of ${Number(g.weight).toFixed(2)} toward the site owner's taste — a profile of ${g.tags} tags from ${g.evidence_works} works they read.`;
    }
    return `No owner lean on this ranking: ${g.reason || 'no owner profile'}.`;
  });
  const floorsNote = $derived.by(() => {
    const f = meta?.floors;
    if (!f) return null;
    const names = (f.requested || []).map((r) => `${r.name} (−${Math.round(r.weight * 100)}%)`).join(', ');
    if (f.applied) {
      return `${f.hits} of ${f.of} candidates carry a tag these soft floors rank down: ${names}. They are still here, lower down.`;
    }
    return `Soft floors (${names}) matched nothing: ${f.reason || 'no floor matched'}.`;
  });
  // The semantic axis: text vectors, not just tags. Same rule as the other two leans — say what
  // was used, and offer the link that removes it.
  const embedNote = $derived.by(() => {
    const e = meta?.embed;
    if (!e) return null;
    if (e.applied) {
      const cover = e.of > 0 && e.hits === e.of
        ? `text vectors on all ${e.of} candidates`
        : `text vectors on ${e.hits ?? 0} of ${e.of ?? 0} candidates; the rest rank on tags alone`;
      return `Ranked with a semantic lean of ${Number(e.weight).toFixed(2)} — ${cover}.`;
    }
    // "weight is 0" is the shipped default, not a fault.
    if ((e.reason || '').includes('weight is 0')) {
      return 'Ranked on tags alone — the semantic axis is off.';
    }
    return `No semantic lean on this ranking: ${e.reason || 'no embeddings'}.`;
  });

  // Toggle links keep every other parameter, so removing one lean does not reset the others.
  function toggleParam(name, value) {
    const u = new URL(window.location.href);
    if (value === null) u.searchParams.delete(name);
    else u.searchParams.set(name, value);
    return u.pathname + u.search;
  }

  // Rank before the last weight/algo change, so movement is about the *mix* and not
  // about the filters or a reload (R15).
  let previous = $state(null);

  function snapshotOrder() {
    const m = new Map();
    ranked.forEach((it, i) => m.set(it.id, i + 1));
    previous = m;
  }

  const movement = $derived.by(() => {
    const m = new Map();
    if (!previous) return m;
    ranked.forEach((it, i) => {
      const was = previous.get(it.id);
      if (was !== undefined && was !== i + 1) m.set(it.id, was - (i + 1));
    });
    return m;
  });

  const filtered = $derived(applyFilters(items, filters));
  const ranked = $derived(rerank(filtered, spec, normalise(weights)));
  const visible = $derived(ranked.slice(0, shown));
  const langs = $derived(collectLanguages(items));

  async function load() {
    if (!seed) {
      loading = false;
      return;
    }
    loading = true;
    try {
      const body = await api.recommend(seed, 48, 'full', algo);
      seedCard = body.seed;
      items = body.items;
      meta = body.meta;
    } catch (e) {
      error = e;
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    api
      .spec()
      .then((body) => {
        if (body && body.spec) spec = body.spec;
      })
      .catch(() => {});
    if (!boot) load();
  });

  // Persist the tune and keep it in the address bar, so a shared link reproduces
  // the exact ordering without any server state.
  // The algorithm is remembered here and kept in the URL next to the weights, so
  // `?algo=deep-cut` is a link someone else can open and get the same order from.
  $effect(() => {
    saveAlgo(algo);
    const url = new URL(window.location.href);
    if (algo) url.searchParams.set('algo', algo);
    else url.searchParams.delete('algo');
    window.history.replaceState({}, '', url.href);
  });

  $effect(() => {
    saveWeights(weights);
    const encoded = encodeTune(normalise(weights));
    const url = new URL(window.location.href);
    url.searchParams.set('tune', encoded);
    window.history.replaceState({}, '', url.href);
  });

  $effect(() => {
    // any filter change returns to the first page
    filters;
    shown = 20;
  });

  function setWeights(next) {
    snapshotOrder();
    weights = normalise(next);
  }

  function pickAlgo(name) {
    snapshotOrder();
    algo = name;
    const w = algoWeights(spec, name);
    weights = normalise(w || DEFAULT_SPEC.defaults);
    if (!boot) load();
  }

  function applyPreset(key) {
    // A preset is a manual override of the algorithm's mix.
    snapshotOrder();
    algo = '';
    weights = normalise(PRESETS[key].weights);
  }

  async function copyLinks() {
    const text = visible.map((item) => item.url).join('\n');
    try {
      await navigator.clipboard.writeText(text);
      copied = `copied ${visible.length} links`;
    } catch {
      copied = 'clipboard unavailable';
    }
    setTimeout(() => (copied = ''), 2000);
  }

  function downloadCsv() {
    const head = 'work_id,title,authors,url,kudos,words,complete,updated\n';
    const rows = visible
      .map((item) =>
        [
          item.id,
          `"${(item.title || '').replaceAll('"', '""')}"`,
          `"${(item.authors || []).join(', ').replaceAll('"', '""')}"`,
          item.url,
          item.kudos,
          item.words,
          item.complete ? 'complete' : 'wip',
          `"${item.updated || ''}"`,
        ].join(','),
      )
      .join('\n');
    const blob = new Blob([head + rows], { type: 'text/csv' });
    const a = document.createElement('a');
    a.href = URL.createObjectURL(blob);
    a.download = 'kindred-recommendations.csv';
    a.click();
    URL.revokeObjectURL(a.href);
  }
</script>

{#if !seed}
  <section class="notice">
    <h2>Start with a work</h2>
    <p>Paste an AO3 work URL or a work id on the front page, or <a href="/">go back</a>.</p>
  </section>
{:else if loading}
  <div class="skeleton" aria-busy="true">
    <div class="skeleton-line w30"></div>
    <div class="skeleton-line w80"></div>
    <div class="skeleton-line w70"></div>
    <div class="skeleton-line w60"></div>
  </div>
{:else if error}
  <div class="notice error" role="alert">
    <strong>{error.code || 'ERROR'}</strong> — {error.message}
    <p><a href={`/search?q=${encodeURIComponent(seed)}`}>Search the mirror instead</a></p>
  </div>
{:else}
  <section class="results">
    <header class="results__header">
      <h2 class="heading">Works like <em>{seedCard?.title}</em></h2>
      <p class="byline">
        seeded from <a href={`/works/${seedCard?.id}`}>{seedCard?.title}</a> by {seedCard?.authors?.join(', ')}
      </p>
      {#if gravityNote}
        <p class="note gravity" data-gravity={meta.gravity?.applied ? 'applied' : 'off'}>
          {gravityNote}
          <a href={toggleParam('gravity', meta.gravity?.applied ? '0' : null)}>
            {meta.gravity?.applied ? 'Show the neutral ranking' : 'Remove the override'}
          </a>
        </p>
      {/if}
      {#if floorsNote}
        <p class="note floors" data-floors={meta.floors?.applied ? 'applied' : 'off'}>
          {floorsNote}
          {#if meta.floors?.applied}
            <a href={toggleParam('floors', 'off')}>Rank without the floors</a>
          {/if}
        </p>
      {/if}
      {#if embedNote}
        <p class="note embed" data-embed={meta.embed?.applied ? 'applied' : 'off'}>
          {embedNote}
          {#if meta.embed?.applied}
            <a href={toggleParam('embed', '0')}>Rank on tags alone</a>
          {/if}
        </p>
      {/if}
      {#if meta}
        <p class="meta-line">
          {meta.pool.scored} scored · {ranked.length} after filters ·
          {meta.took_ms} ms · tune {meta.tune}
          {#if meta.degraded.length}
            <span class="degraded" title="signals that could not run">degraded: {meta.degraded.join(', ')}</span>
          {/if}
        </p>
      {/if}
    </header>

    <div class="results__layout">
      <div class="results__list">
        <div class="list-toolbar">
          <p class="count" aria-live="polite">
            Showing {visible.length} of {ranked.length}
          </p>
          <div class="toolbar-actions">
            <button type="button" onclick={copyLinks}>Copy URLs</button>
            <button type="button" onclick={downloadCsv}>CSV</button>
            {#if copied}<span class="muted">{copied}</span>{/if}
          </div>
        </div>

        <ul class="work index group">
          {#each visible as item (item.id)}
            <WorkBlurb
              work={item}
              score={item.rerank_score}
              rank={item.raw_rank + 1}
              evidence={item.evidence}
              move={movement.get(item.id) ?? null}
            />
          {/each}
        </ul>

        {#if visible.length === 0}
          <div class="empty" data-empty="true">
            <p>No works survive these filters.</p>
            <button type="button" onclick={() => (filters = defaultFilters())}>Clear filters</button>
          </div>
        {:else if shown < ranked.length}
          <button class="show-more" type="button" onclick={() => (shown += 20)}>
            Show 20 more
          </button>
        {/if}
      </div>

      <div class="results__side">
        <TunePanel {weights} {spec} {algo} onChange={setWeights} onPreset={applyPreset} onAlgo={pickAlgo} />
        <FilterBar {filters} languages={langs} onChange={(next) => (filters = next)} />
      </div>
    </div>
  </section>
{/if}
