<script lang="ts">
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import Folder from 'carbon-icons-svelte/lib/Folder.svelte';
  import Video from 'carbon-icons-svelte/lib/Video.svelte';
  import Zip from 'carbon-icons-svelte/lib/Zip.svelte';
  import { bridge } from '../lib/bridge';
  import { baseName, errorText } from '../lib/format';
  import { studio, type ImportSource } from '../lib/studio.svelte';
  import Dialog from './Dialog.svelte';
  import NumberField from './NumberField.svelte';

  let { source }: { source: ImportSource | null } = $props();

  const CHOICES = [
    { kind: 'folder', icon: Folder, label: 'Folder of images' },
    { kind: 'video', icon: Video, label: 'Video or GIF' },
    { kind: 'archive', icon: Zip, label: 'Boot animation or module' },
  ] as const;

  // The dialog is recreated for every source, so these only need a first value.
  // svelte-ignore state_referenced_locally
  let name = $state(source?.suggested_name ?? '');
  // svelte-ignore state_referenced_locally
  let parent = $state(source?.suggested_parent ?? '');
  // svelte-ignore state_referenced_locally
  let fps = $state<number | null>(source?.source === 'samsung' ? 12 : 30);
  let size = $state('source');
  let from = $state<number | null>(null);
  let to = $state<number | null>(null);
  let replace = $state(false);
  let error = $state<string | null>(null);

  let destination = $state('');
  let occupied = $state(false);
  $effect(() => {
    const folder = name.trim();
    if (!parent || !folder) {
      destination = '';
      return;
    }
    let stale = false;
    void (async () => {
      const path = await bridge.joinPath(parent, folder);
      const holds = await bridge.holdsProject(path);
      if (stale) return;
      destination = path;
      occupied = holds;
      replace = false;
    })();
    return () => (stale = true);
  });

  const ffmpeg = $derived(source?.source === 'video' ? bridge.ffmpeg() : null);
  const nameProblem = $derived(
    /[<>:"/\\|?*]/.test(name) ? 'A folder name cannot contain < > : " / \\ | ? *' : null,
  );
  const rangeProblem = $derived(
    to !== null && to <= (from ?? 0) ? 'The end must come after the start.' : null,
  );
  const ready = $derived(
    destination !== '' && !nameProblem && !rangeProblem && (!occupied || replace),
  );

  async function chooseParent() {
    const picked = await openDialog({
      directory: true,
      defaultPath: parent || undefined,
      title: 'Where should the project go?',
    });
    if (picked) parent = picked;
  }

  async function submit(event: SubmitEvent) {
    event.preventDefault();
    if (!source || !ready || working) return;
    error = null;
    const video = source.source === 'video';
    const [width, height] = size.split('x').map(Number);
    try {
      await studio.import(source.path, destination, {
        fps: source.source === 'archive' ? null : fps,
        dimensions: video && height ? [width, height] : null,
        start_seconds: video ? from : null,
        end_seconds: video ? to : null,
        existing: occupied && replace ? 'replace' : 'refuse',
      });
    } catch (err) {
      error = errorText(err);
    }
  }

  const working = $derived(studio.busy !== null);
  const close = () => {
    if (!working) studio.dialog = null;
  };
</script>

<Dialog title={source ? `Import ${baseName(source.path)}` : 'Import'} onclose={close}>
  {#if !source}
    <p class="muted">What would you like to start from?</p>
    <div class="choices">
      {#each CHOICES as { kind, icon: Icon, label } (kind)}
        <button class="choice" onclick={() => studio.pickSource(kind)}><Icon size={24} />{label}</button>
      {/each}
    </div>
  {:else}
    <form id="import" onsubmit={submit}>
      {#if source.source === 'video'}
        {#await ffmpeg then info}
          {#if info && !info.available}
            <p class="problem">
              Videos need FFmpeg, which is not installed. Get it from ffmpeg.org, make sure it is on
              your PATH, and restart the studio.
            </p>
          {/if}
        {/await}
        <div class="row">
          <NumberField
            label="Start at"
            value={from}
            integer={false}
            unit="s"
            placeholder="0"
            onchange={(value) => (from = value)}
          />
          <NumberField
            label="End at"
            value={to}
            integer={false}
            unit="s"
            placeholder="End"
            onchange={(value) => (to = value)}
          />
        </div>
        {#if rangeProblem}<p class="problem">{rangeProblem}</p>{/if}
        <div class="field">
          <label for="import-size">Size</label>
          <select id="import-size" bind:value={size}>
            <option value="source">Same as the video</option>
            <option value="1080x2400">1080 × 2400</option>
            <option value="1080x1920">1080 × 1920</option>
            <option value="1440x3200">1440 × 3200</option>
            <option value="720x1280">720 × 1280</option>
          </select>
          <p class="hint">Videos with another shape get black bars, never stretched.</p>
        </div>
      {/if}
      {#if source.source !== 'archive'}
        <NumberField
          label="Speed"
          value={fps}
          min={1}
          max={240}
          unit="frames per second"
          hint={source.source === 'samsung'
            ? 'The file does not say. Most Samsung phones play 12.'
            : undefined}
          onchange={(value) => (fps = value)}
        />
      {/if}

      <div class="field">
        <label for="import-name">Project name</label>
        <input id="import-name" type="text" bind:value={name} spellcheck="false" autocomplete="off" />
        {#if nameProblem}<p class="problem">{nameProblem}</p>{/if}
      </div>
      <div class="field">
        <span class="label">Location</span>
        <div class="location">
          <span class="truncate selectable" title={parent}>{parent || 'Not chosen yet'}</span>
          <button type="button" class="btn small" onclick={chooseParent}>Change…</button>
        </div>
        <p class="hint">Frames are copied here. The original stays untouched.</p>
      </div>
      {#if occupied}
        <label class="replace">
          <input type="checkbox" bind:checked={replace} />
          There is already a project here. Replace it and its frames.
        </label>
      {/if}
      {#if error}<p class="problem selectable" role="alert">{error}</p>{/if}
    </form>
  {/if}

  {#snippet footer()}
    <button class="btn quiet" disabled={working} onclick={close}>Cancel</button>
    {#if source}
      <button class="btn primary" type="submit" form="import" disabled={!ready || working}>
        {#if working}<span class="spinner"></span>Importing{:else}Import{/if}
      </button>
    {/if}
  {/snippet}
</Dialog>

<style>
  form {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 16px;
  }

  .choices {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 10px;
  }

  .choice {
    display: grid;
    justify-items: center;
    align-content: center;
    gap: 12px;
    padding: 24px 10px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--raised);
    text-align: center;
  }

  .choice:hover {
    border-color: var(--line-strong);
    background: var(--hover);
  }

  .location {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .replace {
    display: flex;
    gap: 9px;
    align-items: center;
    color: var(--warning);
  }

  .problem {
    color: var(--error);
    overflow-wrap: anywhere;
  }
</style>
