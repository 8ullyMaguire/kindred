<script>
  import { onMount } from 'svelte';
  import { api } from '../lib/api.js';
  import WorkBlurb from '../components/WorkBlurb.svelte';

  let { q, boot } = $props();

  let works = $state(boot?.works ?? []);
  let note = $state(boot?.note ?? '');
  let loading = $state(!boot && !!q);
  let error = $state(null);

  onMount(() => {
    if (boot || !q) return;
    api
      .search(q, 50)
      .then((body) => {
        works = body.works;
        note = body.note;
      })
      .catch((e) => (error = e))
      .finally(() => (loading = false));
  });
</script>

<section class="search-page">
  <h2 class="heading">Search</h2>
  <form class="seed-form" action="/search" method="get" role="search">
    <label for="search-q">Title or author</label>
    <div class="row">
      <input id="search-q" type="search" name="q" value={q} placeholder="e.g. coffee shop au" />
      <button type="submit">Search</button>
    </div>
  </form>
  {#if note}<p class="hint">{note}.</p>{/if}

  {#if loading}
    <p class="muted">Searching…</p>
  {:else if error}
    <div class="notice error" role="alert">{error.message}</div>
  {:else if !q}
    <p class="muted">Type a title or an author name above.</p>
  {:else if works.length === 0}
    <div class="empty" data-empty="true">
      <p>No works match <strong>{q}</strong> in this mirror.</p>
      <p class="hint">Search matches titles and authors only. Try a tag instead: <a href="/fandoms">browse fandoms</a>.</p>
    </div>
  {:else}
    <p class="meta-line">{works.length} results for <strong>{q}</strong></p>
    <ul class="work index group">
      {#each works as work (work.id)}
        <WorkBlurb {work} />
      {/each}
    </ul>
  {/if}
</section>
