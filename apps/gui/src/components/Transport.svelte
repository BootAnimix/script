<script lang="ts">
  import ChevronLeft from 'carbon-icons-svelte/lib/ChevronLeft.svelte';
  import ChevronRight from 'carbon-icons-svelte/lib/ChevronRight.svelte';
  import FlagFilled from 'carbon-icons-svelte/lib/FlagFilled.svelte';
  import PauseFilled from 'carbon-icons-svelte/lib/PauseFilled.svelte';
  import PlayFilledAlt from 'carbon-icons-svelte/lib/PlayFilledAlt.svelte';
  import Repeat from 'carbon-icons-svelte/lib/Repeat.svelte';
  import { trackDrag } from '../lib/drag';
  import { partColor, seconds } from '../lib/format';
  import { player } from '../lib/player.svelte';
  import { studio } from '../lib/studio.svelte';

  interface Segment {
    part: number;
    name: string;
    start: number;
    length: number;
    /** Where the part starts over. */
    repeats: number[];
  }

  const schedule = $derived(studio.schedule);
  const total = $derived(player.length);
  const segments = $derived.by(() => {
    const out: Segment[] = [];
    let iteration = 0;
    schedule?.frames.forEach((f, tick) => {
      let last = out.at(-1);
      if (last?.part !== f.part_index) {
        last = { part: f.part_index, name: f.part_name, start: tick, length: 0, repeats: [] };
        out.push(last);
      } else if (f.loop_iteration !== iteration) last.repeats.push(tick);
      iteration = f.loop_iteration;
      last.length += 1;
    });
    return out;
  });

  let track = $state<HTMLElement>();
  let draggedExit = $state<number | null>(null);
  const exit = $derived(draggedExit ?? schedule?.boot_exit_tick ?? null);
  const percent = (tick: number) => `${(100 * tick) / Math.max(1, total)}%`;
  const now = $derived(total ? player.tick / player.fps : 0);
  const frame = $derived(schedule?.frames[player.tick]);

  function tickAt(clientX: number): number {
    const { left, width } = track!.getBoundingClientRect();
    return Math.round(((clientX - left) / width) * total);
  }

  function scrub(event: PointerEvent) {
    if (!total || event.button !== 0) return;
    const resume = player.playing;
    const to = (clientX: number) => {
      player.seek(Math.floor(tickAt(clientX)));
      const part = schedule?.frames[player.tick]?.part_index;
      if (part !== undefined && !studio.solo) studio.selectPart(part);
    };
    player.pause();
    to(event.clientX);
    trackDrag(event, {
      threshold: 0,
      onmove: (e) => to(e.clientX),
      onend: () => resume && player.play(),
    });
  }

  function moveExit(event: PointerEvent) {
    event.stopPropagation();
    trackDrag(event, {
      threshold: 2,
      onmove: (e) => (draggedExit = Math.max(0, Math.min(total, tickAt(e.clientX)))),
      onend: async (dropped) => {
        if (dropped && draggedExit !== null) await studio.finishBootAt(draggedExit);
        draggedExit = null;
      },
    });
  }

  function exitKeys(event: KeyboardEvent) {
    const by = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
    if (!by || exit === null) return;
    event.preventDefault();
    event.stopPropagation();
    void studio.finishBootAt(Math.max(0, Math.min(total, exit + by * (event.shiftKey ? 10 : 1))));
  }

  const note = $derived.by(() => {
    if (studio.solo) return 'Showing only the selected part.';
    if (studio.bootExitTick !== null) return 'Boot finishes where you placed the flag.';
    if (schedule?.is_infinite)
      return 'Loops are shown twice here. On a phone they repeat until boot finishes.';
    return null;
  });
</script>

<section class="transport" aria-label="Playback">
  <div class="controls">
    <button
      class="btn quiet icon"
      aria-label="Previous frame"
      title="Previous frame (←)"
      disabled={!total}
      onclick={() => player.step(-1)}><ChevronLeft size={20} /></button
    >
    <button
      class="btn primary icon play"
      aria-label={player.playing ? 'Pause' : 'Play'}
      title="{player.playing ? 'Pause' : 'Play'} (Space)"
      disabled={!total}
      onclick={player.toggle}
    >
      {#if player.playing}<PauseFilled size={20} />{:else}<PlayFilledAlt size={20} />{/if}
    </button>
    <button
      class="btn quiet icon"
      aria-label="Next frame"
      title="Next frame (→)"
      disabled={!total}
      onclick={() => player.step(1)}><ChevronRight size={20} /></button
    >
    <span class="time num">
      {now.toFixed(2)} <span class="muted">/ {seconds(total / player.fps)}</span>
    </span>

    <div class="spacer"></div>

    <div data-tour="finish" class="finish">
      {#if studio.bootExitTick !== null && !studio.solo}
        <button class="btn quiet small" onclick={() => studio.finishBootAt(null)}>Reset flag</button>
      {/if}
      <button
        class="btn small"
        title="Pretend the phone is ready at this moment (B)"
        disabled={!total || studio.solo}
        onclick={() => studio.finishBootAt(player.tick)}
        ><FlagFilled size={16} />Finish boot now</button
      >
    </div>
    <button
      class="btn quiet small"
      aria-pressed={studio.solo}
      title="Play only the selected part"
      disabled={!studio.part}
      onclick={() => studio.setSolo(!studio.solo)}>Selected part only</button
    >
    <button
      class="btn quiet small icon"
      aria-pressed={player.loop}
      aria-label="Repeat the preview"
      title="Repeat the preview"
      onclick={() => (player.loop = !player.loop)}><Repeat size={16} /></button
    >
    <select
      aria-label="Playback speed"
      title="Preview speed. The exported animation is not affected."
      value={String(player.speed)}
      onchange={(event) => player.setSpeed(Number(event.currentTarget.value))}
    >
      <option value="0.25">¼ speed</option>
      <option value="0.5">½ speed</option>
      <option value="1">Full speed</option>
      <option value="2">2× speed</option>
    </select>
  </div>

  <div class="timeline" data-tour="timeline">
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="lane" onpointerdown={scrub}>
      <div
        class="track"
        bind:this={track}
        role="slider"
        tabindex="0"
        aria-label="Timeline"
        aria-valuemin={0}
        aria-valuemax={Math.max(0, total - 1)}
        aria-valuenow={player.tick}
        aria-valuetext={frame
          ? `${now.toFixed(2)} seconds, ${frame.part_name}, frame ${frame.frame_index_in_part + 1}`
          : 'Empty'}
      >
        {#each segments as segment (segment.start)}
          <div
            class="segment"
            class:current={segment.part === studio.partIndex}
            style:left={percent(segment.start)}
            style:width={percent(segment.length)}
            style:--part={partColor(segment.part)}
          >
            <span class="truncate">{segment.name}</span>
            {#each segment.repeats as tick (tick)}
              <i style:left="{(100 * (tick - segment.start)) / segment.length}%"></i>
            {/each}
          </div>
        {/each}
        {#if total}<div class="playhead" style:left={percent(player.tick + 0.5)}></div>{/if}
      </div>
      {#if exit !== null && total}
        <button
          class="flag"
          class:left={exit > total * 0.75}
          style:left={percent(exit)}
          aria-label="Boot finishes at {seconds(exit / player.fps)}. Arrow keys move it."
          title="Drag to choose when boot finishes"
          onpointerdown={moveExit}
          onkeydown={exitKeys}
        >
          <FlagFilled size={16} /><span>Boot finishes</span>
        </button>
      {/if}
    </div>
    <p class="muted note">{note ?? ''}</p>
  </div>
</section>

<style>
  .transport {
    container-type: inline-size;
    border-top: 1px solid var(--line);
    background: var(--surface);
  }

  .controls {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 10px 14px 4px;
  }

  .play {
    width: 40px;
    border-radius: 20px;
  }

  .time {
    margin-left: 10px;
    white-space: nowrap;
  }

  .spacer {
    flex: 1;
  }

  @container (max-width: 660px) {
    select,
    .time .muted {
      display: none;
    }
  }

  .finish {
    display: flex;
    gap: 2px;
  }

  select {
    width: auto;
    height: 26px;
    padding: 0 4px;
    border-color: transparent;
    background: none;
    color: var(--text-soft);
  }

  option {
    background: var(--raised);
  }

  .timeline {
    padding: 0 18px;
  }

  .lane {
    position: relative;
    padding: 24px 0 4px;
  }

  .track {
    position: relative;
    height: 30px;
    border-radius: var(--radius-small);
    background: var(--bg);
  }

  .segment {
    position: absolute;
    inset-block: 0;
    display: flex;
    align-items: center;
    padding: 0 8px;
    border-right: 2px solid var(--surface);
    border-radius: var(--radius-small);
    background: color-mix(in srgb, var(--part) 24%, var(--bg));
    color: color-mix(in srgb, var(--part) 55%, white);
    font-size: 12px;
    overflow: hidden;
  }

  .segment.current {
    background: color-mix(in srgb, var(--part) 42%, var(--bg));
  }

  .segment i {
    position: absolute;
    inset-block: 7px;
    width: 1px;
    background: var(--part);
    opacity: 0.8;
  }

  .playhead {
    position: absolute;
    inset-block: -5px;
    width: 2px;
    margin-left: -1px;
    border-radius: 1px;
    background: #fff;
    box-shadow: 0 0 0 1px rgb(0 0 0 / 45%);
    pointer-events: none;
  }

  .flag {
    position: absolute;
    top: 2px;
    display: flex;
    align-items: flex-start;
    gap: 5px;
    height: 18px;
    padding: 0 8px 0 4px;
    color: var(--text-soft);
    font-size: 12px;
    line-height: 16px;
    white-space: nowrap;
    cursor: ew-resize;
    touch-action: none;
  }

  /* Only the label can be grabbed; the line must not get in the way of scrubbing. */
  .flag::before {
    content: '';
    position: absolute;
    left: 0;
    top: 0;
    width: 1px;
    height: 54px;
    background: var(--text-soft);
    pointer-events: none;
  }

  .flag.left {
    flex-direction: row-reverse;
    padding: 0 4px 0 8px;
    transform: translateX(-100%);
  }

  .flag.left::before {
    left: auto;
    right: 0;
  }

  .flag:hover {
    color: var(--text);
  }

  .note {
    min-height: 26px;
    padding-bottom: 8px;
    font-size: 12px;
  }
</style>
