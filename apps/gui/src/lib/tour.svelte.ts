import { player } from './player.svelte';
import { studio } from './studio.svelte';

const KEY = 'bootanimix.tour';

export interface TourStep {
  /** `data-tour` value of the element to point at. */
  target: string;
  /** A second element to keep visible. */
  watch?: string;
  title: string;
  body: string;
  /** Something to try; the tour waits politely but never blocks. */
  task?: { text: string; done: () => boolean };
  enter?: () => void;
}

export const STEPS: TourStep[] = [
  {
    target: 'stage',
    title: 'This is the phone',
    body: 'Real frames, real timing. What plays here is what Android will play while it starts up.',
    enter: () => {
      studio.setSolo(false);
      player.seek(0);
      player.play();
    },
  },
  {
    target: 'parts',
    title: 'An animation is a few parts in a row',
    body: 'The sample has an intro, a loop that fills the waiting time, and an outro. Most good boot animations follow that pattern. Drag parts to reorder them.',
    task: {
      text: 'Select the second part, the loop.',
      done: () => studio.partIndex === 1,
    },
    enter: () => {
      studio.tab = 'part';
      studio.selectPart(0);
    },
  },
  {
    target: 'finish',
    watch: 'stage',
    title: 'Nobody knows how long a boot takes',
    body: 'So the loop repeats until the phone is ready, then the outro takes over. You can decide when that happens and check that the hand-over looks right.',
    task: {
      text: 'While it plays, choose “Finish boot now”.',
      done: () => studio.bootExitTick !== null,
    },
    enter: () => {
      void studio.finishBootAt(null);
      player.seek(0);
      player.play();
    },
  },
  {
    target: 'timeline',
    watch: 'stage',
    title: 'Scrub through the whole boot',
    body: 'Each colour is a part, and thin lines mark where a loop repeats. Drag along the timeline to look at any moment, or drag the flag to move the end of boot.',
    enter: () => player.pause(),
  },
  {
    target: 'frames',
    title: 'Every frame is yours to arrange',
    body: 'Drag to reorder, Shift-click to select several, or drop in new images. “Play there and back” in the menu turns any clip into a seamless loop.',
  },
  {
    target: 'inspector',
    title: 'Set how the part behaves',
    body: 'Choose how often it plays and what happens when boot finishes. Size and speed are under Animation. Every change can be undone.',
    enter: () => {
      studio.selectPart(1);
      studio.tab = 'part';
    },
  },
  {
    target: 'checks',
    title: 'Mistakes are caught before your phone sees them',
    body: 'The project is checked as you work. If something would fail on a device, it shows up here with an explanation, often with a one-click fix.',
  },
  {
    target: 'export',
    title: 'Take it to your phone',
    body: 'Export a Magisk module, a module for Samsung phones, a plain bootanimation.zip, or a video to share. The file is verified before it is handed to you.',
  },
];

class Tour {
  step = $state<number | null>(null);

  get current(): TourStep | null {
    return this.step === null ? null : STEPS[this.step];
  }

  /** The tour talks about the sample, so it needs a project with a loop. */
  async begin(): Promise<void> {
    studio.dialog = null;
    const suitable = studio.isOpen && studio.schedule?.is_infinite && this.#partCount >= 3;
    if (!suitable && !(await studio.openSample())) return;
    this.go(0);
  }

  get #partCount(): number {
    return studio.manifest?.descriptor.parts.length ?? 0;
  }

  go(step: number): void {
    if (step >= STEPS.length) {
      this.end();
      return;
    }
    this.step = Math.max(0, step);
    STEPS[this.step].enter?.();
  }

  end(): void {
    if (this.step !== null) void studio.finishBootAt(null);
    this.step = null;
    localStorage.setItem(KEY, 'done');
  }

  get finished(): boolean {
    return localStorage.getItem(KEY) !== null;
  }
}

export const tour = new Tour();
