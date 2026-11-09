<script>
  import { onMount } from 'svelte';
  import { api } from '../lib/api.js';
  import { fmtInt, ratingClass, ratingLabel, warningClass } from '../lib/format.js';
  import WorkBlurb from '../components/WorkBlurb.svelte';
  import Evidence from '../components/Evidence.svelte';
  import { record as recordView } from '../lib/session.js';

  let { id, boot } = $props();

  let work = $state(boot?.work ?? null);
  let items = $state(boot?.recommendations ?? []);
  let meta = $state(boot?.meta ?? null);
  let loading = $state(!boot);
  let error = $state(null);

  async function load() {
    loading = true;
    error = null;
    try {
      const [card, rec] = await Promise.all([api.work(id), api.recommend(`ao3_work:${id}`, 12)]);
      work = card;
      items = rec.items;
      meta = rec.meta;
    } catch (e) {
      error = e;
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    // Local, never sent: the surprise page reads it back when the reader asks for one.
    recordView(id, boot?.work?.title ?? '');
    if (!boot) load();
  });

  const rating = $derived(work?.rating || 'Not Rated');
  const fandoms = $derived(work?.fandoms || []);
</script>

{#if loading}
  <div class="skeleton" aria-busy="true">
    <div class="skeleton-line w40"></div>
    <div class="skeleton-line w70"></div>
    <div class="skeleton-line w60"></div>
  </div>
{:else if error}
  <div class="notice error" role="alert">
    <strong>{error.code || 'ERROR'}</strong> — {error.message}
    <p><a href="/">Back to the front page</a></p>
  </div>
{:else if work}
  <article class="work-page">
    <header class="work-page__header">
      <h2 class="title heading">{work.title}</h2>
      <p class="byline">by {work.authors.join(', ')}</p>
      <h5 class="fandoms heading">
        <span class="landmark">Fandoms:</span>
        {#each fandoms as f, i}
          <a class="tag" href={`/tags/${f.id}`}>{f.name}</a>{#if i < fandoms.length - 1}, {/if}
        {/each}
      </h5>
      <p class="work-page__badges">
        <span class="tag {ratingClass(rating)}" title={ratingLabel(rating)}>{ratingLabel(rating)}</span>
        {#each work.warnings as w}
          <span class="tag {warningClass(w.name)}">{w.name}</span>
        {/each}
      </p>
    </header>

    <ul class="tags commas big">
      {#each work.tags as tag}
        <li><a class="tag" href={`/tags/${tag.id}`}>{tag.name}</a></li>
      {/each}
    </ul>

    {#if work.summary}
      <h3>Summary</h3>
      <blockquote class="userstuff summary">{work.summary}</blockquote>
    {/if}

    <dl class="stats">
      <dt class="words">Words:</dt><dd class="words">{fmtInt(work.words)}</dd>
      {#if work.chapters}<dt class="chapters">Chapters:</dt><dd class="chapters">{work.chapters}</dd>{/if}
      <dt class="kudos">Kudos:</dt><dd class="kudos">{fmtInt(work.kudos)}</dd>
      <dt class="bookmarks">Bookmarks:</dt><dd class="bookmarks">{fmtInt(work.bookmarks)}</dd>
      <dt class="hits">Hits:</dt><dd class="hits">{fmtInt(work.hits)}</dd>
      <dt class="language">Language:</dt><dd class="language">{work.language || 'unknown'}</dd>
    </dl>

    <ul class="actions">
      <li><a class="action ao3" href={work.url} target="_blank" rel="noopener noreferrer" data-external>Read on AO3 ↗</a></li>
      <li><a class="action" href={`/recommend?seed=ao3_work:${work.id}`}>Tune these recommendations</a></li>
    </ul>
  </article>

  <section class="recommendations" aria-labelledby="rec-heading">
    <h3 id="rec-heading">More like this</h3>
    {#if meta?.gravity?.applied || meta?.gravity?.reason}
      <p class="note gravity" data-gravity={meta.gravity?.applied ? 'applied' : 'off'}>
        {#if meta.gravity.applied}
          Ranked with a lean of {Number(meta.gravity.weight).toFixed(2)} toward the site owner's
          taste — a profile of {meta.gravity.tags} tags from {meta.gravity.evidence_works} works
          they read.
        {:else}
          No owner lean on this ranking: {meta.gravity.reason || 'no owner profile'}.
        {/if}
      </p>
    {/if}
    {#if meta?.floors}
      <p class="note floors" data-floors={meta.floors.applied ? 'applied' : 'off'}>
        {#if meta.floors.applied}
          {meta.floors.hits} of {meta.floors.of} candidates carry a tag these soft floors rank
          down: {(meta.floors.requested || []).map((r) => `${r.name} (−${Math.round(r.weight * 100)}%)`).join(', ')}.
          They are still here, lower down.
        {:else}
          Soft floors matched nothing: {meta.floors.reason || 'no floor matched'}.
        {/if}
      </p>
    {/if}
    {#if meta?.embed}
      <p class="note embed" data-embed={meta.embed.applied ? 'applied' : 'off'}>
        {#if meta.embed.applied}
          Ranked with a semantic lean of {Number(meta.embed.weight).toFixed(2)} —
          {meta.embed.of > 0 && meta.embed.hits === meta.embed.of
            ? `text vectors on all ${meta.embed.of} candidates`
            : `text vectors on ${meta.embed.hits ?? 0} of ${meta.embed.of ?? 0} candidates; the rest rank on tags alone`}.
        {:else}
          {(meta.embed.reason || '').includes('weight is 0')
            ? 'Ranked on tags alone — the semantic axis is off.'
            : `No semantic lean on this ranking: ${meta.embed.reason || 'no embeddings'}.`}
        {/if}
      </p>
    {/if}
    {#if meta}
      <p class="meta-line">
        {meta.pool.scored} candidates scored · {meta.pool.returned} shown ·
        tune <strong>{meta.tune}</strong> · {meta.took_ms} ms
        {#if meta.degraded.length}
          <span class="degraded">not available here: {meta.degraded.join(', ')}</span>
        {/if}
      </p>
    {/if}
    <ul class="work index group" aria-live="polite">
      {#each items as item (item.id)}
        <WorkBlurb work={item} rank={item.raw_rank + 1} evidence={item.evidence} />
      {/each}
    </ul>
  </section>
{/if}
