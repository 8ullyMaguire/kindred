<script>
  import { fmtInt } from '../lib/format.js';
  let { boot } = $props();
  const stats = $derived(boot?.stats ?? null);
</script>

<section class="about-page prose">
  <h2 class="heading">About Kindred</h2>

  <p>
    Kindred is a reading companion over a <strong>local snapshot</strong> of the
    Archive of Our Own. It ranks works by how close they sit to one you already
    love, from bookmark co-occurrence, shared tags and a tag neighbourhood graph.
  </p>

  <h3>What this is not</h3>
  <ul>
    <li>It does not fetch anything from AO3 while you wait. No request reaches the network.</li>
    <li>It does not host fiction. Every result links back to AO3; the authors own their words.</li>
    <li>It does not have accounts, comments, kudos, or bookmarks of its own.</li>
    <li>It does not have an embedding model or a learned ranker in this port. Those signals are named in <code>meta.degraded</code> instead of being scored as zero.</li>
    <li>Search covers titles and authors. Summaries are not indexed here, and the page says so rather than pretending.</li>
    <li>It publishes no user-level data.</li>
  </ul>

  <h3>What is not here</h3>
  <p>
    The pages that <em>write</em> reader state are not available: the arena
    judge, the algorithm comparison, your own ranking, taste profiles, skip and
    block lists, profiles, and the crawl queue. They answered 410 the day the
    previous implementation was archived. This port reads the mirror and the vote
    store and never writes either — one writer is what keeps two implementations
    from disagreeing about the same rating, and there is now no second writer to
    disagree with.
  </p>
  <p>
    The read half of that state is here: <a href="/leaderboard">the leaderboard</a>,
    <a href="/rank/30788489">per-work ratings</a>, <a href="/eval">evaluation runs</a>
    and <a href="/themes">tag families</a> all read the arena's own tables. The
    vote store was not deleted when the old service stopped; it is waiting for the
    migration that would let this port write to it.
  </p>

  <h3>How ranking works</h3>
  <p>
    A candidate pool comes from the seed's rarest tags, its tag neighbourhood, and
    the works of readers who bookmarked the seed. Each candidate is scored on
    seven weighted signals, then diversified with MMR so ten near-identical
    works do not fill the page. Every result can show its own evidence, and the
    tune panel re-ranks in your browser from the same weights.
  </p>

  {#if stats}
    <h3>This mirror</h3>
    <dl class="corpus-facts">
      <dt>Works</dt><dd>{fmtInt(stats.works)}</dd>
      <dt>Tags</dt><dd>{fmtInt(stats.tags)}</dd>
      <dt>Bookmark links</dt><dd>{fmtInt(stats.interactions)}</dd>
      <dt>Mirror version</dt><dd>{boot.mirror}</dd>
      <dt>Newest work in mirror</dt><dd>{boot.max_updated || 'unknown'}</dd>
    </dl>
  {/if}

  <h3>Licence and provenance</h3>
  <p>
    Work metadata belongs to its authors and to the Organization for
    Transformative Works. Kindred is a private reading tool; it is not affiliated
    with AO3.
  </p>
</section>
