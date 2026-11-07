<script>
  import { onMount } from 'svelte';
  import { api } from '../lib/api.js';
  import { fmtInt } from '../lib/format.js';
  import WorkBlurb from '../components/WorkBlurb.svelte';

  let { id, boot } = $props();

  let tag = $state(boot?.tag ?? null);
  let works = $state(boot?.works ?? []);
  let related = $state(boot?.related ?? []);
  let loading = $state(!boot);
  let error = $state(null);

  onMount(() => {
    if (boot) return;
    api
      .tag(id)
      .then((body) => {
        tag = body.tag;
        works = body.works;
        related = body.related;
      })
      .catch((e) => (error = e))
      .finally(() => (loading = false));
  });
</script>

{#if loading}
  <p class="muted">Loading tag…</p>
{:else if error}
  <div class="notice error" role="alert"><strong>{error.code}</strong> — {error.message}</div>
{:else if tag}
  <section class="tag-page">
    <header class="tag-page__header">
      <h2 class="heading">{tag.name}</h2>
      <p class="meta-line">{fmtInt(tag.support)} works carry this tag in the mirror · {tag.kind}</p>
    </header>

    {#if related.length}
      <section class="related" aria-labelledby="related-heading">
        <h3 id="related-heading">Often tagged together</h3>
        <ul class="tags commas">
          {#each related as r}
            <li><a class="tag" href={`/tags/${r.id}`}>{r.name}</a> <span class="muted count">{fmtInt(r.count)}</span></li>
          {/each}
        </ul>
      </section>
    {/if}

    <h3>Works</h3>
    <ul class="work index group">
      {#each works as work (work.id)}
        <WorkBlurb {work} />
      {/each}
    </ul>
  </section>
{/if}
