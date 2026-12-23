<script lang="ts">
  import { MODES } from '../lib/format';
  import { studio } from '../lib/studio.svelte';
  import { tour } from '../lib/tour.svelte';
  import Dialog from './Dialog.svelte';

  let { page }: { page: 'basics' | 'shortcuts' } = $props();

  const SHORTCUTS: [string, [string[], string][]][] = [
    [
      'Playback',
      [
        [['Space'], 'Play or pause'],
        [['←', '→'], 'Step one frame'],
        [['Home', 'End'], 'Jump to the start or end'],
        [['B'], 'Finish boot at this moment'],
      ],
    ],
    [
      'Frames',
      [
        [['Shift', 'Click'], 'Select a range'],
        [['Ctrl', 'Click'], 'Select one more'],
        [['Ctrl', 'A'], 'Select all'],
        [['Ctrl', 'D'], 'Duplicate'],
        [['Delete'], 'Remove'],
      ],
    ],
    [
      'Parts',
      [
        [['Alt', '↑'], 'Move up'],
        [['Alt', '↓'], 'Move down'],
      ],
    ],
    [
      'Project',
      [
        [['Ctrl', 'O'], 'Open'],
        [['Ctrl', 'I'], 'Import'],
        [['Ctrl', 'S'], 'Save'],
        [['Ctrl', 'E'], 'Export'],
        [['Ctrl', 'Z'], 'Undo'],
        [['Ctrl', 'Y'], 'Redo'],
      ],
    ],
  ];
</script>

<Dialog
  title={page === 'basics' ? 'How boot animations work' : 'Keyboard shortcuts'}
  width={page === 'basics' ? 580 : 640}
  onclose={() => (studio.dialog = null)}
>
  {#if page === 'basics'}
    <div class="prose">
      <p>
        A boot animation is a ZIP file with folders of images, called parts, and a small text file,
        desc.txt, that says how to play them. The studio writes that file for you.
      </p>
      <h2>Three parts cover most ideas</h2>
      <p>
        An intro that plays once, a loop that repeats until the phone is ready, and a short outro.
        The loop matters most: a first start can take a minute, a normal one a few seconds.
      </p>
      <h2>What happens when boot finishes</h2>
      <dl>
        {#each MODES as mode (mode.letter)}
          <dt><span class="mono">{mode.letter}</span></dt>
          <dd><strong>{mode.title}.</strong> {mode.detail}</dd>
        {/each}
      </dl>
      <h2>Keep it light</h2>
      <p>
        Repeating parts are held in graphics memory uncompressed. Short loops at 30 frames per second
        play smoothly on nearly everything. “Crop empty borders” in the export options helps a lot
        when only part of the screen moves.
      </p>
      <h2>Before you install</h2>
      <p>
        Replacing the animation needs a rooted phone or a custom ROM. A module is the safest way,
        because you can switch it off again. Samsung phones ignore bootanimation.zip and use a
        format of their own, so pick “Samsung module” for them when you export.
      </p>
    </div>
  {:else}
    <div class="columns">
      {#each SHORTCUTS as [group, entries] (group)}
        <section>
          <h2>{group}</h2>
          <ul>
            {#each entries as [keys, action] (action)}
              <li>
                <span>{action}</span>
                <span class="keys">{#each keys as key (key)}<kbd>{key}</kbd>{/each}</span>
              </li>
            {/each}
          </ul>
        </section>
      {/each}
    </div>
  {/if}
  {#snippet footer()}
    <button class="btn" onclick={() => tour.begin()}>Take the tour</button>
    <button class="btn primary" onclick={() => (studio.dialog = null)}>Close</button>
  {/snippet}
</Dialog>

<style>
  .prose {
    display: grid;
    gap: 8px;
    color: var(--text-soft);
    font-size: 14px;
    line-height: 1.55;
  }

  h2 {
    margin-top: 10px;
    color: var(--text);
    font-size: 14px;
  }

  dl {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 6px 14px;
  }

  strong {
    color: var(--text);
    font-weight: 500;
  }

  .columns {
    columns: 2;
    column-gap: 36px;
  }

  section {
    break-inside: avoid;
    padding-bottom: 14px;
  }

  section h2 {
    margin: 0 0 6px;
    font-size: 13px;
  }

  li {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 4px 0;
    color: var(--text-soft);
  }

  .keys {
    display: flex;
    gap: 4px;
  }
</style>
