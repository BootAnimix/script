<script lang="ts">
  import { frameStore, PREVIEW_HEIGHT, type PreviewRequest } from '../lib/frames.svelte';
  import { toHex } from '../lib/format';
  import { player } from '../lib/player.svelte';
  import { studio } from '../lib/studio.svelte';
  import type { ScheduledFrame } from '../lib/types';

  /** Frames decoded ahead of the playhead. */
  const LOOKAHEAD = 48;

  let canvas = $state<HTMLCanvasElement>();
  let box = $state({ width: 0, height: 0 });

  const schedule = $derived(studio.schedule);
  const frame = $derived<ScheduledFrame | undefined>(schedule?.frames[player.tick]);
  const size = $derived.by(() => {
    const { width, height } = schedule ?? { width: 9, height: 16 };
    const scale = Math.min((box.width - 48) / width, (box.height - 48) / height);
    return {
      width: Math.max(1, Math.round(width * scale)),
      height: Math.max(1, Math.round(height * scale)),
    };
  });

  $effect(() => {
    if (!schedule?.frames.length) return;
    const { frames, height, fps } = schedule;
    const scale = PREVIEW_HEIGHT / height;
    // When decoding cannot keep up, work on frames that can still arrive in time.
    const late = player.playing && frame && !frameStore.preview(frame.relative_path);
    const lead = late ? Math.ceil((fps * player.speed) / 5) : 0;
    const ahead = new Map<string, PreviewRequest>();
    for (let i = 0; i < LOOKAHEAD && i < frames.length; i += 1) {
      const { relative_path: path, trim } = frames[(player.tick + lead + i) % frames.length];
      const target = scale < 1 ? Math.max(1, Math.round((trim?.height ?? height) * scale)) : null;
      ahead.set(path, { path, height: target });
    }
    frameStore.wantPreviews([...ahead.values()]);
  });

  $effect(() => {
    void frameStore.version;
    const context = canvas?.getContext('2d');
    if (!canvas || !context || !schedule || box.width < 48) return;
    if (!frame) {
      context.clearRect(0, 0, canvas.width, canvas.height);
      return;
    }
    const bitmap = frameStore.preview(frame.relative_path);
    // Keep showing the previous frame while this one decodes.
    if (!bitmap && !frameStore.failed(frame.relative_path)) return;

    const ratio = window.devicePixelRatio || 1;
    const width = Math.round(size.width * ratio);
    const height = Math.round(size.height * ratio);
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    context.globalAlpha = 1;
    context.fillStyle = toHex(frame.background_color);
    context.fillRect(0, 0, width, height);
    if (!bitmap) return;
    // Like Android: trimmed frames go to their rectangle, all others fill the screen.
    const rect = frame.trim ?? { x: 0, y: 0, width: schedule.width, height: schedule.height };
    const sx = width / schedule.width;
    const sy = height / schedule.height;
    context.globalAlpha = Math.max(0, Math.min(1, frame.fade_opacity));
    context.imageSmoothingQuality = 'high';
    context.drawImage(bitmap, rect.x * sx, rect.y * sy, rect.width * sx, rect.height * sy);
  });

  const unreadable = $derived(
    frameStore.version >= 0 && frame && frameStore.failed(frame.relative_path)
      ? frame.relative_path
      : null,
  );
  const portrait = $derived(size.height > size.width * 1.4);
</script>

<section
  class="stage"
  data-tour="stage"
  aria-label="Preview"
  bind:clientWidth={box.width}
  bind:clientHeight={box.height}
>
  <div
    class="device"
    class:portrait
    style:width="{size.width}px"
    style:height="{size.height}px"
    style:visibility={box.width ? 'visible' : 'hidden'}
  >
    <canvas bind:this={canvas}></canvas>
    {#if unreadable}
      <p class="message">This frame could not be read:<br />{unreadable}</p>
    {:else if !frame}
      <div class="message">
        {#if !studio.part}
          <p>Add a part to get started.</p>
          <button class="btn primary" onclick={() => studio.addPart()}>Add part</button>
        {:else if studio.part.mode.mode === 'system_fallback'}
          <p>The phone plays its own animation here.</p>
        {:else}
          <p>Add frames to <strong>{studio.part.path}</strong> to see them here.</p>
          <button class="btn primary" onclick={() => studio.addFrames()}>Add frames…</button>
        {/if}
      </div>
    {/if}
  </div>
</section>

<style>
  .stage {
    display: grid;
    place-items: center;
    min-height: 0;
    min-width: 0;
    overflow: hidden;
  }

  .device {
    position: relative;
    border-radius: 6px;
    background: #000;
    box-shadow:
      0 0 0 1px var(--line-strong),
      0 18px 60px rgb(0 0 0 / 55%);
    overflow: hidden;
  }

  .device.portrait {
    border-radius: 20px;
    box-shadow:
      0 0 0 5px #1b1b1f,
      0 0 0 6px var(--line-strong),
      0 18px 60px rgb(0 0 0 / 55%);
  }

  canvas {
    display: block;
    width: 100%;
    height: 100%;
  }

  .message {
    position: absolute;
    inset: 0;
    display: grid;
    place-content: center;
    justify-items: center;
    gap: 14px;
    padding: 16px;
    color: var(--text-soft);
    text-align: center;
    overflow-wrap: anywhere;
  }
</style>
