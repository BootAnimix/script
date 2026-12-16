<script lang="ts">
  import Add from 'carbon-icons-svelte/lib/Add.svelte';
  import Copy from 'carbon-icons-svelte/lib/Copy.svelte';
  import OverflowMenuHorizontal from 'carbon-icons-svelte/lib/OverflowMenuHorizontal.svelte';
  import TrashCan from 'carbon-icons-svelte/lib/TrashCan.svelte';
  import { trackDrag } from '../lib/drag';
  import { baseName, count, partColor, seconds } from '../lib/format';
  import { player } from '../lib/player.svelte';
  import { studio } from '../lib/studio.svelte';
  import Menu from './Menu.svelte';
  import Thumb from './Thumb.svelte';

  const THUMB_HEIGHT = 72;

  const frames = $derived(studio.assets?.frames ?? []);
  const fps = $derived(studio.manifest?.descriptor.fps ?? 30);
  const cell = $derived.by(() => {
    const { width, height } = studio.schedule ?? { width: 9, height: 16 };
    return Math.round(Math.max(40, Math.min(128, (THUMB_HEIGHT * width) / height))) + 8;
  });
  const current = $derived(studio.schedule?.frames[player.tick]);
  const playing = $derived(
    current?.part_index === studio.partIndex ? current.frame_index_in_part : -1,
  );

  let strip = $state<HTMLElement>();
  let scrollLeft = $state(0);
  let width = $state(0);
  let anchor = 0;
  let cursor = $state(0);
  let gap = $state<number | null>(null);

  // Only thumbnails in view exist, so parts with thousands of frames stay fast.
  const first = $derived(Math.max(0, Math.floor(scrollLeft / cell) - 4));
  const visible = $derived(
    frames.slice(first, first + Math.ceil(width / cell) + 9).map((frame, i) => ({
      frame,
      index: first + i,
    })),
  );

  function reveal(index: number) {
    if (!strip) return;
    const left = index * cell;
    // Turn pages instead of creeping along, which is easier on the eyes during playback.
    const inView = left >= strip.scrollLeft && left + cell <= strip.scrollLeft + width;
    if (!inView) strip.scrollLeft = left - cell;
  }

  // Follow the playhead unless the pointer is busy in here.
  let hovering = $state(false);
  $effect(() => {
    if (playing >= 0 && !hovering && gap === null) reveal(playing);
  });

  $effect(() => {
    void studio.assets?.name;
    anchor = 0;
    cursor = 0;
  });

  function show(index: number) {
    const schedule = studio.schedule?.frames ?? [];
    let best = -1;
    schedule.forEach((f, tick) => {
      if (f.part_index !== studio.partIndex || f.frame_index_in_part !== index) return;
      if (best < 0 || Math.abs(tick - player.tick) < Math.abs(best - player.tick)) best = tick;
    });
    player.pause();
    if (best >= 0) player.seek(best);
  }

  function select(index: number, { shift = false, toggle = false } = {}) {
    cursor = index;
    if (shift) {
      const [from, to] = [Math.min(anchor, index), Math.max(anchor, index)];
      studio.selection = new Set(Array.from({ length: to - from + 1 }, (_, i) => from + i));
    } else if (toggle) {
      const next = new Set(studio.selection);
      if (!next.delete(index)) next.add(index);
      studio.selection = next;
      anchor = index;
    } else {
      studio.selection = new Set([index]);
      anchor = index;
    }
    show(index);
  }

  function press(event: PointerEvent, index: number) {
    if (event.button !== 0) return;
    const modifiers = { shift: event.shiftKey, toggle: event.ctrlKey || event.metaKey };
    const grabbedSelection = studio.selection.has(index) && !modifiers.shift && !modifiers.toggle;
    if (!grabbedSelection) select(index, modifiers);
    trackDrag(event, {
      onmove: ({ clientX }) => {
        const { left, right } = strip!.getBoundingClientRect();
        if (clientX < left + 40) strip!.scrollLeft -= 14;
        if (clientX > right - 40) strip!.scrollLeft += 14;
        const at = Math.round((clientX - left + strip!.scrollLeft) / cell);
        gap = Math.max(0, Math.min(frames.length, at));
      },
      onend: (dropped) => {
        if (dropped && gap !== null) void studio.moveFrames(gap);
        // A plain click inside a larger selection narrows it to that frame.
        else if (grabbedSelection) select(index);
        gap = null;
      },
    });
  }

  function onkeydown(event: KeyboardEvent) {
    const to = {
      ArrowLeft: cursor - 1,
      ArrowRight: cursor + 1,
      Home: 0,
      End: frames.length - 1,
    }[event.key];
    const command = event.ctrlKey || event.metaKey;
    if (to !== undefined && frames.length) {
      const index = Math.max(0, Math.min(frames.length - 1, to));
      select(index, { shift: event.shiftKey });
      reveal(index);
    } else if (event.key === 'Delete' || event.key === 'Backspace') void studio.removeFrames();
    else if (command && event.key === 'a') studio.selectAllFrames();
    else if (command && event.key === 'd') void studio.duplicateFrames();
    else return;
    event.preventDefault();
    event.stopPropagation();
  }
</script>

<section
  class="filmstrip"
  data-tour="frames"
  aria-label="Frames"
  style:--part={partColor(studio.partIndex)}
>
  <header>
    <h2 class="truncate">{studio.part?.path ?? 'Frames'}</h2>
    {#if studio.assets}
      <span class="muted num">
        {#if studio.selection.size > 1}
          {studio.selection.size} of {count(frames.length, 'frame')} selected
        {:else}
          {count(frames.length, 'frame')}{frames.length ? `, ${seconds(frames.length / fps)}` : ''}
        {/if}
      </span>
      <div class="spacer"></div>
      <button class="btn small" onclick={() => studio.addFrames()}><Add size={16} />Add frames</button>
      <button
        class="btn quiet small icon"
        aria-label="Duplicate selected frames"
        title="Duplicate (Ctrl+D)"
        disabled={!studio.selection.size}
        onclick={() => studio.duplicateFrames()}><Copy size={16} /></button
      >
      <button
        class="btn quiet small icon"
        aria-label="Remove selected frames"
        title="Remove (Delete)"
        disabled={!studio.selection.size}
        onclick={() => studio.removeFrames()}><TrashCan size={16} /></button
      >
      <Menu
        label="More frame actions"
        icon
        small
        up
        align="end"
        items={[
          {
            label: 'Select all',
            hint: 'Ctrl+A',
            disabled: !frames.length,
            run: () => studio.selectAllFrames(),
          },
          { label: 'Reverse order', disabled: frames.length < 2, run: studio.reverseFrames },
          { label: 'Play there and back', disabled: frames.length < 3, run: studio.pingPong },
        ]}><OverflowMenuHorizontal size={16} /></Menu
      >
    {/if}
  </header>

  {#if frames.length}
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div
      class="strip"
      bind:this={strip}
      bind:clientWidth={width}
      role="listbox"
      tabindex="0"
      aria-label="Frames of {studio.part?.path}"
      aria-multiselectable="true"
      aria-activedescendant="frame-{cursor}"
      onscroll={(event) => (scrollLeft = event.currentTarget.scrollLeft)}
      onwheel={(event) => {
        if (!event.deltaX) event.currentTarget.scrollLeft += event.deltaY;
      }}
      onpointerenter={() => (hovering = true)}
      onpointerleave={() => (hovering = false)}
      {onkeydown}
    >
      <div class="reel" style:width="{frames.length * cell}px">
        {#each visible as { frame, index } (index)}
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <div
            id="frame-{index}"
            class="frame"
            class:selected={studio.selection.has(index)}
            class:playing={index === playing}
            role="option"
            tabindex="-1"
            aria-selected={studio.selection.has(index)}
            aria-label="Frame {index + 1}"
            title={baseName(frame.relative_path)}
            style:left="{index * cell}px"
            style:width="{cell}px"
            onpointerdown={(event) => press(event, index)}
          >
            <div class="picture" style:height="{THUMB_HEIGHT}px">
              <Thumb path={frame.relative_path} />
            </div>
            <span class="num">{index + 1}</span>
          </div>
        {/each}
        {#if gap !== null}<div class="gap" style:left="{gap * cell}px"></div>{/if}
      </div>
    </div>
  {:else}
    <p class="empty muted">
      {#if studio.assets}
        Drop images here, or choose “Add frames”. They are sorted by name.
      {:else if studio.part}
        This entry plays the device's own animation, so it has no frames.
      {:else}
        Select a part to see its frames.
      {/if}
    </p>
  {/if}
</section>

<style>
  .filmstrip {
    display: grid;
    grid-template-rows: auto 1fr;
    height: 160px;
    border-top: 1px solid var(--line);
    background: var(--surface);
  }

  header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 12px 6px 18px;
  }

  header .muted {
    white-space: nowrap;
    font-size: 12px;
  }

  .spacer {
    flex: 1;
  }

  .strip {
    overflow: auto hidden;
    padding: 4px 14px 0;
  }

  .strip:focus-visible {
    outline-offset: -2px;
  }

  .reel {
    position: relative;
    height: 100%;
  }

  .frame {
    position: absolute;
    display: grid;
    justify-items: center;
    gap: 1px;
    padding: 0 4px;
    color: var(--text-muted);
    font-size: 11px;
  }

  .picture {
    width: 100%;
    border-radius: 5px;
    outline: 1px solid var(--line);
  }

  .frame:hover .picture {
    outline-color: var(--line-strong);
  }

  .selected .picture {
    outline: 2px solid var(--accent);
    outline-offset: 1px;
  }

  .selected {
    color: var(--accent);
  }

  .playing span {
    padding: 0 6px;
    border-radius: 8px;
    background: var(--text);
    color: #111113;
  }

  .gap {
    position: absolute;
    top: 0;
    width: 2px;
    height: 74px;
    margin-left: -1px;
    border-radius: 1px;
    background: var(--accent);
  }

  .empty {
    align-self: center;
    justify-self: center;
    padding: 0 24px 20px;
    text-align: center;
  }
</style>
