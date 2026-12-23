<script lang="ts">
  import Folder from 'carbon-icons-svelte/lib/Folder.svelte';
  import Video from 'carbon-icons-svelte/lib/Video.svelte';
  import Zip from 'carbon-icons-svelte/lib/Zip.svelte';
  import { recents } from '../lib/recents.svelte';
  import { studio } from '../lib/studio.svelte';
  import { tour } from '../lib/tour.svelte';

  const SOURCES = [
    {
      kind: 'folder',
      icon: Folder,
      title: 'Folder of images',
      detail: 'A PNG or JPEG sequence. Subfolders become parts.',
    },
    {
      kind: 'video',
      icon: Video,
      title: 'Video or GIF',
      detail: 'Turned into frames. Trim it and pick the size as you import.',
    },
    {
      kind: 'archive',
      icon: Zip,
      title: 'Existing boot animation',
      detail: 'A bootanimation.zip, a module, or a .qmg file from a Samsung phone.',
    },
  ] as const;
</script>

<main>
  <section class="intro">
    <div class="ring"><img src="/logo-512.png" alt="" width="120" height="120" /></div>
    <h1>Give your phone a better first impression</h1>
    <p>
      Build an Android boot animation, watch it exactly as the phone will play it, and export a file
      that is checked before you flash it.
    </p>
    <div class="actions">
      <button class="btn primary large" onclick={() => tour.begin()}>Take the two-minute tour</button>
      <button class="btn large" onclick={() => studio.openSample()}>Open the sample</button>
    </div>
  </section>

  <section class="start">
    <h2>Start from</h2>
    <div class="sources">
      {#each SOURCES as { kind, icon: Icon, title, detail } (kind)}
        <button class="source" onclick={() => studio.pickSource(kind)}>
          <Icon size={24} />
          <span><strong>{title}</strong><span class="muted">{detail}</span></span>
        </button>
      {/each}
    </div>
    <p class="muted">You can also drop any of these onto the window.</p>

    <div class="recent-head">
      <h2>Projects</h2>
      <button class="btn quiet small" onclick={() => studio.openProject()}>Open a project…</button>
    </div>
    {#if recents.items.length}
      <ul>
        {#each recents.items as recent (recent.path)}
          <li>
            <button class="recent" title={recent.path} onclick={() => studio.openProject(recent.path)}>
              <span class="truncate">{recent.name}</span>
              <span class="muted truncate path">{recent.path}</span>
            </button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="muted">Projects you open will be listed here.</p>
    {/if}
  </section>
</main>

<style>
  main {
    display: grid;
    grid-template-columns: minmax(0, 1.1fr) minmax(0, 1fr);
    gap: clamp(32px, 6vw, 96px);
    align-items: center;
    width: min(1120px, 100%);
    height: 100%;
    margin: 0 auto;
    padding: 32px 48px;
    overflow-y: auto;
  }

  .intro {
    display: grid;
    gap: 18px;
    justify-items: start;
  }

  .ring {
    position: relative;
    margin-bottom: 10px;
  }

  .ring img {
    display: block;
  }

  /* One sweep of light around the logo, like a boot spinner settling. */
  .ring::after {
    content: '';
    position: absolute;
    inset: -7px;
    border-radius: 50%;
    padding: 2px;
    background: conic-gradient(from 0deg, transparent 20%, #ff1f36, #d62fc0, #7a55f5, #a9c8f5 95%, transparent);
    mask:
      linear-gradient(#000 0 0) content-box exclude,
      linear-gradient(#000 0 0);
    animation: sweep 1.8s cubic-bezier(0.3, 0, 0.1, 1) both;
  }

  @keyframes sweep {
    from {
      opacity: 0;
      transform: rotate(-400deg);
    }
    40% {
      opacity: 1;
    }
    to {
      opacity: 0.9;
      transform: rotate(0);
    }
  }

  h1 {
    max-width: 13em;
    font-size: clamp(28px, 3.4vw, 40px);
    font-weight: 600;
    line-height: 1.12;
    letter-spacing: -0.015em;
    text-wrap: balance;
  }

  .intro p {
    max-width: 46ch;
    color: var(--text-soft);
    font-size: 15px;
  }

  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
    margin-top: 8px;
  }

  .large {
    height: 40px;
    padding: 0 18px;
    font-size: 14px;
  }

  .start {
    display: grid;
    gap: 12px;
    min-width: 0;
  }

  .sources {
    display: grid;
    border: 1px solid var(--line);
    border-radius: 12px;
    background: var(--surface);
    overflow: hidden;
  }

  .source {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 14px 18px;
  }

  .source + .source {
    border-top: 1px solid var(--line);
  }

  .source:hover {
    background: var(--raised);
  }

  .source:focus-visible {
    outline-offset: -3px;
    border-radius: 12px;
  }

  .source > span {
    display: grid;
  }

  strong {
    font-size: 14px;
    font-weight: 500;
  }

  .recent-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-top: 16px;
  }

  .recent {
    display: grid;
    grid-template-columns: minmax(90px, auto) minmax(0, 1fr);
    gap: 16px;
    align-items: baseline;
    width: 100%;
    padding: 7px 10px;
    border-radius: var(--radius-small);
  }

  li {
    margin: 0 -10px;
  }

  .recent:hover {
    background: var(--raised);
  }

  .path {
    font-size: 12px;
    direction: rtl;
    text-align: right;
  }
</style>
