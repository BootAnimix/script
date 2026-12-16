<script lang="ts">
  interface Props {
    label: string;
    value: string;
    hint?: string;
    onchange: (value: string) => void;
  }

  let { label, value, hint, onchange }: Props = $props();
  const id = $props.id();

  function commit(event: Event & { currentTarget: HTMLInputElement }) {
    const input = event.currentTarget;
    const next = input.value.trim();
    // Show what is stored; an accepted change arrives back through `value`.
    input.value = value;
    if (next && next !== value) onchange(next);
  }
</script>

<div class="field">
  <label for={id}>{label}</label>
  <input
    {id}
    type="text"
    {value}
    spellcheck="false"
    autocomplete="off"
    onchange={commit}
    onkeydown={(event) => event.key === 'Enter' && event.currentTarget.blur()}
  />
  {#if hint}<p class="hint">{hint}</p>{/if}
</div>
