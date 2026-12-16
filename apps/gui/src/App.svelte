<script lang="ts">
  import { isTauri } from '@tauri-apps/api/core';
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { onMount, untrack } from 'svelte';
  import ExportDialog from './components/ExportDialog.svelte';
  import Filmstrip from './components/Filmstrip.svelte';
  import HelpDialog from './components/HelpDialog.svelte';
  import ImportDialog from './components/ImportDialog.svelte';
  import Inspector from './components/Inspector.svelte';
  import PartList from './components/PartList.svelte';
  import Stage from './components/Stage.svelte';
  import Toasts from './components/Toasts.svelte';
  import TopBar from './components/TopBar.svelte';
  import Tour from './components/Tour.svelte';
  import Transport from './components/Transport.svelte';
  import UnsavedDialog from './components/UnsavedDialog.svelte';
  import Welcome from './components/Welcome.svelte';
  import { count } from './lib/format';
  import { player } from './lib/player.svelte';
  import { studio } from './lib/studio.svelte';
  import { tour } from './lib/tour.svelte';
  import { focusMoves, typingEnds, typingStarts, undoesTyping } from './lib/typing';

  const desktop = isTauri();
  let dropping = $state<string[] | null>(null);

  onMount(() => {
    if (!desktop) return;
    void studio.start();
    const window = getCurrentWindow();
    const unlisten = [
      getCurrentWebview().onDragDropEvent(({ payload }) => {
        // A dialog or the tour has the user's attention; ignore stray drops.
        const ready = !studio.dialog && !studio.busy && tour.step === null;
        if (payload.type === 'enter') dropping = ready ? payload.paths : null;
        else if (payload.type === 'leave') dropping = null;
        else if (payload.type === 'drop') {
          dropping = null;
          if (ready) void studio.drop(payload.paths);
        }
      }),
      window.onCloseRequested(async (event) => {
        if (!studio.snapshot?.dirty) return;
        event.preventDefault();
        if (await studio.confirmDiscard()) await window.destroy();
      }),
      window.onFocusChanged(({ payload: focused }) => {
        if (focused && !studio.busy) void studio.refresh();
      }),
    ];
    return () => unlisten.forEach((stop) => void stop.then((f) => f()));
  });

  $effect(() => {
    void studio.schedule;
    untrack(() => player.sync());
  });

  // Most intros start on an empty frame, so greet an opened project by playing it.
  const projectDir = $derived(studio.snapshot?.project_dir);
  $effect(() => {
    if (!projectDir) return;
    untrack(() => {
      player.seek(0);
      if (!matchMedia('(prefers-reduced-motion: reduce)').matches) player.play();
    });
  });

  $effect(() => {
    const { title } = studio;
    document.title = title;
    if (desktop) void getCurrentWindow().setTitle(title);
  });

  function stepHistory(redo: boolean) {
    typingEnds();
    void (redo ? studio.redo() : studio.undo());
  }

  function onkeydown(event: KeyboardEvent) {
    if (!desktop || studio.dialog || studio.busy) return;
    const target = event.target as HTMLElement;
    const typing = target.matches('input:not([type="radio"], [type="checkbox"]), select');
    const command = event.ctrlKey || event.metaKey;
    // Layouts such as Cyrillic type other letters, so go by the key's position there.
    const latin = event.key.charCodeAt(0) < 128;
    const key = (latin ? event.key : event.code.replace('Key', '')).toLowerCase();

    if (command) {
      if (typing && key === 'a') return;
      const redo = key === 'y' || (key === 'z' && event.shiftKey);
      if ((redo || key === 'z') && undoesTyping(target, redo)) return;
      const action = {
        o: () => studio.openProject(),
        i: () => (studio.dialog = { type: 'import', source: null }),
        s: () => {
          target.blur(); // Commit the field being edited first.
          void studio.save();
        },
        e: () => studio.isOpen && (studio.dialog = { type: 'export' }),
        z: () => stepHistory(redo),
        y: () => stepHistory(redo),
      }[key];
      if (!action) return;
      event.preventDefault();
      if (tour.step === null) void action();
      return;
    }
    if (typing || event.altKey || !studio.isOpen) return;

    const action = {
      // A focused button or option reacts to Space itself.
      ' ': target.matches('button, input, summary') ? undefined : player.toggle,
      arrowleft: () => player.step(-1),
      arrowright: () => player.step(1),
      home: () => player.seek(0),
      end: () => player.seek(player.length - 1),
      b: () => !studio.solo && player.length > 0 && studio.finishBootAt(player.tick),
      '?': () => (studio.dialog = { type: 'help', page: 'shortcuts' }),
    }[key];
    if (!action) return;
    event.preventDefault();
    void action();
  }
</script>

<svelte:window
  {onkeydown}
  onbeforeinput={typingStarts}
  onchange={typingEnds}
  onfocusin={focusMoves}
/>

{#if !desktop}
  <main class="browser">
    <img src="/logo-128.png" alt="" width="72" height="72" />
    <h1>BootAnimix Studio is a desktop app</h1>
    <p class="muted">
      It works with files on your computer, which a browser tab cannot do. Start it with
      <code class="mono">npm run tauri dev</code>, or install a release.
    </p>
  </main>
{:else if studio.snapshot}
  <div class="app">
    <TopBar />
    {#if studio.isOpen}
      <div class="workspace">
        <PartList />
        <div class="center">
          <Stage />
          <Transport />
          <Filmstrip />
        </div>
        <Inspector />
      </div>
    {:else}
      <Welcome />
    {/if}
  </div>
{/if}

<Tour />

{#if studio.dialog?.type === 'import'}
  {#key studio.dialog.source}<ImportDialog source={studio.dialog.source} />{/key}
{:else if studio.dialog?.type === 'export'}
  <ExportDialog />
{:else if studio.dialog?.type === 'help'}
  <HelpDialog page={studio.dialog.page} />
{:else if studio.dialog?.type === 'unsaved'}
  <UnsavedDialog answer={studio.dialog.answer} />
{/if}

{#if dropping}
  <div class="veil drop">
    <p>
      {studio.canAddToPart(dropping)
        ? `Drop to add ${count(dropping.length, 'frame')} to ${studio.part?.path}`
        : 'Drop to import'}
    </p>
  </div>
{/if}

{#if studio.busy && !studio.dialog}
  <div class="veil" role="status">
    <div class="ring"></div>
    <p>{studio.busy}…</p>
  </div>
{/if}

<Toasts />

<style>
  .app {
    display: grid;
    grid-template-rows: auto minmax(0, 1fr);
    height: 100%;
  }

  .workspace {
    display: grid;
    grid-template-columns: 250px minmax(0, 1fr) 310px;
    min-height: 0;
  }

  .center {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr) auto auto;
    min-width: 0;
    min-height: 0;
  }

  @media (max-width: 1200px) {
    .workspace {
      grid-template-columns: 220px minmax(0, 1fr) 280px;
    }
  }

  .browser {
    display: grid;
    place-content: center;
    justify-items: center;
    gap: 12px;
    height: 100%;
    padding: 24px;
    text-align: center;
  }

  .browser h1 {
    font-size: 22px;
    font-weight: 600;
  }

  .browser p {
    max-width: 48ch;
  }

  .veil {
    position: fixed;
    z-index: 70;
    inset: 0;
    display: grid;
    place-content: center;
    justify-items: center;
    gap: 18px;
    background: rgb(5 5 7 / 72%);
    font-size: 15px;
  }

  .drop {
    inset: 12px;
    border: 2px dashed var(--accent);
    border-radius: 16px;
    font-size: 20px;
    font-weight: 500;
    pointer-events: none;
  }

  .ring {
    width: 56px;
    height: 56px;
    border-radius: 50%;
    padding: 5px;
    background: conic-gradient(transparent 12%, #ff1f36, #d62fc0, #7a55f5, #a9c8f5);
    mask:
      linear-gradient(#000 0 0) content-box exclude,
      linear-gradient(#000 0 0);
    animation: spin 1s linear infinite;
  }
</style>
