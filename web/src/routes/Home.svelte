<script>
  import { navigate } from '../lib/router.js';
  import { fmtInt } from '../lib/format.js';
  import WorkBlurb from '../components/WorkBlurb.svelte';

  let { boot } = $props();

  let seedInput = $state('');
  const stats = $derived(boot?.stats ?? null);
  const examples = $derived(boot?.examples ?? []);

  function submit(event) {
    event.preventDefault();
    const value = seedInput.trim();
    if (!value) return;
    navigate(`/recommend?seed=${encodeURIComponent(value)}`);
  }
</script>

<section class="home">
  <div class="hero">
    <h2>What should I read next?</h2>
    <p class="tagline">
      Paste one work you loved. Kindred scores a snapshot of
      {#if stats}{fmtInt(stats.works)}{:else}a local copy{/if}
      works against it and re-ranks the list in your browser.
    </p>

    <form class="seed-form" onsubmit={submit}>
      <label for="seed">AO3 work URL or work id</label>
      <div class="row">
        <input
          id="seed"
          type="text"
          bind:value={seedInput}
          placeholder="https://archiveofourown.org/works/17249318"
          autocomplete="off"
        />
        <button type="submit">Find similar</button>
      </div>
    </form>

    <p class="secondary">
      Not sure where to start? <a href="/fandoms">Browse fandoms</a> or
      <a href="/search?q=slow+burn">search the mirror</a>.
    </p>
  </div>

  {#if stats}
    <dl class="corpus-facts">
      <dt>Works</dt><dd>{fmtInt(stats.works)}</dd>
      <dt>Tags</dt><dd>{fmtInt(stats.tags)}</dd>
      <dt>Bookmark links</dt><dd>{fmtInt(stats.interactions)}</dd>
      <dt>Mirror</dt><dd>{boot.mirror}</dd>
    </dl>
  {/if}

  <section aria-labelledby="popular-heading">
    <h3 id="popular-heading">Most kudos in this mirror</h3>
    <ul class="work index group">
      {#each examples as work (work.id)}
        <WorkBlurb {work} />
      {/each}
    </ul>
  </section>
</section>
