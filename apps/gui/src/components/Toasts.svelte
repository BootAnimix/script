<script lang="ts">
  import Close from 'carbon-icons-svelte/lib/Close.svelte';
  import { studio } from '../lib/studio.svelte';
</script>

<div class="toasts" role="status" aria-live="polite">
  {#each studio.toasts as toast (toast.id)}
    <div class="toast {toast.tone}">
      <div class="text">
        <strong>{toast.title}</strong>
        {#if toast.detail}<p class="selectable">{toast.detail}</p>{/if}
      </div>
      {#if toast.action}
        {@const action = toast.action}
        <button
          class="btn small"
          onclick={() => {
            studio.dismissToast(toast.id);
            action.run();
          }}>{action.label}</button
        >
      {/if}
      <button
        class="btn quiet small icon"
        aria-label="Dismiss"
        onclick={() => studio.dismissToast(toast.id)}><Close size={16} /></button
      >
    </div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    z-index: 60;
    left: 50%;
    top: 60px;
    display: grid;
    gap: 8px;
    width: max-content;
    max-width: min(520px, calc(100vw - 40px));
    transform: translateX(-50%);
  }

  .toast {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 9px 8px 9px 14px;
    border: 1px solid var(--line-strong);
    border-left: 3px solid var(--accent);
    border-radius: var(--radius);
    background: var(--raised);
    box-shadow: 0 12px 36px rgb(0 0 0 / 50%);
  }

  .success {
    border-left-color: var(--success);
  }

  .error {
    border-left-color: var(--error);
  }

  .text {
    flex: 1;
    min-width: 0;
  }

  strong {
    font-weight: 500;
  }

  p {
    max-height: 120px;
    overflow: auto;
    color: var(--text-soft);
    overflow-wrap: anywhere;
  }
</style>
