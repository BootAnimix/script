<script lang="ts">
  import Close from 'carbon-icons-svelte/lib/Close.svelte';
  import type { Snippet } from 'svelte';

  interface Props {
    title: string;
    width?: number;
    /** Called for Escape, the close button, and clicks outside. */
    onclose: () => void;
    children: Snippet;
    footer?: Snippet;
  }

  let { title, width = 520, onclose, children, footer }: Props = $props();
  const id = $props.id();

  /** The native dialog traps focus, restores it on close, and disables the page behind. */
  function modal(node: HTMLDialogElement) {
    node.showModal();
    // Start at the top rather than on the close button.
    (node.querySelector<HTMLElement>('[data-autofocus]') ?? node.querySelector('h1'))?.focus();
    return () => node.close();
  }
</script>

<dialog
  {@attach modal}
  aria-labelledby={id}
  style:width="{width}px"
  oncancel={(event) => {
    event.preventDefault();
    onclose();
  }}
  onpointerdown={(event) => {
    if (event.target === event.currentTarget) onclose();
  }}
>
  <div class="frame">
    <header>
      <h1 {id} tabindex="-1">{title}</h1>
      <button class="btn quiet icon" aria-label="Close" onclick={onclose}><Close size={20} /></button>
    </header>
    <div class="body">{@render children()}</div>
    {#if footer}<footer>{@render footer()}</footer>{/if}
  </div>
</dialog>

<style>
  dialog {
    max-width: calc(100vw - 48px);
    max-height: calc(100vh - 48px);
    padding: 0;
    border: 1px solid var(--line-strong);
    border-radius: 12px;
    background: var(--surface);
    color: var(--text);
    box-shadow: 0 24px 80px rgb(0 0 0 / 60%);
    overflow: hidden;
  }

  dialog::backdrop {
    background: rgb(5 5 7 / 66%);
  }

  .frame {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto minmax(0, 1fr) auto;
    max-height: calc(100vh - 50px);
  }

  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 14px 14px 8px 22px;
  }

  h1 {
    font-size: 17px;
    font-weight: 600;
    outline: none;
  }

  .body {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 18px;
    align-content: start;
    padding: 6px 22px 22px;
    overflow-y: auto;
  }

  footer {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding: 14px 22px;
    border-top: 1px solid var(--line);
  }
</style>
