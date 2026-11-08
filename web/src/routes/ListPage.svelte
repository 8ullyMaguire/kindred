<script>
  import { onMount } from 'svelte';
  import WorkBlurb from '../components/WorkBlurb.svelte';
  import { clear as clearHistory, hideParam, summary as historySummary } from '../lib/session.js';

  let { boot } = $props();
  const title = $derived(boot?.title || 'Kindred');
  const lede = $derived(boot?.lede || '');
  const note = $derived(boot?.note || null);
  const blocks = $derived(boot?.blocks || []);
  const cards = $derived(boot?.cards || []);
  const kind = $derived(boot?.kind || '');
  const meta = $derived(boot?.meta || null);

  // R3: the surprise page keeps what this browser has seen out of the next pick, and lets
  // the reader throw that history away in one click. Nothing about the history is stored
  // server-side, so "forget" is genuinely local and immediately true.
  let hide = $state('');
  let historyNote = $state('');
  function refreshHistory() {
    hide = hideParam();
    historyNote = historySummary();
  }
  function forget() {
    clearHistory();
    refreshHistory();
  }
  onMount(refreshHistory);
</script>

<section class="list-page" data-kind={boot?.kind || ''}>
  <header class="list-page__header">
    <h2 class="heading">{title}</h2>
    {#if lede}<p class="lede">{lede}</p>{/if}
    {#if note}<p class="note" data-empty>{note}</p>{/if}
  </header>

  {#if kind === 'surprise'}
    <form class="surprise-form" method="get" action="/surprise" data-surprise>
      <input type="hidden" name="hide" value={hide} />
      <label for="j-max">At most</label>
      <input id="j-max" type="number" name="max_words" min="100" step="100" placeholder="words" />
      <label for="j-rating">Rating</label>
      <select id="j-rating" name="rating">
          <option value="">any</option>
          <option>General Audiences</option>
          <option>Teen And Up Audiences</option>
          <option>Mature</option>
          <option>Explicit</option>
        </select>
      <label for="j-complete">Status</label>
      <select id="j-complete" name="complete">
          <option value="">any</option>
          <option value="true">complete</option>
          <option value="false">in progress</option>
        </select>
      <label for="j-fandom">Not in fandom</label>
      <input id="j-fandom" type="text" name="not_fandom" placeholder="e.g. Naruto" />
      <button type="submit">Surprise me again</button>
      <button type="button" class="link" onclick={forget} data-forget>Forget my history</button>
    </form>
    {#if historyNote}
      <p class="muted" data-history>{historyNote}</p>
    {:else}
      <p class="muted" data-history>No history in this browser yet. Works you open are remembered here, and only here.</p>
    {/if}
    {#if boot?.query}<p class="muted" data-query>Constraints: <code>{boot.query}</code></p>{/if}
  {/if}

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
