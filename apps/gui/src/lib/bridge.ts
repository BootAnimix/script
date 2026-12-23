/** Typed access to the Tauri commands in `src-tauri/src/lib.rs`. */
import { invoke } from '@tauri-apps/api/core';
import type {
  ExportKind,
  ExportResult,
  FfmpegInfo,
  ImportOptions,
  PreviewOptions,
  ProjectManifest,
  SamsungExportSettings,
  SamsungPlan,
  SourceInfo,
  TransformSettings,
  WorkspaceSnapshot,
} from './types';

type Snapshot = Promise<WorkspaceSnapshot>;

export const bridge = {
  snapshot: (preview: PreviewOptions): Snapshot => invoke('studio_snapshot', { preview }),
  open: (path: string): Snapshot => invoke('studio_open', { path }),
  close: (): Snapshot => invoke('studio_close'),
  openSample: (): Snapshot => invoke('studio_open_sample'),
  inspectSource: (path: string): Promise<SourceInfo> => invoke('studio_inspect_source', { path }),
  holdsProject: (path: string): Promise<boolean> =>
    invoke('studio_destination_holds_project', { path }),
  joinPath: (parent: string, name: string): Promise<string> =>
    invoke('studio_join_path', { parent, name }),
  import: (source: string, destination: string, options: ImportOptions): Snapshot =>
    invoke('studio_import', { source, destination, options }),
  save: (preview: PreviewOptions): Snapshot => invoke('studio_save', { preview }),
  replaceManifest: (
    manifest: ProjectManifest,
    label: string,
    preview: PreviewOptions,
  ): Snapshot => invoke('studio_replace_manifest', { manifest, label, preview }),
  undo: (preview: PreviewOptions): Snapshot => invoke('studio_undo', { preview }),
  redo: (preview: PreviewOptions): Snapshot => invoke('studio_redo', { preview }),
  addFrames: (
    part: string,
    files: string[],
    insertAt: number | null,
    preview: PreviewOptions,
  ): Snapshot => invoke('studio_add_frames', { part, files, insertAt, preview }),
  setAudio: (part: string, file: string, preview: PreviewOptions): Snapshot =>
    invoke('studio_set_audio', { part, file, preview }),
  readFrame: (relativePath: string): Promise<ArrayBuffer> =>
    invoke('studio_read_frame', { relativePath }),
  suggestOutput: (kind: ExportKind): Promise<string> => invoke('studio_suggest_output', { kind }),
  planSamsung: (
    samsung: SamsungExportSettings,
    transforms: TransformSettings,
  ): Promise<SamsungPlan> => invoke('studio_plan_samsung', { samsung, transforms }),
  export: (kind: ExportKind, output: string): Promise<ExportResult> =>
    invoke('studio_export', { kind, output }),
  ffmpeg: (): Promise<FfmpegInfo> => invoke('studio_ffmpeg'),
};
