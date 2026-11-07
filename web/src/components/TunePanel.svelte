<script>
  import { PRESETS, SIGNAL_LABELS, normalise } from '../lib/tune.js';
  import { ALGOS } from '../lib/algo.js';

  let { weights, spec, algo = '', onChange, onPreset, onAlgo } = $props();

  const sum = $derived(Object.values(weights).reduce((a, b) => a + b, 0));

  function set(field, value) {
    onChange({ ...weights, [field]: Number(value) });
  }

  function reset() {
    onChange({ ...spec.defaults });
  }
</script>

<section class="tune-panel" aria-labelledby="tune-heading">
  <h3 id="tune-heading">Tune</h3>
  <p class="hint">
    Weights are renormalised before scoring, so only their ratios matter.
  </p>

  <label class="algo">
    <span>Algorithm</span>
    <select value={algo} onchange={(e) => onAlgo(e.currentTarget.value)}>
      <option value="">Default (together)</option>
      {#each ALGOS as a}
        <option value={a.name}>{a.label}</option>
      {/each}
    </select>
  </label>
  <p class="hint">
    An algorithm is a weight vector, not a different ranking engine: the candidates
    are identical and only the mix changes. The choice is kept in this browser and
    can travel in the URL as <code>?algo=</code>.
  </p>

  <div class="presets">
    {#each Object.entries(PRESETS) as [key, preset]}
      <button type="button" onclick={() => onPreset(key)}>{preset.label}</button>
    {/each}
  </div>

  {#each spec.fields as field}
    <label class="slider">
      <span>{SIGNAL_LABELS[field] || field}</span>
      <input
        type="range"
        min="0"
        max="0.5"
        step="0.01"
        value={weights[field] ?? 0}
        oninput={(e) => set(field, e.currentTarget.value)}
      />
      <output>{((weights[field] ?? 0) * 100).toFixed(0)}%</output>
    </label>
  {/each}

  <p class="sum" class:off={Math.abs(sum - 1) > 0.02}>
    sum {sum.toFixed(2)} {#if Math.abs(sum - 1) > 0.02}(renormalised on use){/if}
  </p>
  <p class="normalised">as used: {Object.entries(normalise(weights)).map(([k, v]) => `${k} ${(v * 100).toFixed(0)}%`).join(' · ')}</p>
  <button type="button" class="linkish" onclick={reset}>Reset to defaults</button>
</section>
