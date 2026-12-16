<script lang="ts">
  import CheckmarkFilled from 'carbon-icons-svelte/lib/CheckmarkFilled.svelte';
  import ChevronDown from 'carbon-icons-svelte/lib/ChevronDown.svelte';
  import ErrorFilled from 'carbon-icons-svelte/lib/ErrorFilled.svelte';
  import Help from 'carbon-icons-svelte/lib/Help.svelte';
  import Redo from 'carbon-icons-svelte/lib/Redo.svelte';
  import Undo from 'carbon-icons-svelte/lib/Undo.svelte';
  import WarningAltFilled from 'carbon-icons-svelte/lib/WarningAltFilled.svelte';
  import { count } from '../lib/format';
  import { recents } from '../lib/recents.svelte';
  import { studio } from '../lib/studio.svelte';
  import { tour } from '../lib/tour.svelte';
  import Menu, { type MenuItem } from './Menu.svelte';

  const projectItems = $derived<MenuItem[]>([
    { label: 'Open project…', hint: 'Ctrl+O', run: () => studio.openProject() },
    { label: 'Import…', hint: 'Ctrl+I', run: () => (studio.dialog = { type: 'import', source: null }) },
    { label: 'Open the sample', run: () => studio.openSample() },
    ...recents.items
      .filter((r) => r.path !== studio.snapshot?.project_dir)
      .slice(0, 4)
      .map((r, i) => ({
        label: r.name,
        hint: i === 0 ? 'Recent' : undefined,
        separated: i === 0,
        run: () => studio.openProject(r.path),
      })),
    {
      label: 'Show project folder',
      separated: true,
      disabled: !studio.isOpen,
      run: () => studio.showProjectFolder(),
    },
    { label: 'Close project', disabled: !studio.isOpen, run: () => studio.closeProject() },
  ]);

  const helpItems: MenuItem[] = [
    { label: 'Take the tour', run: () => tour.begin() },
    {
      label: 'How boot animations work',
      run: () => (studio.dialog = { type: 'help', page: 'basics' }),
    },
    {
      label: 'Keyboard shortcuts',
      hint: '?',
      run: () => (studio.dialog = { type: 'help', page: 'shortcuts' }),
    },
  ];
</script>

<header>
  <img src="/logo-128.png" alt="BootAnimix" width="26" height="26" />
  <Menu label="Project" items={projectItems}>
    <span class="truncate name">{studio.isOpen ? studio.manifest?.name : 'Project'}</span>
    <ChevronDown size={16} />
  </Menu>

  {#if studio.isOpen}
    {@const undo = studio.snapshot?.undo_label}
    {@const redo = studio.snapshot?.redo_label}
    <button
      class="btn quiet"
      disabled={!studio.snapshot?.dirty}
      title="Save (Ctrl+S)"
      onclick={studio.save}
    >
      {#if studio.snapshot?.dirty}<span class="dot"></span>Save{:else}Saved{/if}
    </button>
    <div class="pair">
      <button
        class="btn quiet icon"
        disabled={!undo}
        aria-label={undo ? `Undo: ${undo}` : 'Undo'}
        title={undo ? `Undo: ${undo} (Ctrl+Z)` : 'Nothing to undo'}
        onclick={studio.undo}><Undo size={16} /></button
      >
      <button
        class="btn quiet icon"
        disabled={!redo}
        aria-label={redo ? `Redo: ${redo}` : 'Redo'}
        title={redo ? `Redo: ${redo} (Ctrl+Shift+Z)` : 'Nothing to redo'}
        onclick={studio.redo}><Redo size={16} /></button
      >
    </div>
  {/if}

  <div class="spacer"></div>

  {#if studio.isOpen}
    <button class="btn quiet status" data-tour="checks" onclick={() => (studio.tab = 'checks')}>
      {#if studio.blockers.length}
        <span class="error"><ErrorFilled size={16} /></span>
        {count(studio.blockers.length, 'problem')} to fix
      {:else if studio.warnings.length}
        <span class="warning"><WarningAltFilled size={16} /></span>
        {count(studio.warnings.length, 'warning')}
      {:else}
        <span class="ok"><CheckmarkFilled size={16} /></span>
        Ready to export
      {/if}
    </button>
  {/if}
  <Menu label="Help" items={helpItems} icon align="end"><Help size={20} /></Menu>
  {#if studio.isOpen}
    <button
      class="btn primary"
      data-tour="export"
      title="Export (Ctrl+E)"
      onclick={() => (studio.dialog = { type: 'export' })}>Export</button
    >
  {/if}
</header>

<style>
  header {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 48px;
    padding: 0 12px 0 14px;
    border-bottom: 1px solid var(--line);
    background: var(--surface);
  }

  .name {
    max-width: 260px;
    color: var(--text);
  }

  .pair {
    display: flex;
  }

  .spacer {
    flex: 1;
  }

  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--accent);
  }

  .status span {
    display: flex;
  }

  .error {
    color: var(--error);
  }

  .warning {
    color: var(--warning);
  }

  .ok {
    color: var(--success);
  }
</style>
