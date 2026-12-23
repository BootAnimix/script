/** Application state: the open project, what is selected, and what is on screen. */
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { revealItemInDir } from '@tauri-apps/plugin-opener';
import { bridge } from './bridge';
import { baseName, count, errorText, isImage } from './format';
import { frameStore } from './frames.svelte';
import { recents } from './recents.svelte';
import type {
  ImportOptions,
  PartDeclaration,
  PreviewOptions,
  ProjectManifest,
  ProjectPart,
  SourceInfo,
  SourceKind,
  WorkspaceSnapshot,
} from './types';

export type ImportSource = Extract<SourceInfo, { kind: 'import' }>;
export type InspectorTab = 'part' | 'animation' | 'checks';
export type UnsavedChoice = 'save' | 'discard' | 'cancel';

export type DialogState =
  | { type: 'import'; source: ImportSource | null }
  | { type: 'export' }
  | { type: 'help'; page: 'basics' | 'shortcuts' }
  | { type: 'unsaved'; answer: (choice: UnsavedChoice) => void };

export interface Toast {
  id: number;
  tone: 'success' | 'error' | 'info';
  title: string;
  detail?: string;
  action?: { label: string; run: () => void };
}

const IMAGES = [{ name: 'PNG and JPEG images', extensions: ['png', 'jpg', 'jpeg'] }];
const ARCHIVES = [{ name: 'Boot animation or module', extensions: ['zip', 'qmg'] }];
const VIDEOS = [
  { name: 'Video or GIF', extensions: ['mp4', 'mov', 'mkv', 'webm', 'avi', 'm4v', 'gif'] },
];

class Studio {
  snapshot = $state.raw<WorkspaceSnapshot | null>(null);
  partIndex = $state(0);
  /** Selected frames of the current part, by position. */
  selection = $state.raw<ReadonlySet<number>>(new Set());
  /** Preview only the selected part. */
  solo = $state(false);
  /** Where the user pretends boot finished; `null` lets the preview decide. */
  bootExitTick = $state<number | null>(null);
  tab = $state<InspectorTab>('part');
  dialog = $state.raw<DialogState | null>(null);
  toasts = $state<Toast[]>([]);
  /** What a blocking operation is doing, for the progress veil. */
  busy = $state<string | null>(null);

  isOpen = $derived(this.snapshot?.project_dir != null);
  manifest = $derived(this.snapshot?.manifest ?? null);
  schedule = $derived(this.snapshot?.schedule ?? null);
  part = $derived<PartDeclaration | null>(
    this.manifest?.descriptor.parts[this.partIndex] ?? null,
  );
  assets = $derived<ProjectPart | null>(this.part ? this.assetsOf(this.part.path) : null);
  diagnostics = $derived(this.snapshot?.validation.diagnostics ?? []);
  blockers = $derived(this.diagnostics.filter((d) => d.blocks_export));
  warnings = $derived(
    this.diagnostics.filter((d) => !d.blocks_export && d.severity !== 'info'),
  );

  #queue: Promise<unknown> = Promise.resolve();
  #nextToast = 1;

  assetsOf(partName: string): ProjectPart | null {
    return this.manifest?.parts.find((p) => p.name === partName) ?? null;
  }

  get #preview(): PreviewOptions {
    return {
      selectedPart: this.solo && this.part ? this.partIndex : null,
      bootExitTick: this.bootExitTick,
    };
  }

  // ------------------------------------------------------------- plumbing

  toast(toast: Omit<Toast, 'id'>): void {
    const id = this.#nextToast++;
    this.toasts = [...this.toasts.slice(-3), { ...toast, id }];
    const lifetime = toast.tone === 'error' ? 12_000 : toast.detail || toast.action ? 6_000 : 2_500;
    setTimeout(() => this.dismissToast(id), lifetime);
  }

  dismissToast(id: number): void {
    this.toasts = this.toasts.filter((t) => t.id !== id);
  }

  /**
   * Run backend calls one after another. Each edit must see the result of the
   * one before it, however quickly they are made. Resolves to whether anything
   * was done.
   */
  #enqueue(job: () => Promise<WorkspaceSnapshot | null>): Promise<boolean> {
    const result = this.#queue.then(async () => {
      const next = await job();
      if (next) this.#accept(next);
      return next !== null;
    });
    this.#queue = result.catch(() => {});
    return result;
  }

  /** Like `#enqueue`, but tells the user when it fails. */
  async #run(failure: string, job: () => Promise<WorkspaceSnapshot | null>): Promise<boolean> {
    try {
      return await this.#enqueue(job);
    } catch (err) {
      this.toast({ tone: 'error', title: failure, detail: errorText(err) });
      return false;
    }
  }

  async reveal(path: string): Promise<void> {
    try {
      await revealItemInDir(path);
    } catch (err) {
      this.toast({ tone: 'error', title: 'The folder could not be opened', detail: errorText(err) });
    }
  }

  #accept(next: WorkspaceSnapshot): void {
    const previous = this.snapshot;
    const otherProject = previous?.project_dir !== next.project_dir;
    this.snapshot = next;
    if (otherProject) this.#resetView();
    this.partIndex = Math.min(
      this.partIndex,
      Math.max(0, next.manifest.descriptor.parts.length - 1),
    );
    const frames = this.assets?.frames.length ?? 0;
    if ([...this.selection].some((i) => i >= frames)) this.selection = new Set();
  }

  #resetView(): void {
    frameStore.clear();
    this.toasts = [];
    this.partIndex = 0;
    this.selection = new Set();
    this.solo = false;
    this.bootExitTick = null;
    this.tab = 'part';
  }

  async #whileBusy<T>(text: string, work: () => Promise<T>): Promise<T> {
    this.busy = text;
    try {
      return await work();
    } finally {
      this.busy = null;
    }
  }

  start = (): Promise<boolean> =>
    this.#run('The studio could not start', () => bridge.snapshot(this.#preview));

  /** Pick up files that were changed by another program. */
  refresh = (): Promise<boolean> =>
    this.#run('The project could not be refreshed', async () => {
      if (!this.isOpen) return null;
      const before = this.snapshot?.validation.performance.total_image_bytes;
      const next = await bridge.snapshot(this.#preview);
      if (next.validation.performance.total_image_bytes !== before) frameStore.clear();
      return next;
    });

  // ------------------------------------------------------------- projects

  /** Resolves to false when the user wants to stay with their unsaved work. */
  async confirmDiscard(): Promise<boolean> {
    await this.#queue;
    if (!this.snapshot?.dirty) return true;
    if (this.dialog?.type === 'unsaved') return false;
    const choice = await new Promise<UnsavedChoice>((answer) => {
      this.dialog = { type: 'unsaved', answer };
    });
    this.dialog = null;
    if (choice === 'save') return this.save();
    return choice === 'discard';
  }

  /** Open whatever `load` produces. Rejects when that fails. */
  async #install(text: string, load: () => Promise<WorkspaceSnapshot>): Promise<void> {
    await this.#whileBusy(text, () =>
      this.#enqueue(async () => {
        const next = await load();
        // The same folder may hold different content now.
        this.#resetView();
        return next;
      }),
    );
    if (this.snapshot?.project_dir) {
      recents.add(this.snapshot.project_dir, this.snapshot.manifest.name);
    }
    this.dialog = null;
  }

  async openProject(path?: string): Promise<boolean> {
    const target =
      path ?? (await openDialog({ directory: true, title: 'Open a BootAnimix project folder' }));
    if (!target || !(await this.confirmDiscard())) return false;
    try {
      await this.#install('Opening project', () => bridge.open(target));
      return true;
    } catch (err) {
      recents.remove(target);
      this.toast({
        tone: 'error',
        title: 'That project could not be opened',
        detail: errorText(err),
      });
      return false;
    }
  }

  async openSample(): Promise<boolean> {
    if (!(await this.confirmDiscard())) return false;
    try {
      await this.#install('Drawing the sample', bridge.openSample);
      return true;
    } catch (err) {
      this.toast({
        tone: 'error',
        title: 'The sample could not be created',
        detail: errorText(err),
      });
      return false;
    }
  }

  async closeProject(): Promise<void> {
    if (this.isOpen && (await this.confirmDiscard())) {
      await this.#run('The project could not be closed', bridge.close);
    }
  }

  save = (): Promise<boolean> => {
    if (!this.isOpen) return Promise.resolve(false);
    return this.#run('The project could not be saved', () => bridge.save(this.#preview));
  };

  showProjectFolder(): void {
    const dir = this.snapshot?.project_dir;
    if (dir) void this.reveal(dir);
  }

  // --------------------------------------------------------------- import

  async pickSource(kind: Exclude<SourceKind, 'samsung'>): Promise<void> {
    const path = await openDialog(
      kind === 'folder'
        ? { directory: true, title: 'Choose a folder of frames' }
        : kind === 'archive'
          ? { filters: ARCHIVES, title: 'Choose a bootanimation.zip, module, or .qmg file' }
          : { filters: VIDEOS, title: 'Choose a video or GIF' },
    );
    if (path) await this.importPath(path);
  }

  /** Anything chosen or dropped: open it if it is a project, else offer to import it. */
  async importPath(path: string): Promise<void> {
    try {
      const source = await bridge.inspectSource(path);
      if (source.kind === 'project') await this.openProject(source.path);
      else if (await this.confirmDiscard()) this.dialog = { type: 'import', source };
    } catch (err) {
      this.toast({ tone: 'error', title: 'That could not be imported', detail: errorText(err) });
    }
  }

  /** Import into a new project. Rejects with the reason when it fails. */
  async import(source: string, destination: string, options: ImportOptions): Promise<void> {
    await this.#install('Importing frames', () => bridge.import(source, destination, options));
    const warnings = this.manifest?.import_warnings ?? [];
    this.toast({
      tone: warnings.length ? 'info' : 'success',
      title: `Imported ${count(this.snapshot?.validation.performance.total_frames ?? 0, 'frame')}`,
      detail: warnings[0],
    });
  }

  /** Files dropped on the window. */
  async drop(paths: string[]): Promise<void> {
    if (this.canAddToPart(paths)) await this.addFrames(paths);
    else if (paths[0]) await this.importPath(paths[0]);
  }

  canAddToPart(paths: string[]): boolean {
    return this.assets !== null && paths.length > 0 && paths.every(isImage);
  }

  // -------------------------------------------------------------- editing

  /** Change the project as one undoable step. */
  edit(label: string, change: (manifest: ProjectManifest) => void): Promise<boolean> {
    return this.#run('That change could not be made', async () => {
      if (!this.isOpen || !this.manifest) return null;
      const next = structuredClone(this.manifest);
      change(next);
      // An 'Undo' offered for the previous step would now undo this one.
      this.toasts = this.toasts.filter((t) => !t.action);
      return bridge.replaceManifest(next, label, this.#preview);
    });
  }

  editPart(label: string, change: (part: PartDeclaration) => void): Promise<boolean> {
    const index = this.partIndex;
    return this.edit(label, (m) => {
      const part = m.descriptor.parts[index];
      if (part) change(part);
    });
  }

  #editFrames(label: string, change: (part: ProjectPart) => void): Promise<boolean> {
    const name = this.assets?.name;
    return this.edit(label, (m) => {
      const part = m.parts.find((p) => p.name === name);
      if (part) change(part);
    });
  }

  undo = (): Promise<boolean> => this.#history('undo_label', 'Undid', bridge.undo);
  redo = (): Promise<boolean> => this.#history('redo_label', 'Redid', bridge.redo);

  #history(
    key: 'undo_label' | 'redo_label',
    verb: string,
    step: (preview: PreviewOptions) => Promise<WorkspaceSnapshot>,
  ): Promise<boolean> {
    return this.#run('That step could not be undone', async () => {
      const label = this.snapshot?.[key];
      if (!label) return null;
      const next = await step(this.#preview);
      this.selection = new Set();
      this.toasts = this.toasts.filter((t) => t.tone !== 'info');
      this.toast({ tone: 'info', title: `${verb}: ${label}` });
      return next;
    });
  }

  selectPart(index: number): void {
    if (index === this.partIndex) return;
    this.partIndex = index;
    this.selection = new Set();
    if (this.solo) void this.#refreshPreview();
  }

  setSolo(solo: boolean): void {
    this.solo = solo;
    void this.#refreshPreview();
  }

  finishBootAt(tick: number | null): Promise<boolean> {
    this.bootExitTick = tick;
    return this.#refreshPreview();
  }

  #refreshPreview = (): Promise<boolean> =>
    this.#run('The preview could not be updated', () => bridge.snapshot(this.#preview));

  async addPart(): Promise<void> {
    const taken = new Set(this.manifest?.parts.map((p) => p.name));
    let n = this.manifest?.descriptor.parts.length ?? 0;
    while (taken.has(`part${n}`)) n += 1;
    const path = `part${n}`;
    const added = await this.edit(`Add '${path}'`, (m) => {
      m.descriptor.parts.push({
        mode: { mode: 'play_interruptible' },
        repeat: { kind: 'finite', count: 1 },
        pause_frames: 0,
        path,
        background_color: null,
        clock: null,
      });
    });
    if (!added || !this.manifest) return;
    this.selectPart(this.manifest.descriptor.parts.length - 1);
    this.tab = 'part';
  }

  async removePart(index: number): Promise<void> {
    const path = this.manifest?.descriptor.parts[index]?.path;
    if (path === undefined) return;
    const removed = await this.edit(`Remove '${path}'`, (m) => {
      m.descriptor.parts.splice(index, 1);
      // Two entries may play the same folder; keep it while one is left.
      if (!m.descriptor.parts.some((p) => p.path === path)) {
        m.parts = m.parts.filter((p) => p.name !== path);
      }
    });
    if (!removed) return;
    this.selection = new Set();
    if (index < this.partIndex) this.partIndex -= 1;
    this.toast({
      tone: 'info',
      title: `Removed '${path}'`,
      action: { label: 'Undo', run: () => void this.undo() },
    });
  }

  async movePart(from: number, to: number): Promise<void> {
    const parts = this.manifest?.descriptor.parts;
    if (!parts || from === to || to < 0 || to >= parts.length) return;
    const moved = await this.edit(`Move '${parts[from].path}'`, (m) => {
      m.descriptor.parts.splice(to, 0, ...m.descriptor.parts.splice(from, 1));
    });
    if (moved) this.selectPart(to);
  }

  renamePart(to: string): Promise<boolean> {
    const from = this.part?.path;
    const name = to.trim();
    if (!from || name === from) return Promise.resolve(false);
    const problem = /^[\w.-]+(\/[\w.-]+)*$/.test(name)
      ? this.manifest?.parts.some((p) => p.name === name)
        ? `There is already a part called '${name}'.`
        : null
      : "Use letters, digits, '-', '_' or '.', without spaces.";
    if (problem) {
      this.toast({ tone: 'error', title: 'That name cannot be used', detail: problem });
      return Promise.resolve(false);
    }
    return this.edit(`Rename '${from}' to '${name}'`, (m) => {
      for (const p of m.descriptor.parts) if (p.path === from) p.path = name;
      for (const p of m.parts) if (p.name === from) p.name = name;
      const colors = m.descriptor.dynamic_colors;
      if (colors?.part_path === from) colors.part_path = name;
      if (m.samsung.shutdown_part === from) m.samsung.shutdown_part = name;
    });
  }

  // --------------------------------------------------------------- frames

  async addFrames(files?: string[]): Promise<void> {
    const part = this.assets;
    if (!part) return;
    const picked =
      files ??
      (await openDialog({ multiple: true, filters: IMAGES, title: `Add frames to ${part.name}` }));
    if (!picked?.length) return;
    const before = part.frames.length;
    const at = this.selection.size ? Math.max(...this.selection) + 1 : before;
    const added = await this.#whileBusy('Adding frames', () =>
      this.#run('Those frames could not be added', () =>
        bridge.addFrames(part.name, picked, at, this.#preview),
      ),
    );
    if (added) this.#select(at, (this.assets?.frames.length ?? before) - before);
  }

  #select(start: number, length: number): void {
    this.selection = new Set(Array.from({ length }, (_, i) => start + i));
  }

  selectAllFrames(): void {
    this.#select(0, this.assets?.frames.length ?? 0);
  }

  get #selected(): number[] {
    return [...this.selection].sort((a, b) => a - b);
  }

  async removeFrames(): Promise<void> {
    const gone = this.selection;
    if (!gone.size) return;
    const label = `Remove ${count(gone.size, 'frame')}`;
    const next = Math.min(...gone);
    const done = await this.#editFrames(label, (p) => {
      p.frames = p.frames.filter((_, i) => !gone.has(i));
    });
    const left = this.assets?.frames.length ?? 0;
    if (done) this.selection = new Set(left ? [Math.min(next, left - 1)] : []);
  }

  async duplicateFrames(): Promise<void> {
    const picked = this.#selected;
    if (!picked.length) return;
    const at = picked[picked.length - 1] + 1;
    const done = await this.#editFrames(`Duplicate ${count(picked.length, 'frame')}`, (p) => {
      p.frames.splice(at, 0, ...picked.map((i) => structuredClone(p.frames[i])));
    });
    if (done) this.#select(at, picked.length);
  }

  /** Move the selected frames in front of the frame currently at `to`. */
  async moveFrames(to: number): Promise<void> {
    const picked = this.#selected;
    const moving = new Set(picked);
    const at = to - picked.filter((i) => i < to).length;
    const unchanged = picked.every((frame, i) => frame === at + i);
    if (!picked.length || unchanged) return;
    const done = await this.#editFrames(`Move ${count(picked.length, 'frame')}`, (p) => {
      const frames = picked.map((i) => p.frames[i]);
      p.frames = p.frames.filter((_, i) => !moving.has(i));
      p.frames.splice(at, 0, ...frames);
    });
    if (done) this.#select(at, picked.length);
  }

  reverseFrames = (): Promise<boolean> =>
    this.#editFrames('Reverse frames', (p) => p.frames.reverse());

  /** Append the frames backwards, so a loop returns smoothly to its start. */
  pingPong = (): Promise<boolean> =>
    this.#editFrames('Play there and back', (p) => {
      p.frames.push(...structuredClone(p.frames.slice(1, -1)).reverse());
    });

  async addSound(): Promise<void> {
    const part = this.part?.path;
    const file = await openDialog({
      filters: [{ name: 'WAV sound', extensions: ['wav'] }],
      title: 'Choose a boot sound',
    });
    if (!part || !file) return;
    await this.#run('That sound could not be added', () =>
      bridge.setAudio(part, file, this.#preview),
    );
  }

  removeSound = (): Promise<boolean> =>
    this.#editFrames('Remove sound', (p) => {
      p.audio_relative_path = null;
    });

  get title(): string {
    if (!this.isOpen || !this.manifest) return 'BootAnimix Studio';
    const name = this.manifest.name || baseName(this.snapshot?.project_dir ?? '');
    return `${this.snapshot?.dirty ? '• ' : ''}${name} — BootAnimix Studio`;
  }
}

export const studio = new Studio();
