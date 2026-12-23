<script lang="ts">
  import { save as saveDialog } from '@tauri-apps/plugin-dialog';
  import CheckmarkFilled from 'carbon-icons-svelte/lib/CheckmarkFilled.svelte';
  import { onMount } from 'svelte';
  import { bridge } from '../lib/bridge';
  import { bytes, count, errorText, fromHex, seconds } from '../lib/format';
  import { studio } from '../lib/studio.svelte';
  import type {
    ExportKind,
    ExportResult,
    ProjectManifest,
    ResizeMode,
    SamsungPlan,
  } from '../lib/types';
  import Dialog from './Dialog.svelte';
  import NumberField from './NumberField.svelte';
  import SamsungOptions from './SamsungOptions.svelte';
  import TextField from './TextField.svelte';

  const KINDS: { kind: ExportKind; title: string; detail: string }[] = [
    {
      kind: 'magisk',
      title: 'Magisk module',
      detail: 'For most phones. Easy to install, and easy to remove again.',
    },
    {
      kind: 'samsung',
      title: 'Samsung module',
      detail: 'For Samsung phones, which ignore bootanimation.zip.',
    },
    {
      kind: 'bootanimation',
      title: 'bootanimation.zip',
      detail: 'The plain file, for ROM builds or manual installs.',
    },
    { kind: 'video', title: 'Video', detail: 'An MP4 to share or show around. Needs FFmpeg.' },
  ];

  const LOCATIONS = [
    ['system/media/bootanimation.zip', 'Most custom ROMs (system/media)'],
    ['system/product/media/bootanimation.zip', 'Pixel and many newer phones (system/product/media)'],
  ] as const;

  let kind = $state<ExportKind>('magisk');
  let chosen = $state<Partial<Record<ExportKind, string>>>({});
  let suggested = $state('');
  let working = $state(false);
  let error = $state<string | null>(null);
  let result = $state.raw<ExportResult | null>(null);

  // Edited here as a draft and stored as a single undoable step on export.
  const initial = structuredClone(studio.manifest!);
  let magisk = $state(structuredClone(initial.magisk));
  let samsung = $state(structuredClone(initial.samsung));
  let transforms = $state(structuredClone(initial.transforms));

  const output = $derived(chosen[kind] ?? suggested);
  const blocked = $derived(kind !== 'video' && studio.blockers.length > 0);
  const isModule = $derived(kind === 'magisk' || kind === 'samsung');

  const filledParts = initial.parts
    .filter((p) => p.frames.length && initial.descriptor.parts.some((d) => d.path === p.name))
    .map((p) => p.name);
  let plan = $state.raw<SamsungPlan | null>(null);
  $effect(() => {
    if (kind !== 'samsung') return;
    let stale = false;
    bridge.planSamsung($state.snapshot(samsung), $state.snapshot(transforms)).then(
      (next) => {
        if (stale) return;
        plan = next;
        error = null;
      },
      (err) => {
        if (stale) return;
        plan = null;
        error = errorText(err);
      },
    );
    return () => (stale = true);
  });

  const suggest = async (target: ExportKind) => {
    suggested = await bridge.suggestOutput(target);
  };
  onMount(() => void suggest(kind));

  function pick(next: ExportKind) {
    kind = next;
    error = null;
    void suggest(next);
  }

  async function changeOutput() {
    const path = await saveDialog({
      defaultPath: output,
      filters: [
        kind === 'video'
          ? { name: 'MP4 video', extensions: ['mp4'] }
          : { name: 'ZIP archive', extensions: ['zip'] },
      ],
    });
    if (path) chosen[kind] = path;
  }

  const size = $derived(transforms.resize);
  function setResize(value: string) {
    const { width, height } = studio.manifest!.descriptor;
    transforms.resize = value ? (size ?? [width, height, 'contain']) : null;
    if (transforms.resize && value) transforms.resize[2] = value as ResizeMode;
  }

  async function run() {
    working = true;
    error = null;
    try {
      const draft: Pick<ProjectManifest, 'magisk' | 'samsung' | 'transforms'> = {
        magisk: $state.snapshot(magisk),
        samsung: $state.snapshot(samsung),
        transforms: $state.snapshot(transforms),
      };
      if (!(await studio.edit('Change export settings', (m) => Object.assign(m, draft)))) {
        throw new Error('The export settings could not be applied.');
      }
      await suggest(kind);
      result = await bridge.export(kind, output);
    } catch (err) {
      error = errorText(err);
    } finally {
      working = false;
    }
  }

  const summary = $derived.by(() => {
    if (!result) return null;
    if (result.kind === 'video') {
      return { path: result.output_path, text: `${seconds(result.seconds)} of video` };
    }
    if (result.kind === 'samsung') {
      const { module_zip_path: path, module_zip_size_bytes: zip, plan: made } = result.report;
      const frames = made.clips.reduce((sum, clip) => sum + clip.frame_count, 0);
      return {
        path,
        text: `${count(frames, 'frame')} at ${made.width} × ${made.height}, ${bytes(zip)}`,
      };
    }
    const build = result.kind === 'magisk' ? result.report.inner_build_report : result.report;
    const path = result.kind === 'magisk' ? result.report.module_zip_path : build.output_path;
    const zip = result.kind === 'magisk' ? result.report.module_zip_size_bytes : build.output_size_bytes;
    const saved = build.original_image_bytes - build.final_image_bytes;
    return {
      path,
      text:
        `${count(build.frame_count, 'frame')} at ${build.width} × ${build.height}, ${bytes(zip)}` +
        (saved > 1024 ? ` (images are ${bytes(saved)} smaller)` : ''),
    };
  });

  function close() {
    if (!working) studio.dialog = null;
  }
</script>

<Dialog title={result ? 'Export finished' : 'Export'} width={600} onclose={close}>
  {#if result && summary}
    <div class="done">
      <span class="ok"><CheckmarkFilled size={32} /></span>
      <div>
        <p class="path selectable">{summary.path}</p>
        <p class="muted">{summary.text}</p>
      </div>
    </div>
    {#if result.kind === 'magisk' || result.kind === 'samsung'}
      <section>
        <h2>Next steps</h2>
        <ol>
          {#each result.report.install_instructions as step, i (i)}<li>{step}</li>{/each}
        </ol>
      </section>
    {:else if result.kind === 'bootanimation'}
      <p class="muted">
        Every check passed, and all entries are stored uncompressed as Android requires. To try it on
        a rooted phone, a Magisk module is the safer route because it can be switched off.
      </p>
    {/if}
  {:else}
    <div class="kinds" role="radiogroup" aria-label="What to export">
      {#each KINDS as option (option.kind)}
        <label class:checked={kind === option.kind}>
          <input
            type="radio"
            name="export-kind"
            class="sr-only"
            checked={kind === option.kind}
            onchange={() => pick(option.kind)}
          />
          <strong>{option.title}</strong>
          <span class="muted">{option.detail}</span>
        </label>
      {/each}
    </div>

    {#if blocked}
      <div class="blocked" role="alert">
        <p>{count(studio.blockers.length, 'problem')} must be fixed first: {studio.blockers[0].message}</p>
        <button
          class="btn small"
          onclick={() => {
            studio.tab = 'checks';
            studio.dialog = null;
          }}>Show checks</button
        >
      </div>
    {/if}

    {#if kind === 'samsung' && !blocked}
      <SamsungOptions bind:settings={samsung} {plan} parts={filledParts} />
    {/if}

    {#if isModule}
      <div class="row">
        <TextField label="Module name" value={magisk.module_name} onchange={(v) => (magisk.module_name = v)} />
        <TextField label="Author" value={magisk.author} onchange={(v) => (magisk.author = v)} />
      </div>
    {/if}
    {#if kind === 'magisk'}
      <div class="field">
        <label for="export-target">Where the phone looks for it</label>
        <select id="export-target" bind:value={magisk.target_path}>
          {#each LOCATIONS as [path, label] (path)}<option value={path}>{label}</option>{/each}
          {#if !LOCATIONS.some(([path]) => path === initial.magisk.target_path)}
            <option value={initial.magisk.target_path}>{initial.magisk.target_path}</option>
          {/if}
        </select>
        <p class="hint">If the old animation still shows, export again with the other location.</p>
      </div>
    {/if}
    {#if isModule}
      <details>
        <summary>Module details</summary>
        <div class="details">
          <TextField
            label="Module ID"
            value={magisk.module_id}
            hint="Starts with a letter. Letters, digits, '.', '_' and '-'. Keep it the same to update an installed module."
            onchange={(v) => (magisk.module_id = v)}
          />
          <div class="row">
            <TextField label="Version" value={magisk.version} onchange={(v) => (magisk.version = v)} />
            <NumberField
              label="Version code"
              value={magisk.version_code}
              min={1}
              max={2147483647}
              onchange={(v) => (magisk.version_code = v ?? 1)}
            />
          </div>
          <TextField
            label="Description"
            value={magisk.description}
            onchange={(v) => (magisk.description = v)}
          />
        </div>
      </details>
    {/if}

    {#if kind !== 'video'}
      <details>
        <summary>Size and quality</summary>
        <div class="details">
          {#if kind === 'samsung'}
            <label class="switch">
              Smooth gradients
              <span class="hint"
                >Samsung’s format has fewer colours. A fine pattern hides the steps, but makes the
                file larger.</span
              >
              <input type="checkbox" role="switch" bind:checked={samsung.smooth_gradients} />
            </label>
          {:else}
            <label class="switch">
              Make PNG files smaller
              <span class="hint">No quality loss. Takes a little longer.</span>
              <input type="checkbox" role="switch" bind:checked={transforms.lossless_optimize_png} />
            </label>
            <label class="switch">
              Crop empty borders
              <span class="hint"
                >Writes trim.txt, which saves graphics memory. The result looks the same.</span
              >
              <input type="checkbox" role="switch" bind:checked={transforms.generate_trim_txt} />
            </label>
          {/if}
          <div class="field">
            <label for="export-resize">Scale frames</label>
            <select
              id="export-resize"
              value={size?.[2] ?? ''}
              onchange={(event) => setResize(event.currentTarget.value)}
            >
              <option value="">Keep the original size</option>
              <option value="contain">Fit inside a size</option>
              <option value="crop">Fill a size and crop the rest</option>
              <option value="stretch">Stretch to a size</option>
            </select>
          </div>
          {#if size}
            <div class="row">
              <NumberField
                label="Width"
                value={size[0]}
                min={1}
                max={16384}
                unit="px"
                onchange={(v) => (size[0] = v ?? 1)}
              />
              <NumberField
                label="Height"
                value={size[1]}
                min={1}
                max={16384}
                unit="px"
                onchange={(v) => (size[1] = v ?? 1)}
              />
            </div>
          {/if}
          {#if kind !== 'samsung'}
            <div class="row">
              <div class="field">
                <label for="export-format">Image format</label>
                <select
                  id="export-format"
                  value={transforms.convert_format ?? ''}
                  onchange={(event) => {
                    const value = event.currentTarget.value;
                    transforms.convert_format = value === 'png' || value === 'jpeg' ? value : null;
                  }}
                >
                  <option value="">Keep as they are</option>
                  <option value="png">PNG, lossless</option>
                  <option value="jpeg">JPEG, smaller</option>
                </select>
              </div>
              <NumberField
                label="Change speed"
                value={transforms.target_fps}
                min={1}
                max={240}
                unit="fps"
                placeholder={String(studio.manifest?.descriptor.fps ?? '')}
                onchange={(v) => (transforms.target_fps = v)}
              />
            </div>
            <label class="switch">
              Replace transparency with black
              <span class="hint">For the rare phone that shows transparent frames wrongly.</span>
              <input
                type="checkbox"
                role="switch"
                checked={transforms.flatten_alpha_to !== null}
                onchange={(event) => {
                  transforms.flatten_alpha_to = event.currentTarget.checked ? fromHex('#000000') : null;
                }}
              />
            </label>
          {/if}
        </div>
      </details>
    {/if}

    <div class="field">
      <span class="label">Save to</span>
      <div class="destination">
        <span class="truncate selectable" title={output}>{output}</span>
        <button class="btn small" onclick={changeOutput}>Change…</button>
      </div>
    </div>
    {#if error}<p class="problem selectable" role="alert">{error}</p>{/if}
  {/if}

  {#snippet footer()}
    {#if result && summary}
      <button class="btn quiet" onclick={() => (result = null)}>Export again</button>
      <button class="btn" onclick={() => studio.reveal(summary.path)}>Show in folder</button>
      <button class="btn primary" onclick={close}>Done</button>
    {:else}
      <button class="btn quiet" disabled={working} onclick={close}>Cancel</button>
      <button
        class="btn primary"
        disabled={working || blocked || !output || (kind === 'samsung' && !plan)}
        onclick={run}
      >
        {#if working}<span class="spinner"></span>Exporting{:else}Export{/if}
      </button>
    {/if}
  {/snippet}
</Dialog>

<style>
  .kinds {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 10px;
  }

  .kinds label {
    display: grid;
    gap: 4px;
    align-content: start;
    padding: 13px 14px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }

  .kinds label:hover {
    border-color: var(--line-strong);
  }

  .kinds label.checked {
    border-color: var(--accent);
    background: var(--accent-soft);
  }

  .kinds label:focus-within {
    outline: 2px solid var(--accent);
    outline-offset: 2px;
  }

  .kinds strong {
    font-weight: 500;
  }

  .kinds .muted {
    font-size: 12px;
  }

  .blocked {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    color: var(--error);
  }

  .blocked .btn {
    color: var(--text);
  }

  summary {
    color: var(--text-soft);
    font-weight: 500;
  }

  summary:hover {
    color: var(--text);
  }

  .details {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 16px;
    padding: 14px 0 4px 16px;
  }

  .destination {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .destination .truncate {
    direction: rtl;
    text-align: left;
  }

  .problem {
    color: var(--error);
    overflow-wrap: anywhere;
  }

  .done {
    display: flex;
    gap: 16px;
    align-items: center;
  }

  .ok {
    display: flex;
    color: var(--success);
  }

  .path {
    overflow-wrap: anywhere;
    font-weight: 500;
  }

  ol {
    display: grid;
    gap: 6px;
    margin-top: 8px;
    padding-left: 18px;
    list-style: decimal;
    color: var(--text-soft);
  }
</style>
