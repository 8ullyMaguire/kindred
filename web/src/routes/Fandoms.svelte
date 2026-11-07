<script>
  import { fmtInt } from '../lib/format.js';

  let { boot } = $props();
  let filter = $state('');
  const fandoms = $derived(boot?.fandoms ?? []);
  const shown = $derived(
    filter ? fandoms.filter((f) => f.name.toLowerCase().includes(filter.toLowerCase())) : fandoms,
  );
</script>

<section class="fandoms-page">
  <h2 class="heading">Fandoms</h2>
  <p class="hint">
    {fmtInt(boot?.total ?? fandoms.length)} fandoms with at least 200 works in this mirror.
    This list is derived from tag shape, because the mirror's own tag-type column is flat.
  </p>
  <input type="search" bind:value={filter} placeholder="Filter fandoms…" aria-label="Filter fandoms" />
  <ul class="fandom-index">
    {#each shown as fandom (fandom.id)}
      <li>
        <a href={`/tags/${fandom.id}`}>{fandom.name}</a>
        <span class="count">{fmtInt(fandom.works)} works</span>
      </li>
    {/each}
  </ul>
  {#if shown.length === 0}<p class="muted">No fandom matches that filter.</p>{/if}
</section>
