<script>
  import { RATINGS, WARNINGS, activeFilterCount } from '../lib/filters.js';

  let { filters, languages, onChange } = $props();

  function toggle(listName, value) {
    const list = filters[listName];
    const next = list.includes(value) ? list.filter((v) => v !== value) : [...list, value];
    onChange({ ...filters, [listName]: next });
  }

  function set(field, value) {
    onChange({ ...filters, [field]: value });
  }

  const count = $derived(activeFilterCount(filters));
</script>

<aside class="filters" aria-labelledby="filters-heading">
  <h3 id="filters-heading">Filters {#if count}<span class="badge">{count}</span>{/if}</h3>

  <fieldset>
    <legend>Rating</legend>
    {#each RATINGS as rating}
      <label><input type="checkbox" checked={filters.ratings.includes(rating)} onchange={() => toggle('ratings', rating)} /> {rating}</label>
    {/each}
  </fieldset>

  <fieldset>
    <legend>Exclude warnings</legend>
    {#each WARNINGS as warning}
      <label><input type="checkbox" checked={filters.excludeWarnings.includes(warning)} onchange={() => toggle('excludeWarnings', warning)} /> {warning}</label>
    {/each}
  </fieldset>

  <fieldset>
    <legend>Words</legend>
    <label>at least <input type="number" min="0" step="1000" value={filters.minWords} oninput={(e) => set('minWords', Number(e.currentTarget.value))} /></label>
    <label>at most <input type="number" min="0" step="1000" value={filters.maxWords} oninput={(e) => set('maxWords', Number(e.currentTarget.value))} /></label>
  </fieldset>

  <fieldset>
    <legend>Completion</legend>
    <label><input type="radio" name="completion" checked={filters.completion === 'any'} onchange={() => set('completion', 'any')} /> any</label>
    <label><input type="radio" name="completion" checked={filters.completion === 'complete'} onchange={() => set('completion', 'complete')} /> complete only</label>
    <label><input type="radio" name="completion" checked={filters.completion === 'wip'} onchange={() => set('completion', 'wip')} /> in progress</label>
  </fieldset>

  {#if languages.length > 1}
    <fieldset>
      <legend>Language</legend>
      <select value={filters.language} onchange={(e) => set('language', e.currentTarget.value)}>
        <option value="">any</option>
        {#each languages as lang}
          <option value={lang}>{lang}</option>
        {/each}
      </select>
    </fieldset>
  {/if}
</aside>
