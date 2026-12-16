<script lang="ts">
  import type { Snippet } from 'svelte';

  export interface MenuItem {
    label: string;
    hint?: string;
    disabled?: boolean;
    separated?: boolean;
    run: () => void;
  }

  interface Props {
    label: string;
    items: MenuItem[];
    icon?: boolean;
    small?: boolean;
    align?: 'start' | 'end';
    up?: boolean;
    children: Snippet;
  }

  let {
    label,
    items,
    icon = false,
    small = false,
    align = 'start',
    up = false,
    children,
  }: Props = $props();

  let open = $state(false);
  let root: HTMLElement;
  let trigger: HTMLButtonElement;

  const entries = () => [
    ...root.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)'),
  ];

  function close(refocus = true) {
    open = false;
    if (refocus) trigger.focus();
  }

  function onkeydown(event: KeyboardEvent) {
    if (!open) return;
    const list = entries();
    const at = list.indexOf(document.activeElement as HTMLButtonElement);
    const to = { ArrowDown: at + 1, ArrowUp: at < 0 ? -1 : at - 1, Home: 0, End: -1 }[event.key];
    if (event.key === 'Escape') close();
    else if (to !== undefined) list.at(to % list.length)?.focus();
    else return;
    event.preventDefault();
    event.stopPropagation();
  }
</script>

<svelte:window
  onpointerdown={(event) => {
    if (open && !root.contains(event.target as Node)) open = false;
  }}
/>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="root"
  bind:this={root}
  {onkeydown}
  onfocusout={(event) => {
    if (event.relatedTarget && !root.contains(event.relatedTarget as Node)) open = false;
  }}
>
  <button
    class="btn quiet"
    class:icon
    class:small
    bind:this={trigger}
    aria-haspopup="menu"
    aria-expanded={open}
    aria-label={icon ? label : undefined}
    title={icon ? label : undefined}
    onclick={() => {
      open = !open;
      if (open) queueMicrotask(() => requestAnimationFrame(() => entries()[0]?.focus()));
    }}
  >
    {@render children()}
  </button>
  {#if open}
    <div class="menu {align}" class:up role="menu" aria-label={label}>
      {#each items as item, index (index)}
        {#if item.separated}<hr />{/if}
        <button
          role="menuitem"
          disabled={item.disabled}
          onclick={() => {
            close();
            item.run();
          }}
        >
          <span class="truncate">{item.label}</span>
          {#if item.hint}<span class="muted hint">{item.hint}</span>{/if}
        </button>
      {/each}
    </div>
  {/if}
</div>

<style>
  .root {
    position: relative;
  }

  .menu {
    position: absolute;
    z-index: 40;
    top: calc(100% + 6px);
    min-width: 220px;
    max-width: 340px;
    padding: 5px;
    border: 1px solid var(--line-strong);
    border-radius: var(--radius);
    background: var(--raised);
    box-shadow: 0 12px 36px rgb(0 0 0 / 50%);
  }

  .menu.up {
    top: auto;
    bottom: calc(100% + 6px);
  }

  .start {
    left: 0;
  }

  .end {
    right: 0;
  }

  hr {
    margin: 5px 8px;
    border: 0;
    border-top: 1px solid var(--line-strong);
  }

  [role='menuitem'] {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 24px;
    width: 100%;
    height: 30px;
    padding: 0 10px;
    border-radius: var(--radius-small);
  }

  [role='menuitem']:is(:hover, :focus-visible):not(:disabled) {
    background: var(--line-strong);
    outline: none;
  }

  [role='menuitem']:disabled {
    opacity: 0.4;
  }

  .hint {
    font-size: 12px;
    white-space: nowrap;
  }
</style>
