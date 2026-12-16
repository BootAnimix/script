<script lang="ts">
  import { studio, type UnsavedChoice } from '../lib/studio.svelte';
  import Dialog from './Dialog.svelte';

  let { answer }: { answer: (choice: UnsavedChoice) => void } = $props();
</script>

<Dialog title="Save your changes?" width={440} onclose={() => answer('cancel')}>
  <p class="muted">
    “{studio.manifest?.name}” has changes that are not saved. They will be lost if you continue without
    saving.
  </p>
  {#snippet footer()}
    <button class="btn quiet" onclick={() => answer('cancel')}>Keep editing</button>
    <button class="btn" onclick={() => answer('discard')}>Don't save</button>
    <button class="btn primary" data-autofocus onclick={() => answer('save')}>Save</button>
  {/snippet}
</Dialog>
