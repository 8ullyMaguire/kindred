<script>
  import { onMount } from 'svelte';
  import { location, readBoot, startRouter, params } from './lib/router.js';
  import Home from './routes/Home.svelte';
  import Work from './routes/Work.svelte';
  import Search from './routes/Search.svelte';
  import Tag from './routes/Tag.svelte';
  import Results from './routes/Results.svelte';
  import Fandoms from './routes/Fandoms.svelte';
  import About from './routes/About.svelte';
  import NotFound from './routes/NotFound.svelte';
  import ListPage from './routes/ListPage.svelte';

  const initialBoot = readBoot();
  const initialPath = window.location.pathname;
  const initialSearch = window.location.search;

  let current = $state({ path: initialPath, search: initialSearch });

  $effect(() => {
    const unsubscribe = location.subscribe((value) => {
      current = value;
    });
    return unsubscribe;
  });

  function resolve(path) {
    if (path === '/') return { name: 'home', params: {} };
    if (path === '/search') return { name: 'search', params: {} };
    if (path === '/fandoms') return { name: 'fandoms', params: {} };
    if (path === '/about') return { name: 'about', params: {} };
    if (path === '/recommend') return { name: 'results', params: {} };
    // Server-rendered list pages (P1). They carry their whole payload in
    // data-boot and are never fetched client-side, so the router only has to
    // recognise them enough to render the SSR payload instead of a 404.
    const listPrefixes = [
      '/neighbours', '/underrated', '/surprise', '/path', '/author', '/media',
      '/themes', '/leaderboard', '/rank', '/eval', '/mirror', '/arena', '/algo',
      '/my-ranking', '/skipped', '/choose', '/related', '/new', '/block',
      '/profiles', '/profile', '/crawl',
      // Routes the server renders that this list forgot. Missing one does not 404 at the edge:
      // the server sends the page, the SPA mounts, and "This page does not exist" replaces the
      // content a second later. /stats did exactly that while curl answered 200.
      '/stats', '/today', '/room', '/mix', '/opposing', '/disagree', '/feed', '/sitemap',
    ];
    if (listPrefixes.some((p) => path === p || path.startsWith(p + '/'))) {
      return { name: 'list', params: { path } };
    }
    // The server is authoritative. If it shipped a payload for this path, the SPA renders that
    // payload instead of claiming the page does not exist — which is how a forgotten prefix
    // turned a working page into a 404 after hydration.
    if (initialBoot && initialBoot.page === path) {
      return { name: 'list', params: { path } };
    }
    const w = params(path, '/works/:id');
    if (w) return { name: 'work', params: w };
    const t = params(path, '/tags/:id');
    if (t) return { name: 'tag', params: t };
    return { name: 'notfound', params: {} };
  }

  const route = $derived(resolve(current.path));
  const boot = $derived(
    current.path === initialPath && current.search === initialSearch ? initialBoot : null,
  );
  const searchParams = $derived(new URLSearchParams(current.search));

  onMount(() => {
    startRouter();
    const ssr = document.getElementById('ssr');
    if (ssr) ssr.remove();
  });
</script>

{#key `${route.name}:${JSON.stringify(route.params)}:${current.search}`}
  {#if route.name === 'home'}
    <Home {boot} />
  {:else if route.name === 'work'}
    <Work id={route.params.id} {boot} />
  {:else if route.name === 'search'}
    <Search q={searchParams.get('q') || ''} {boot} />
  {:else if route.name === 'tag'}
    <Tag id={route.params.id} {boot} />
  {:else if route.name === 'results'}
    <Results
      seed={searchParams.get('seed') || ''}
      tune={searchParams.get('tune') || ''}
      given={searchParams.get('algo') || ''}
      {boot}
    />
  {:else if route.name === 'list'}
    <ListPage {boot} />
  {:else if route.name === 'fandoms'}
    <Fandoms {boot} />
  {:else if route.name === 'about'}
    <About {boot} />
  {:else}
    <NotFound />
  {/if}
{/key}
