<script lang="ts">
  import AnimationPanel from './AnimationPanel.svelte';
  import ChecksPanel from './ChecksPanel.svelte';
  import PartPanel from './PartPanel.svelte';
  import { studio, type InspectorTab } from '../lib/studio.svelte';

  const issues = $derived(studio.blockers.length + studio.warnings.length);
  const tabs = $derived<{ id: InspectorTab; label: string }[]>([
    { id: 'part', label: 'Part' },
    { id: 'animation', label: 'Animation' },
    { id: 'checks', label: issues ? `Checks (${issues})` : 'Checks' },
  ]);

  function onkeydown(event: KeyboardEvent) {
    const by = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
    if (!by) return;
    event.preventDefault();
    event.stopPropagation();
    const at = tabs.findIndex((t) => t.id === studio.tab);
    studio.tab = tabs[(at + by + tabs.length) % tabs.length].id;
    document.getElementById(`tab-${studio.tab}`)?.focus();
  }
</script>

<aside data-tour="inspector" aria-label="Settings">
  <div class="tabs" role="tablist" aria-label="Settings" tabindex="-1" {onkeydown}>
    {#each tabs as { id, label } (id)}
      <button
        id="tab-{id}"
        role="tab"
        aria-selected={studio.tab === id}
        aria-controls="inspector-panel"
        tabindex={studio.tab === id ? 0 : -1}
        onclick={() => (studio.tab = id)}>{label}</button
      >
    {/each}
  </div>
  <div class="panel" id="inspector-panel" role="tabpanel" aria-labelledby="tab-{studio.tab}">
    {#if studio.tab === 'part'}<PartPanel />
    {:else if studio.tab === 'animation'}<AnimationPanel />
    {:else}<ChecksPanel />{/if}
  </div>
</aside>

<style>
  aside {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    min-height: 0;
    border-left: 1px solid var(--line);
    background: var(--surface);
  }

  .tabs {
    display: flex;
    gap: 18px;
    padding: 0 18px;
    border-bottom: 1px solid var(--line);
  }

  [role='tab'] {
    height: 44px;
    border-bottom: 2px solid transparent;
    color: var(--text-muted);
    font-weight: 500;
  }

  [role='tab']:hover {
    color: var(--text);
  }

  [role='tab'][aria-selected='true'] {
    border-color: var(--text);
    color: var(--text);
  }

  .panel {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 20px;
    align-content: start;
    padding: 18px;
    overflow-y: auto;
  }
</style>
