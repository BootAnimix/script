<script lang="ts">
  import { fromHex, MODES, seconds, toHex } from '../lib/format';
  import { studio } from '../lib/studio.svelte';
  import type { ClockCoord, PlaybackMode } from '../lib/types';
  import NumberField from './NumberField.svelte';
  import TextField from './TextField.svelte';

  const part = $derived(studio.part);
  const fps = $derived(studio.manifest?.descriptor.fps ?? 30);
  const id = $props.id();

  function setMode(mode: PlaybackMode['mode']) {
    if (part?.mode.mode === mode) return;
    const next: PlaybackMode =
      mode === 'fade_out' ? { mode, fade_frames: Math.max(1, Math.round(fps / 2)) } : { mode };
    void studio.editPart('Change boot behaviour', (p) => (p.mode = next));
  }

  const coord = (c: ClockCoord | null) =>
    c === null || c === 'center' ? 'centre' : c === 'neg_zero' ? '-0' : String(c.offset);
</script>

{#if !part}
  <p class="muted">Select a part on the left to change how it plays.</p>
{:else if part.mode.mode === 'system_fallback'}
  <p>
    Android plays the animation that came with the device here. There is nothing to set up, and it
    is left out of the preview.
  </p>
{:else}
  <TextField label="Name" value={part.path} onchange={(name) => studio.renamePart(name)} />

  <fieldset>
    <legend>When the phone is ready</legend>
    {#each MODES as { mode, letter, title, detail } (mode)}
      <label class="mode" class:checked={part.mode.mode === mode}>
        <input
          type="radio"
          name="{id}-mode"
          value={mode}
          checked={part.mode.mode === mode}
          onchange={() => setMode(mode)}
        />
        <span>
          <strong>{title}</strong>
          <span class="muted">{detail}</span>
        </span>
        <span class="mono muted" title="Letter used in desc.txt">{letter}</span>
      </label>
    {/each}
  </fieldset>

  {#if part.mode.mode === 'fade_out'}
    <NumberField
      label="Fade length"
      value={part.mode.fade_frames}
      min={0}
      max={10000}
      unit="frames"
      hint={part.mode.fade_frames
        ? seconds(part.mode.fade_frames / fps)
        : 'Without a length, the part stops at once.'}
      onchange={(fade_frames) =>
        studio.editPart('Change fade length', (p) => {
          p.mode = { mode: 'fade_out', fade_frames: fade_frames ?? 0 };
        })}
    />
  {/if}

  <div class="field">
    <label for="{id}-repeat">Repeat</label>
    <select
      id="{id}-repeat"
      value={part.repeat.kind}
      onchange={(event) => {
        const infinite = event.currentTarget.value === 'infinite';
        void studio.editPart('Change repeat', (p) => {
          p.repeat = infinite ? { kind: 'infinite' } : { kind: 'finite', count: 1 };
        });
      }}
    >
      <option value="finite">A number of times</option>
      <option value="infinite">Until boot finishes</option>
    </select>
  </div>

  <div class="row">
    {#if part.repeat.kind === 'finite'}
      <NumberField
        label="Times"
        value={part.repeat.count}
        min={1}
        max={100000}
        onchange={(count) =>
          studio.editPart('Change repeat', (p) => {
            p.repeat = { kind: 'finite', count: count ?? 1 };
          })}
      />
    {/if}
    <NumberField
      label="Hold last frame"
      value={part.pause_frames}
      min={0}
      max={100000}
      unit="frames"
      hint={part.pause_frames ? `${seconds(part.pause_frames / fps)} after each time` : undefined}
      onchange={(pause) => studio.editPart('Change hold', (p) => (p.pause_frames = pause ?? 0))}
    />
  </div>

  <div class="field">
    <label for="{id}-background">Background</label>
    <div class="inline">
      <input
        id="{id}-background"
        type="color"
        value={toHex(part.background_color ?? { r: 0, g: 0, b: 0 })}
        onchange={(event) => {
          const color = fromHex(event.currentTarget.value);
          void studio.editPart('Change background', (p) => (p.background_color = color));
        }}
      />
      <span class:mono={part.background_color}>{part.background_color ? toHex(part.background_color) : 'Black'}</span>
      {#if part.background_color}
        <button
          class="btn quiet small"
          onclick={() =>
            studio.editPart('Reset background', (p) => (p.background_color = null))}>Reset</button
        >
      {/if}
    </div>
    <p class="hint">Shows through transparent frames and while fading.</p>
  </div>

  <div class="field">
    <span class="label">Boot sound</span>
    <div class="inline">
      {#if studio.assets?.audio_relative_path}
        <span class="truncate grow" title={studio.assets.audio_relative_path}
          >{studio.assets.audio_relative_path}</span
        >
        <button class="btn quiet small" onclick={studio.removeSound}>Remove</button>
      {:else}
        <button class="btn small" onclick={() => studio.addSound()}>Choose a WAV file…</button>
      {/if}
    </div>
    <p class="hint">Starts with the part. Many phones never play it.</p>
  </div>

  {#if part.clock}
    <div class="field">
      <span class="label">Clock</span>
      <div class="inline">
        <span class="grow">Drawn at {coord(part.clock.x)}, {coord(part.clock.y)}</span>
        <button
          class="btn quiet small"
          onclick={() => studio.editPart('Remove clock', (p) => (p.clock = null))}>Remove</button
        >
      </div>
      <p class="hint">Mostly used on watches. The preview does not draw it.</p>
    </div>
  {/if}
{/if}

<style>
  fieldset {
    display: grid;
    gap: 6px;
    min-width: 0;
    margin: 0;
    padding: 0;
    border: 0;
  }

  legend {
    padding: 0 0 6px;
    color: var(--text-soft);
    font-size: 12px;
  }

  .mode {
    display: grid;
    grid-template-columns: auto 1fr auto;
    gap: 10px;
    padding: 9px 11px;
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }

  .mode:hover {
    border-color: var(--line-strong);
  }

  .mode.checked {
    border-color: var(--accent);
    background: var(--accent-soft);
  }

  .mode input {
    margin: 2px 0 0;
    accent-color: var(--accent);
  }

  .mode strong {
    display: block;
    font-weight: 500;
  }

  .mode .muted {
    font-size: 12px;
  }

  .inline {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .grow {
    flex: 1;
  }
</style>
