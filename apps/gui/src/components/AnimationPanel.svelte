<script lang="ts">
  import { bytes, count, seconds, toHex } from '../lib/format';
  import { studio } from '../lib/studio.svelte';
  import NumberField from './NumberField.svelte';
  import TextField from './TextField.svelte';

  const PRESETS = [
    [720, 1280, 'HD, 16:9'],
    [1080, 1920, 'Full HD, 16:9'],
    [1080, 2340, 'Full HD, 19.5:9'],
    [1080, 2400, 'Full HD, 20:9'],
    [1440, 3120, 'Quad HD, 19.5:9'],
    [1440, 3200, 'Quad HD, 20:9'],
  ] as const;

  const id = $props.id();
  const manifest = $derived(studio.manifest);
  const desc = $derived(manifest?.descriptor);
  const performance = $derived(studio.snapshot?.validation.performance);
  const preset = $derived(
    PRESETS.some(([w, h]) => w === desc?.width && h === desc?.height)
      ? `${desc?.width}x${desc?.height}`
      : '',
  );

  function resize(size: { width?: number; height?: number }) {
    void studio.edit('Change size', (m) => Object.assign(m.descriptor, size));
  }
</script>

{#if manifest && desc && performance}
  <TextField
    label="Project name"
    value={manifest.name}
    onchange={(name) => studio.edit('Rename project', (m) => (m.name = name))}
  />

  <div class="field">
    <label for="{id}-preset">Screen</label>
    <select
      id="{id}-preset"
      value={preset}
      onchange={(event) => {
        const [width, height] = event.currentTarget.value.split('x').map(Number);
        if (height) resize({ width, height });
      }}
    >
      <option value="" disabled>Custom size</option>
      {#each PRESETS as [width, height, name] (height + name)}
        <option value="{width}x{height}">{width} × {height} ({name})</option>
      {/each}
    </select>
  </div>
  <div class="row">
    <NumberField
      label="Width"
      value={desc.width}
      min={1}
      max={16384}
      unit="px"
      onchange={(width) => width && resize({ width })}
    />
    <NumberField
      label="Height"
      value={desc.height}
      min={1}
      max={16384}
      unit="px"
      onchange={(height) => height && resize({ height })}
    />
  </div>
  <NumberField
    label="Speed"
    value={desc.fps}
    min={1}
    max={240}
    unit="frames per second"
    hint="30 suits most phones. Higher rates may drop frames while the phone is busy starting."
    onchange={(fps) => studio.edit(`Set speed to ${fps} fps`, (m) => (m.descriptor.fps = fps ?? 30))}
  />

  <label class="switch">
    Show boot progress
    <span class="hint">Android writes the percentage over the animation.</span>
    <input
      type="checkbox"
      role="switch"
      checked={desc.show_progress}
      onchange={(event) => {
        const on = event.currentTarget.checked;
        void studio.edit(on ? 'Show boot progress' : 'Hide boot progress', (m) => {
          m.descriptor.show_progress = on;
        });
      }}
    />
  </label>

  {#if desc.dynamic_colors}
    {@const colors = desc.dynamic_colors}
    <div class="field">
      <span class="label">Wallpaper colours</span>
      <div class="swatches">
        {#each colors.start_colors as color, i (i)}
          <span style:background={toHex(color)} title={toHex(color)}></span>
        {/each}
        <span class="from truncate">from {colors.part_path}</span>
        <button
          class="btn quiet small"
          onclick={() =>
            studio.edit('Remove wallpaper colours', (m) => (m.descriptor.dynamic_colors = null))}
          >Remove</button
        >
      </div>
      <p class="hint">Android recolours these frames to match the wallpaper.</p>
    </div>
  {/if}

  <dl>
    <div><dt>Frames</dt><dd>{count(performance.total_frames, 'frame')}</dd></div>
    <div><dt>Image data</dt><dd>{bytes(performance.total_image_bytes)}</dd></div>
    <div>
      <dt>Length</dt>
      <dd>
        {performance.has_infinite_loop || performance.finite_duration_seconds === null
          ? 'Until boot finishes'
          : seconds(performance.finite_duration_seconds)}
      </dd>
    </div>
  </dl>
{/if}

<style>
  .swatches {
    display: flex;
    align-items: center;
    gap: 5px;
  }

  .swatches span:not(.from) {
    width: 22px;
    height: 22px;
    border: 1px solid var(--line-strong);
    border-radius: 4px;
  }

  .from {
    flex: 1;
    margin-left: 6px;
  }

  dl {
    display: grid;
    gap: 6px;
    padding-top: 16px;
    border-top: 1px solid var(--line);
  }

  dl div {
    display: flex;
    justify-content: space-between;
  }

  dt {
    color: var(--text-muted);
  }
</style>
