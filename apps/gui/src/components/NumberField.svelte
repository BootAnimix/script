<script lang="ts">
  interface Props {
    label: string;
    value: number | null;
    min?: number;
    max?: number;
    step?: number;
    unit?: string;
    hint?: string;
    /** Shown while empty. Setting it also allows the field to be empty. */
    placeholder?: string;
    integer?: boolean;
    disabled?: boolean;
    onchange: (value: number | null) => void;
  }

  let {
    label,
    value,
    min = 0,
    max = Number.MAX_SAFE_INTEGER,
    step = 1,
    unit,
    hint,
    placeholder,
    integer = true,
    disabled = false,
    onchange,
  }: Props = $props();
  const id = $props.id();

  /** Commit a usable number; put the old one back otherwise. */
  function commit(event: Event & { currentTarget: HTMLInputElement }) {
    const input = event.currentTarget;
    let next: number | null = null;
    if (input.value !== '' && !input.validity.badInput) {
      next = Math.min(max, Math.max(min, Number(input.value)));
      if (integer) next = Math.round(next);
    }
    if (next === null && (placeholder === undefined || input.validity.badInput)) next = value;
    input.value = next === null ? '' : String(next);
    if (next !== value) onchange(next);
  }
</script>

<div class="field">
  <label for={id}>{label}</label>
  <div class="box">
    <input
      {id}
      type="number"
      {value}
      {min}
      {max}
      step={integer ? step : 'any'}
      {placeholder}
      {disabled}
      onchange={commit}
      onkeydown={(event) => event.key === 'Enter' && event.currentTarget.blur()}
    />
    {#if unit}<span class="muted">{unit}</span>{/if}
  </div>
  {#if hint}<p class="hint">{hint}</p>{/if}
</div>

<style>
  .box {
    position: relative;
  }

  span {
    position: absolute;
    right: 10px;
    top: 50%;
    transform: translateY(-50%);
    pointer-events: none;
    font-size: 12px;
  }
</style>
