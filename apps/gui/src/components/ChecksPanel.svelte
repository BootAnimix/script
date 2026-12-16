<script lang="ts">
  import CheckmarkFilled from 'carbon-icons-svelte/lib/CheckmarkFilled.svelte';
  import ErrorFilled from 'carbon-icons-svelte/lib/ErrorFilled.svelte';
  import InformationFilled from 'carbon-icons-svelte/lib/InformationFilled.svelte';
  import WarningAltFilled from 'carbon-icons-svelte/lib/WarningAltFilled.svelte';
  import { studio } from '../lib/studio.svelte';
  import type { Diagnostic } from '../lib/types';

  interface Fix {
    label: string;
    run: () => unknown;
  }

  const rank = (d: Diagnostic) => (d.blocks_export ? 0 : d.severity === 'info' ? 2 : 1);
  const sorted = $derived([...studio.diagnostics].sort((a, b) => rank(a) - rank(b)));

  const partOf = (d: Diagnostic) =>
    studio.manifest?.descriptor.parts.findIndex(
      (p) => p.path === d.file_or_part || d.file_or_part?.startsWith(`${p.path}/`),
    ) ?? -1;

  /** Repairs that are safe to offer as one click. */
  function fixFor(d: Diagnostic): Fix | null {
    const index = partOf(d);
    const part = studio.manifest?.descriptor.parts[index];
    if (d.code === 'BA-DSC-003') return { label: 'Add part', run: () => studio.addPart() };
    if (d.code === 'BA-DSC-007') {
      return {
        label: 'Remove unrecognised lines',
        run: () =>
          studio.edit('Remove unrecognised lines', (m) => (m.descriptor.preserved_directives = [])),
      };
    }
    if (d.code === 'BA-DSC-004') {
      return {
        label: 'Stop it when boot finishes',
        run: () =>
          studio.edit('Stop loop when boot finishes', (m) => {
            m.descriptor.parts[index].mode = { mode: 'play_interruptible' };
          }),
      };
    }
    if (d.code === 'BA-DSC-005' && part && !studio.assetsOf(part.path)?.frames.length) {
      return {
        label: 'Add frames…',
        run: () => {
          studio.selectPart(index);
          return studio.addFrames();
        },
      };
    }
    if (d.code === 'BA-FRM-003') {
      return {
        label: 'Scale to fit on export',
        run: () =>
          studio.edit('Scale frames on export', (m) => {
            m.transforms.resize = [m.descriptor.width, m.descriptor.height, 'contain'];
          }),
      };
    }
    return null;
  }

</script>

{#if sorted.length === 0}
  <div class="clear">
    <span class="ok"><CheckmarkFilled size={24} /></span>
    <p>No problems found. This project is ready to export.</p>
  </div>
{:else}
  <ul>
    {#each sorted as d, i (i)}
      {@const fix = fixFor(d)}
      {@const index = partOf(d)}
      <li>
        {#if d.blocks_export}
          <span class="error" title="Must be fixed before exporting"><ErrorFilled size={16} /></span>
        {:else if d.severity === 'info'}
          <span class="info" title="Good to know"><InformationFilled size={16} /></span>
        {:else}
          <span class="warning" title="Worth a look"><WarningAltFilled size={16} /></span>
        {/if}
        <div>
          <p class="selectable message">{d.message}</p>
          <p class="selectable muted">{d.remediation}</p>
          <div class="actions">
            {#if fix}<button class="btn small" onclick={fix.run}>{fix.label}</button>{/if}
            {#if index >= 0}
              <button
                class="btn quiet small"
                onclick={() => {
                  studio.selectPart(index);
                  studio.tab = 'part';
                }}>Go to part</button
              >
            {/if}
            <span class="mono muted code">{d.code}</span>
          </div>
        </div>
      </li>
    {/each}
  </ul>
{/if}

{#if studio.schedule?.fidelity_warnings.length}
  <section>
    <h2>What the preview leaves out</h2>
    <ul class="notes">
      {#each studio.schedule.fidelity_warnings as warning, i (i)}<li>{warning}</li>{/each}
    </ul>
  </section>
{/if}

<style>
  .clear {
    display: grid;
    justify-items: start;
    gap: 10px;
  }

  ul {
    display: grid;
    gap: 18px;
  }

  ul:not(.notes) li {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: 10px;
  }

  li > span {
    padding-top: 1px;
  }

  p {
    overflow-wrap: anywhere;
  }

  .message {
    margin-bottom: 2px;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 4px;
    margin-top: 8px;
  }

  .code {
    margin-left: auto;
    font-size: 11px;
  }

  .error {
    color: var(--error);
  }

  .warning {
    color: var(--warning);
  }

  .info {
    color: var(--accent);
  }

  .ok {
    color: var(--success);
  }

  section {
    padding-top: 18px;
    border-top: 1px solid var(--line);
  }

  .notes {
    gap: 8px;
    margin-top: 8px;
    color: var(--text-soft);
  }
</style>
