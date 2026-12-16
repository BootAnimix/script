<script lang="ts">
  import CheckmarkFilled from 'carbon-icons-svelte/lib/CheckmarkFilled.svelte';
  import { tick } from 'svelte';
  import { STEPS, tour } from '../lib/tour.svelte';

  const MARGIN = 8;
  const CARD = 340;
  const GAP = 18;

  const step = $derived(tour.current);
  const last = $derived(tour.step === STEPS.length - 1);
  type Hole = { x: number; y: number; width: number; height: number };
  let holes = $state.raw<Hole[]>([]);
  const hole = $derived(holes[0] ?? { x: 0, y: 0, width: 0, height: 0 });
  let view = $state({ width: 0, height: 0 });
  let cardHeight = $state(220);
  let card = $state<HTMLElement>();
  let done = $state(false);

  // Panels move while things load or the window resizes, so follow the target.
  $effect(() => {
    if (!step) return;
    const { target, watch } = step;
    let frame = 0;
    const measure = (name: string): Hole[] => {
      const rect = document.querySelector(`[data-tour="${name}"]`)?.getBoundingClientRect();
      if (!rect) return [];
      const { x, y, width, height } = rect;
      return [{ x: x - MARGIN, y: y - MARGIN, width: width + 2 * MARGIN, height: height + 2 * MARGIN }];
    };
    const follow = () => {
      const next = [target, watch].flatMap((name) => (name ? measure(name) : []));
      if (JSON.stringify(next) !== JSON.stringify(holes)) holes = next;
      frame = requestAnimationFrame(follow);
    };
    follow();
    return () => cancelAnimationFrame(frame);
  });

  $effect(() => {
    if (!step) return;
    done = false;
    void tick().then(() => card?.focus());
  });

  $effect(() => {
    if (step?.task?.done()) done = true;
  });

  /** Beside the target if there is room, else above or below it. */
  const place = $derived.by(() => {
    const clampX = (x: number) => Math.max(16, Math.min(view.width - CARD - 16, x));
    const clampY = (y: number) => Math.max(16, Math.min(view.height - cardHeight - 16, y));
    const { x, y, width, height } = hole;
    const centered = { x: clampX(x + width / 2 - CARD / 2), y: clampY(y + height / 2 - cardHeight / 2) };
    if (y - cardHeight - GAP > 16 && width > CARD) return { x: centered.x, y: y - cardHeight - GAP };
    if (x + width + GAP + CARD < view.width) return { x: x + width + GAP, y: centered.y };
    if (x - GAP - CARD > 0) return { x: x - GAP - CARD, y: clampY(y) };
    if (y + height + GAP + cardHeight < view.height) return { x: centered.x, y: y + height + GAP };
    return { x: centered.x, y: clampY(y - cardHeight - GAP) };
  });

  function roundedRect({ x, y, width: w, height: h }: Hole): string {
    const r = Math.min(12, w / 2, h / 2);
    return (
      `M${x + r} ${y}h${w - 2 * r}a${r} ${r} 0 0 1 ${r} ${r}v${h - 2 * r}a${r} ${r} 0 0 1 ${-r} ${r}` +
      `h${2 * r - w}a${r} ${r} 0 0 1 ${-r} ${-r}v${2 * r - h}a${r} ${r} 0 0 1 ${r} ${-r}z`
    );
  }

  // Clipping also removes the holes from hit testing, so the target stays usable.
  const clip = $derived(
    `path(evenodd, "M0 0H${view.width}V${view.height}H0z${holes.map(roundedRect).join('')}")`,
  );

  function onkeydown(event: KeyboardEvent) {
    if (tour.step === null) return;
    if (event.key === 'Escape') tour.end();
    else if (event.target !== card) return;
    else if (event.key === 'ArrowRight' || event.key === 'Enter') tour.go(tour.step + 1);
    else if (event.key === 'ArrowLeft') tour.go(tour.step - 1);
    else return;
    event.preventDefault();
    event.stopPropagation();
  }
</script>

<svelte:window
  bind:innerWidth={view.width}
  bind:innerHeight={view.height}
  onkeydowncapture={onkeydown}
/>

{#if step && tour.step !== null}
  <div class="shade" style:clip-path={clip}></div>
  <div
    class="outline"
    style:transform="translate({hole.x}px, {hole.y}px)"
    style:width="{hole.width}px"
    style:height="{hole.height}px"
  ></div>
  <div
    class="card"
    role="dialog"
    aria-labelledby="tour-title"
    aria-describedby="tour-body"
    tabindex="-1"
    bind:this={card}
    bind:clientHeight={cardHeight}
    style:width="{CARD}px"
    style:transform="translate({place.x}px, {place.y}px)"
  >
    <div class="progress" aria-hidden="true">
      <div style:width="{(100 * (tour.step + 1)) / STEPS.length}%"></div>
    </div>
    <h1 id="tour-title">{step.title}</h1>
    <p id="tour-body">{step.body}</p>
    {#if step.task}
      <p class="task" class:done role="status">
        {#if done}<CheckmarkFilled size={16} />Nice, that's it.{:else}{step.task.text}{/if}
      </p>
    {/if}
    <footer>
      {#if !last}<button class="btn quiet small" onclick={() => tour.end()}>Skip tour</button>{/if}
      <span class="spacer"></span>
      {#if tour.step > 0}
        <button class="btn small" onclick={() => tour.go(tour.step! - 1)}>Back</button>
      {/if}
      <button class="btn primary small" onclick={() => tour.go(tour.step! + 1)}
        >{last ? 'Start creating' : 'Next'}</button
      >
    </footer>
  </div>
{/if}

<style>
  .shade {
    position: fixed;
    z-index: 50;
    inset: 0;
    background: rgb(5 5 7 / 72%);
  }

  .outline {
    position: fixed;
    z-index: 51;
    top: 0;
    left: 0;
    border: 1.5px solid var(--accent);
    border-radius: 12px;
    pointer-events: none;
  }

  .card {
    position: fixed;
    z-index: 52;
    top: 0;
    left: 0;
    padding: 20px 20px 14px;
    border-radius: 12px;
    background: var(--raised);
    box-shadow:
      0 0 0 1px var(--line-strong),
      0 20px 60px rgb(0 0 0 / 60%);
    overflow: hidden;
    transition: transform 260ms cubic-bezier(0.2, 0.8, 0.2, 1);
  }

  .card:focus {
    outline: none;
  }

  .progress {
    position: absolute;
    inset: 0 0 auto;
    height: 3px;
    background: var(--line-strong);
  }

  .progress div {
    height: 100%;
    background: var(--gradient);
    background-size: 340px 100%;
    transition: width 260ms;
  }

  h1 {
    margin-bottom: 6px;
    font-size: 16px;
    font-weight: 600;
    text-wrap: balance;
  }

  p {
    color: var(--text-soft);
  }

  .task {
    display: flex;
    align-items: center;
    gap: 7px;
    margin-top: 12px;
    padding: 8px 11px;
    border-radius: var(--radius-small);
    background: var(--accent-soft);
    color: var(--accent);
  }

  .task.done {
    background: rgb(111 214 154 / 13%);
    color: var(--success);
  }

  footer {
    display: flex;
    gap: 6px;
    margin: 16px -6px 0;
  }

  .spacer {
    flex: 1;
  }
</style>
