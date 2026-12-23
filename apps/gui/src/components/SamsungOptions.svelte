<script lang="ts">
  import { seconds } from '../lib/format';
  import type { SamsungExportSettings, SamsungPlan } from '../lib/types';

  interface Props {
    settings: SamsungExportSettings;
    /** `null` until it is worked out, or when there is a problem. */
    plan: SamsungPlan | null;
    /** Names of the parts that have frames. */
    parts: string[];
  }

  let { settings = $bindable(), plan, parts }: Props = $props();
  const id = $props.id();

  const USUAL = 12;
  const speeds = $derived([...new Set([USUAL, 15, 20, 24, 30, settings.fps])].sort((a, b) => a - b));
  const shutdownParts = $derived([
    ...new Set([...parts, ...(settings.shutdown_part ? [settings.shutdown_part] : [])]),
  ]);
</script>

{#snippet show(role: 'intro' | 'loop')}
  {@const clip = plan?.clips.find((c) => c.role === role)}
  <strong class="truncate">{clip?.parts.join(', ') ?? '…'}</strong>
  {#if clip}
    {@const length = seconds(Math.round(clip.seconds * 10) / 10)}
    <span class="muted">
      {#if role === 'intro'}{length}, once{:else if clip.still}Still picture{:else}{length}, repeated{/if}
    </span>
  {/if}
{/snippet}

<section>
  <h2>What the phone will show</h2>
  <div class="clips">
    <div>
      <span class="when">Switching on</span>
      {@render show('intro')}
    </div>
    <div>
      <span class="when">Until it has started</span>
      {@render show('loop')}
    </div>
    <div>
      <label class="when" for="{id}-shutdown">Switching off</label>
      <select
        id="{id}-shutdown"
        value={settings.shutdown_part ?? ''}
        onchange={(event) => (settings.shutdown_part = event.currentTarget.value || null)}
      >
        <option value="">Samsung’s own</option>
        {#each shutdownParts as part (part)}<option value={part}>{part}</option>{/each}
      </select>
    </div>
  </div>
  {#if plan}
    <ul class="notes">
      <li>
        Made for a screen of {plan.width} × {plan.height}. The installer warns you if yours is
        different.
      </li>
      {#each plan.notes as note (note)}<li>{note}</li>{/each}
    </ul>
  {/if}
</section>

<div class="field">
  <label for="{id}-speed">Pictures per second</label>
  <select
    id="{id}-speed"
    value={settings.fps}
    onchange={(event) => (settings.fps = Number(event.currentTarget.value))}
  >
    {#each speeds as fps (fps)}
      <option value={fps}>{fps}{fps === USUAL ? ', as usual on Samsung phones' : ''}</option>
    {/each}
  </select>
  <p class="hint">
    The module asks the phone for this speed. If everything then plays too slowly, your phone insists
    on {USUAL}, so export again with that.
  </p>
</div>

<style>
  .clips {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    margin: 10px 0;
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }

  .clips > div {
    display: grid;
    align-content: start;
    gap: 3px;
    padding: 11px 14px 12px;
  }

  .clips > div + div {
    border-left: 1px solid var(--line);
  }

  .when {
    color: var(--text-soft);
    font-size: 12px;
  }

  strong {
    font-weight: 500;
  }

  .clips .muted {
    font-size: 12px;
  }

  .clips select {
    margin-top: 3px;
  }

  .notes {
    display: grid;
    gap: 4px;
    padding-left: 18px;
    list-style: disc;
    color: var(--text-soft);
    font-size: 13px;
  }
</style>
