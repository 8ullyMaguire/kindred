<script>
  import { SIGNAL_LABELS } from '../lib/tune.js';
  let { evidence = [] } = $props();
  const rows = $derived(
    [...evidence].sort((a, b) => b.contribution - a.contribution),
  );
</script>

<table class="evidence">
  <thead>
    <tr><th>signal</th><th>value</th><th>weight</th><th>contribution</th></tr>
  </thead>
  <tbody>
    {#each rows as e}
      <tr>
        <td>{SIGNAL_LABELS[e.signal] || e.signal}</td>
        <td>{e.raw.toFixed(3)}</td>
        <td>{e.weight.toFixed(2)}</td>
        <td>{e.contribution.toFixed(3)}</td>
      </tr>
    {/each}
  </tbody>
</table>
