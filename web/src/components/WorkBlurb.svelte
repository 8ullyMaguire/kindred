<script>
  import { fmtInt, ratingClass, ratingLabel, warningClass, readingTime } from '../lib/format.js';
  import Evidence from './Evidence.svelte';

  let { work, score = null, evidence = null, rank = null, move = null } = $props();

  const rating = $derived(work?.rating || 'Not Rated');
  const warnings = $derived(work?.warnings || []);
  const fandoms = $derived(work?.fandoms || []);
  const tags = $derived((work?.tags || []).filter((t) => t.kind !== 'warning' && t.kind !== 'rating'));
</script>

<li id="work_{work.id}" class="work blurb group" role="article" data-work-id={work.id}>
  <div class="header module">
    <ul class="required-tags" aria-label="Rating and warnings">
      <li><a class="tag {ratingClass(rating)}" href={`/search?q=${encodeURIComponent(rating)}`} title={ratingLabel(rating)}><span class="text">{ratingLabel(rating)}</span></a></li>
      {#each warnings.slice(0, 3) as w}
        <li><span class="tag {warningClass(w.name)}" title={w.name}><span class="text">{w.name}</span></span></li>
      {/each}
    </ul>

    {#if move !== null && move !== 0}
    <!-- Movement since the weights last changed (R15). A re-tune that returns a
         different list with no memory of the old one is a new list, not a result. -->
    <span class="moved" data-move={move > 0 ? 'up' : 'down'} title="positions since the last weight change">
      {move > 0 ? '▲' : '▼'}{Math.abs(move)}
    </span>
  {/if}
  <h4 class="heading">
      <a href={`/works/${work.id}`}>{work.title}</a>
      by <span class="byline">{work.authors.join(', ')}</span>
      {#if rank}<span class="rank" title="position before re-ranking">#{rank}</span>{/if}
    </h4>

    <h5 class="fandoms heading">
      <span class="landmark">Fandoms:</span>
      {#each fandoms as f, i}
        <a class="tag" href={`/tags/${f.id}`}>{f.name}</a>{#if i < fandoms.length - 1}<span class="comma">, </span>{/if}
      {/each}
      {#if fandoms.length === 0}<span class="muted">fandom not recorded</span>{/if}
    </h5>

    <p class="datetime">
      {work.updated || 'date unknown'}
      {#if work.complete}
        <span class="status complete" title="complete">✓ Complete</span>
      {:else}
        <span class="status wip" title="work in progress">⟳ WIP</span>
      {/if}
      <span class="language" lang={work.language}>{work.language || 'language unknown'}</span>
    </p>
  </div>

  <h6 class="landmark heading">Tags</h6>
  <ul class="tags commas">
    {#each tags as tag}
      <li><a class="tag" href={`/tags/${tag.id}`}>{tag.name}</a></li>
    {/each}
  </ul>

  {#if work.summary}
    <h6 class="landmark heading">Summary</h6>
    <blockquote class="userstuff summary">{work.summary}</blockquote>
  {/if}

  <dl class="stats">
    <dt class="words">Words:</dt><dd class="words">{fmtInt(work.words)}</dd>
    {#if work.chapters}
      <dt class="chapters">Chapters:</dt><dd class="chapters">{work.chapters}</dd>
    {/if}
    <dt class="kudos">Kudos:</dt><dd class="kudos">{fmtInt(work.kudos)}</dd>
    <dt class="bookmarks">Bookmarks:</dt><dd class="bookmarks">{fmtInt(work.bookmarks)}</dd>
    <dt class="hits">Hits:</dt><dd class="hits">{fmtInt(work.hits)}</dd>
  </dl>

  {#if score !== null}
    <p class="score-line">
      <span class="score-bar"><span class="score-fill" style={`width:${Math.max(2, Math.min(100, Math.round(score * 100)))}%`}></span></span>
      <span class="score-value">match {Math.round(score * 100)}</span>
      {#if readingTime(work.words)}<span class="muted">· {readingTime(work.words)}</span>{/if}
    </p>
  {/if}

  <ul class="actions">
    <li>
      <a class="action ao3" href={work.url} target="_blank" rel="noopener noreferrer" data-external>Read on AO3 ↗</a>
    </li>
    <li><a class="action" href={`/recommend?seed=ao3_work:${work.id}`}>More like this</a></li>
  </ul>

  {#if evidence && evidence.length}
    <details class="why">
      <summary>Why this?</summary>
      <Evidence {evidence} />
    </details>
  {/if}
</li>
