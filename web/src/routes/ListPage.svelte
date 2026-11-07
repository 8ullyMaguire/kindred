<script>
  import WorkBlurb from '../components/WorkBlurb.svelte';

  let { boot } = $props();
  const title = $derived(boot?.title || 'Kindred');
  const lede = $derived(boot?.lede || '');
  const note = $derived(boot?.note || null);
  const blocks = $derived(boot?.blocks || []);
  const cards = $derived(boot?.cards || []);
  const meta = $derived(boot?.meta || null);
</script>

<section class="list-page" data-kind={boot?.kind || ''}>
  <header class="list-page__header">
    <h2 class="heading">{title}</h2>
    {#if lede}<p class="lede">{lede}</p>{/if}
    {#if note}<p class="note" data-empty>{note}</p>{/if}
  </header>

  {#if cards.length}
    <ol class="work index group">
      {#each cards as work (work.id)}
        <WorkBlurb {work} />
      {/each}
    </ol>
  {/if}

  {#each blocks as block, i (i)}
    <section class="list-block">
      <h3 class="heading">{block.heading}</h3>
      {#if block.rows?.length}
        <dl class="stats-list">
          {#each block.rows as row, j (j)}
            <div class="stats-list__row">
              <dt>
                {#if row.href}
                  <a href={row.href}>{row.label}</a>
                {:else}
                  {row.label}
                {/if}
              </dt>
              {#if row.note}<dd>{row.note}</dd>{/if}
            </div>
          {/each}
        </dl>
      {:else}
        <p class="muted" data-empty>Nothing to list here yet.</p>
      {/if}
    </section>
  {/each}

  {#if meta}
    <footer class="list-page__meta">
      {#each Object.entries(meta) as [k, v] (k)}
        <span><strong>{k.replace(/_/g, ' ')}</strong> {String(v)}</span>
      {/each}
    </footer>
  {/if}
</section>
