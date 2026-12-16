<script lang="ts">
  import { frameStore, THUMB_HEIGHT } from '../lib/frames.svelte';

  let { path }: { path: string | undefined } = $props();
  let canvas = $state<HTMLCanvasElement>();
  let drawn = $state(false);

  $effect(() => {
    const wanted = path;
    drawn = false;
    return () => wanted && frameStore.dropThumb(wanted);
  });

  $effect(() => {
    void frameStore.version;
    if (drawn || !path || !canvas) return;
    const bitmap = frameStore.thumb(path);
    if (!bitmap) {
      frameStore.wantThumb(path);
      return;
    }
    const scale = Math.min(1, THUMB_HEIGHT / bitmap.height);
    canvas.width = Math.max(1, Math.round(bitmap.width * scale));
    canvas.height = Math.max(1, Math.round(bitmap.height * scale));
    canvas.getContext('2d')?.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    frameStore.dropThumb(path);
    drawn = true;
  });

  const broken = $derived(frameStore.version >= 0 && !!path && frameStore.failed(path));
</script>

<div class="thumb" class:broken>
  <canvas bind:this={canvas} class:drawn></canvas>
  {#if broken}<span>Unreadable</span>{/if}
</div>

<style>
  .thumb {
    display: grid;
    grid-template: 100% / 100%;
    place-items: center;
    width: 100%;
    height: 100%;
    overflow: hidden;
    border-radius: 4px;
    background: #000;
  }

  canvas {
    grid-area: 1 / 1;
    width: 100%;
    height: 100%;
    object-fit: contain;
    opacity: 0;
    transition: opacity 120ms;
  }

  .drawn {
    opacity: 1;
  }

  .broken canvas {
    display: none;
  }

  span {
    grid-area: 1 / 1;
    color: var(--error);
    font-size: 10px;
  }
</style>
