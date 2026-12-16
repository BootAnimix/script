<script lang="ts">
  import Add from 'carbon-icons-svelte/lib/Add.svelte';
  import TrashCan from 'carbon-icons-svelte/lib/TrashCan.svelte';
  import { trackDrag } from '../lib/drag';
  import { count, describePart, modeLetter, partColor } from '../lib/format';
  import { player } from '../lib/player.svelte';
  import { studio } from '../lib/studio.svelte';
  import Thumb from './Thumb.svelte';

  const parts = $derived(studio.manifest?.descriptor.parts ?? []);
  const fps = $derived(studio.manifest?.descriptor.fps ?? 30);
  let list: HTMLElement;
  let dragging = $state<number | null>(null);
  /** Gap the dragged part would land in. */
  let gap = $state<number | null>(null);

  const hasProblem = (path: string) =>
    studio.blockers.some((d) => d.file_or_part === path || d.file_or_part?.startsWith(`${path}/`));

  function select(index: number) {
    studio.selectPart(index);
    studio.tab = 'part';
    const first = studio.schedule?.frames.findIndex((f) => f.part_index === index) ?? -1;
    if (first >= 0 && !player.playing) player.seek(first);
  }

  function drag(event: PointerEvent, index: number) {
    trackDrag(event, {
      onmove: ({ clientY }) => {
        dragging = index;
        const rows = [...list.children].map((row) => row.getBoundingClientRect());
        const below = rows.findIndex((r) => clientY < r.top + r.height / 2);
        gap = below < 0 ? rows.length : below;
      },
      onend: (dropped) => {
        if (dropped && gap !== null) void studio.movePart(index, gap > index ? gap - 1 : gap);
        dragging = gap = null;
      },
    });
  }

  function onkeydown(event: KeyboardEvent, index: number) {
    const by = { ArrowUp: -1, ArrowDown: 1 }[event.key];
    if (event.key === 'Delete') void studio.removePart(index);
    else if (by && event.altKey) void studio.movePart(index, index + by);
    else if (by) {
      const row = list.children[index + by]?.querySelector('button');
      row?.focus();
      row?.click();
    } else return;
    event.preventDefault();
    event.stopPropagation();
  }
</script>

<section data-tour="parts" aria-label="Parts">
  <header>
    <h2>Parts</h2>
    <span class="muted">Played top to bottom</span>
  </header>

  <ul bind:this={list}>
    {#each parts as part, index (index)}
      {@const frames = studio.assetsOf(part.path)?.frames ?? []}
      <li
        class:selected={index === studio.partIndex}
        class:dragging={dragging === index}
        class:before={gap === index}
        class:after={gap === parts.length && index === parts.length - 1}
        style:--part={partColor(index)}
      >
        <button
          class="part"
          aria-current={index === studio.partIndex}
          title="Drag, or press Alt+Up and Alt+Down, to change the order"
          onclick={() => select(index)}
          onpointerdown={(event) => drag(event, index)}
          onkeydown={(event) => onkeydown(event, index)}
        >
          <span class="cover"><Thumb path={frames[Math.floor(frames.length / 2)]?.relative_path} /></span>
          <span class="text">
            <span class="title">
              <strong class="truncate">{part.path}</strong>
              <span class="letter mono" title="Mode in desc.txt">{modeLetter(part.mode)}</span>
            </span>
            <span class="truncate">{describePart(part, fps)}</span>
            {#if part.mode.mode !== 'system_fallback'}
              <span class="muted" class:error={hasProblem(part.path)}
                >{frames.length ? count(frames.length, 'frame') : 'No frames yet'}</span
              >
            {/if}
          </span>
        </button>
        <button
          class="btn quiet small icon remove"
          aria-label="Remove {part.path}"
          title="Remove part"
          onclick={() => studio.removePart(index)}><TrashCan size={16} /></button
        >
      </li>
    {/each}
  </ul>
  <button class="btn add" onclick={() => studio.addPart()}><Add size={16} />Add part</button>
</section>

<style>
  section {
    display: flex;
    flex-direction: column;
    min-height: 0;
    border-right: 1px solid var(--line);
    background: var(--surface);
  }

  header {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    padding: 14px 16px 10px;
  }

  header .muted {
    font-size: 12px;
  }

  ul {
    overflow-y: auto;
    padding: 0 8px;
  }

  li {
    position: relative;
    border-radius: var(--radius);
  }

  li:hover {
    background: var(--raised);
  }

  li.selected {
    background: var(--hover);
  }

  li.dragging {
    opacity: 0.45;
  }

  li.before::before,
  li.after::after {
    content: '';
    position: absolute;
    z-index: 1;
    left: 4px;
    right: 4px;
    height: 2px;
    border-radius: 1px;
    background: var(--accent);
  }

  li.before::before {
    top: -1px;
  }

  li.after::after {
    bottom: -1px;
  }

  .part {
    display: flex;
    gap: 12px;
    align-items: center;
    width: 100%;
    padding: 8px;
    border-radius: var(--radius);
  }

  .part:focus-visible {
    outline-offset: -2px;
  }

  .cover {
    flex: none;
    width: 40px;
    height: 64px;
    padding-left: 4px;
    border-radius: 4px;
    background: var(--part);
    overflow: hidden;
  }

  .text {
    display: grid;
    flex: 1;
    min-width: 0;
    font-size: 12px;
    color: var(--text-soft);
  }

  .title {
    display: flex;
    align-items: center;
    gap: 7px;
    padding-right: 28px;
  }

  strong {
    color: var(--text);
    font-size: 13px;
    font-weight: 500;
  }

  .letter {
    color: var(--part);
    font-size: 12px;
  }

  .text .error {
    color: var(--error);
  }

  .remove {
    position: absolute;
    top: 6px;
    right: 6px;
    opacity: 0;
  }

  li:is(:hover, :focus-within) .remove {
    opacity: 1;
  }

  .add {
    flex: none;
    margin: 10px 16px 16px;
  }
</style>
