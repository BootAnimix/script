import { studio } from './studio.svelte';

/** Moves through the schedule in real time, independent of how fast frames decode. */
class Player {
  tick = $state(0);
  playing = $state(false);
  speed = $state(1);
  loop = $state(true);

  #raf = 0;
  #anchorTick = 0;
  #anchorTime = 0;

  get length(): number {
    return studio.schedule?.frames.length ?? 0;
  }

  get fps(): number {
    return studio.schedule?.fps ?? 30;
  }

  play(): void {
    if (!this.length) return;
    if (this.tick >= this.length - 1) this.tick = 0;
    this.playing = true;
    this.#anchor();
    cancelAnimationFrame(this.#raf);
    this.#raf = requestAnimationFrame(this.#advance);
  }

  pause(): void {
    this.playing = false;
    cancelAnimationFrame(this.#raf);
  }

  toggle = (): void => (this.playing ? this.pause() : this.play());

  seek(tick: number): void {
    this.tick = Math.max(0, Math.min(this.length - 1, Math.round(tick)));
    this.#anchor();
  }

  step(by: number): void {
    this.pause();
    this.seek(this.tick + by);
  }

  setSpeed(speed: number): void {
    this.speed = speed;
    this.#anchor();
  }

  /** The schedule changed underneath: stay in range and keep the beat. */
  sync(): void {
    if (!this.length) this.pause();
    this.seek(this.tick);
  }

  #anchor(): void {
    this.#anchorTick = this.tick;
    this.#anchorTime = performance.now();
  }

  #advance = (now: number): void => {
    if (!this.playing) return;
    const elapsed = Math.max(0, now - this.#anchorTime) / 1000;
    const next = this.#anchorTick + Math.floor(elapsed * this.fps * this.speed);
    if (next < this.length) {
      if (next !== this.tick) this.tick = next;
    } else if (this.loop) {
      this.tick = 0;
      this.#anchor();
    } else {
      this.tick = this.length - 1;
      this.pause();
      return;
    }
    this.#raf = requestAnimationFrame(this.#advance);
  };
}

export const player = new Player();
