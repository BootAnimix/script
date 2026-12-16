/**
 * Decoded frames for the preview and filmstrip.
 *
 * Frames are read through the backend, decoded off the main thread, and scaled
 * down to what the screen needs. Preview frames always load before thumbnails.
 */
import { bridge } from './bridge';

/** The stage is never taller than this many device pixels. */
export const PREVIEW_HEIGHT = 1100;
export const THUMB_HEIGHT = 144;
const PREVIEW_BUDGET = 420 * 1024 * 1024;
const THUMB_BUDGET = 64 * 1024 * 1024;
const PARALLEL_LOADS = Math.max(4, Math.min(12, navigator.hardwareConcurrency || 4));

export interface PreviewRequest {
  path: string;
  /** Decode to this height; `null` keeps the original size. */
  height: number | null;
}

/** Least recently used bitmaps are dropped once the budget is spent. */
class BitmapCache {
  #items = new Map<string, ImageBitmap>();
  #bytes = 0;

  constructor(private budget: number) {}

  get(path: string): ImageBitmap | undefined {
    const bitmap = this.#items.get(path);
    if (bitmap) {
      this.#items.delete(path);
      this.#items.set(path, bitmap);
    }
    return bitmap;
  }

  has = (path: string): boolean => this.#items.has(path);

  set(path: string, bitmap: ImageBitmap): void {
    this.#items.set(path, bitmap);
    this.#bytes += bitmap.width * bitmap.height * 4;
    for (const [key, old] of this.#items) {
      if (this.#bytes <= this.budget || key === path) break;
      this.#items.delete(key);
      this.#bytes -= old.width * old.height * 4;
      old.close();
    }
  }

  clear(): void {
    for (const bitmap of this.#items.values()) bitmap.close();
    this.#items.clear();
    this.#bytes = 0;
  }
}

class FrameStore {
  /** Changes whenever a bitmap arrives; read it to redraw. */
  version = $state(0);

  #previews = new BitmapCache(PREVIEW_BUDGET);
  #thumbs = new BitmapCache(THUMB_BUDGET);
  #failed = new Set<string>();
  #loading = new Set<string>();
  #wantedPreviews: PreviewRequest[] = [];
  #wantedThumbs: string[] = [];
  #generation = 0;

  preview(path: string): ImageBitmap | undefined {
    return this.#previews.get(path);
  }

  /** A small bitmap if there is one, else a preview that is already here. */
  thumb(path: string): ImageBitmap | undefined {
    return this.#thumbs.get(path) ?? this.#previews.get(path);
  }

  failed(path: string): boolean {
    return this.#failed.has(path);
  }

  /** Replace the list of preview frames to load, most urgent first. */
  wantPreviews(frames: PreviewRequest[]): void {
    this.#wantedPreviews = frames;
    this.#pump();
  }

  wantThumb(path: string): void {
    if (this.#thumbs.has(path) || this.#failed.has(path)) return;
    if (!this.#wantedThumbs.includes(path)) this.#wantedThumbs.push(path);
    this.#pump();
  }

  /** The thumbnail scrolled out of view before it was loaded. */
  dropThumb(path: string): void {
    this.#wantedThumbs = this.#wantedThumbs.filter((p) => p !== path);
  }

  /** Forget everything: another project was opened, or files changed on disk. */
  clear(): void {
    this.#generation += 1;
    this.#previews.clear();
    this.#thumbs.clear();
    this.#failed.clear();
    this.#loading.clear();
    this.#wantedPreviews = [];
    this.#wantedThumbs = [];
    this.version += 1;
  }

  #next(): (() => Promise<void>) | undefined {
    const idle = (key: string) => !this.#loading.has(key);
    for (let frame; (frame = this.#wantedPreviews.shift()); ) {
      const { path, height } = frame;
      if (!this.#previews.has(path) && !this.#failed.has(path) && idle(`p:${path}`)) {
        return () => this.#load(`p:${path}`, path, this.#previews, height, 'low');
      }
    }
    for (let path: string | undefined; (path = this.#wantedThumbs.shift()) !== undefined; ) {
      const wanted = path;
      if (!this.#thumbs.has(wanted) && !this.#failed.has(wanted) && idle(`t:${wanted}`)) {
        return () => this.#load(`t:${wanted}`, wanted, this.#thumbs, THUMB_HEIGHT, 'medium');
      }
    }
    return undefined;
  }

  #pump(): void {
    while (this.#loading.size < PARALLEL_LOADS) {
      const job = this.#next();
      if (!job) return;
      void job();
    }
  }

  async #load(
    key: string,
    path: string,
    cache: BitmapCache,
    height: number | null,
    // Scaling is the slowest step. 'low' is what lets 60 fps previews keep up.
    quality: ResizeQuality,
  ): Promise<void> {
    const generation = this.#generation;
    this.#loading.add(key);
    try {
      const blob = new Blob([await bridge.readFrame(path)]);
      const bitmap = height
        ? await createImageBitmap(blob, { resizeHeight: height, resizeQuality: quality })
        : await createImageBitmap(blob);
      if (generation === this.#generation) cache.set(path, bitmap);
      else bitmap.close();
    } catch {
      if (generation === this.#generation) this.#failed.add(path);
    }
    if (generation !== this.#generation) return;
    this.#loading.delete(key);
    this.version += 1;
    this.#pump();
  }
}

export const frameStore = new FrameStore();
