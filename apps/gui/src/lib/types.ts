/**
 * Shapes exchanged with the Rust backend. They mirror the serde types in
 * `bootanimix-core` and `bootanimix-gui`; change both sides together.
 */

export interface RgbColor {
  r: number;
  g: number;
  b: number;
}

export type RepeatCount = { kind: 'infinite' } | { kind: 'finite'; count: number };

export type PlaybackMode =
  | { mode: 'play_interruptible' }
  | { mode: 'play_to_completion' }
  | { mode: 'fade_out'; fade_frames: number }
  | { mode: 'system_fallback' };

export type ClockCoord = 'center' | 'neg_zero' | { offset: number };

export interface TrimRect {
  width: number;
  height: number;
  x: number;
  y: number;
}

export interface PartDeclaration {
  mode: PlaybackMode;
  repeat: RepeatCount;
  pause_frames: number;
  path: string;
  background_color: RgbColor | null;
  clock: { x: ClockCoord | null; y: ClockCoord } | null;
}

export interface DynamicColors {
  part_path: string;
  start_colors: [RgbColor, RgbColor, RgbColor, RgbColor];
  transition_start: number | null;
  transition_end: number | null;
}

export interface AnimationDescriptor {
  width: number;
  height: number;
  fps: number;
  show_progress: boolean;
  dynamic_colors: DynamicColors | null;
  parts: PartDeclaration[];
  preserved_directives: { line_number: number; raw_line: string }[];
}

export interface FrameAssetRef {
  relative_path: string;
  trim: TrimRect | null;
}

export interface ProjectPart {
  name: string;
  frames: FrameAssetRef[];
  audio_relative_path: string | null;
}

export type ResizeMode = 'stretch' | 'contain' | 'crop';
export type FrameFormat = 'png' | 'jpeg';

export interface TransformSettings {
  resize: [number, number, ResizeMode] | null;
  flatten_alpha_to: RgbColor | null;
  convert_format: FrameFormat | null;
  target_fps: number | null;
  lossless_optimize_png: boolean;
  generate_trim_txt: boolean;
}

export interface MagiskExportSettings {
  module_id: string;
  module_name: string;
  version: string;
  version_code: number;
  author: string;
  description: string;
  target_path: string;
}

export interface SamsungExportSettings {
  fps: number;
  smooth_gradients: boolean;
  /** `null` keeps the phone's own animation. */
  shutdown_part: string | null;
}

export interface ProjectManifest {
  schema_version: number;
  name: string;
  descriptor: AnimationDescriptor;
  /** Assets by part name. Not index-aligned with `descriptor.parts`. */
  parts: ProjectPart[];
  transforms: TransformSettings;
  magisk: MagiskExportSettings;
  samsung: SamsungExportSettings;
  source_archive: string | null;
  import_warnings: string[];
}

export interface Diagnostic {
  code: string;
  severity: 'info' | 'warning' | 'error';
  message: string;
  file_or_part: string | null;
  line: number | null;
  remediation: string;
  blocks_export: boolean;
}

export interface ValidationReport {
  outcome: 'valid' | 'valid_with_warnings' | 'invalid';
  diagnostics: Diagnostic[];
  performance: {
    total_frames: number;
    total_image_bytes: number;
    archive_size_bytes: number;
    per_part_frames: Record<string, number>;
    finite_duration_seconds: number | null;
    has_infinite_loop: boolean;
  };
}

export interface ScheduledFrame {
  timeline_tick: number;
  timestamp_seconds: number;
  /** Index into `descriptor.parts`. */
  part_index: number;
  part_name: string;
  loop_iteration: number;
  frame_index_in_part: number;
  relative_path: string;
  is_pause_hold: boolean;
  fade_opacity: number;
  background_color: RgbColor;
  trim: TrimRect | null;
}

export interface PlaybackSchedule {
  width: number;
  height: number;
  fps: number;
  is_infinite: boolean;
  finite_duration_seconds: number | null;
  window_capped: boolean;
  boot_exit_tick: number | null;
  frames: ScheduledFrame[];
  fidelity_warnings: string[];
}

export interface PreviewOptions {
  selectedPart: number | null;
  bootExitTick: number | null;
}

export interface WorkspaceSnapshot {
  project_dir: string | null;
  manifest: ProjectManifest;
  validation: ValidationReport;
  schedule: PlaybackSchedule;
  undo_label: string | null;
  redo_label: string | null;
  dirty: boolean;
}

export type SourceKind = 'folder' | 'archive' | 'video' | 'samsung';

export type SourceInfo =
  | { kind: 'project'; path: string }
  | {
      kind: 'import';
      path: string;
      source: SourceKind;
      suggested_name: string;
      suggested_parent: string;
    };

export interface ImportOptions {
  fps: number | null;
  dimensions: [number, number] | null;
  start_seconds: number | null;
  end_seconds: number | null;
  existing: 'refuse' | 'replace';
}

export type ExportKind = 'bootanimation' | 'magisk' | 'samsung' | 'video';

export interface BuildReport {
  output_path: string;
  output_size_bytes: number;
  original_image_bytes: number;
  final_image_bytes: number;
  frame_count: number;
  part_count: number;
  width: number;
  height: number;
  fps: number;
  transformations_applied: string[];
  validation: ValidationReport;
}

export interface SamsungPlan {
  width: number;
  height: number;
  fps: number;
  clips: {
    role: 'intro' | 'loop' | 'shutdown';
    file_name: string;
    parts: string[];
    frame_count: number;
    seconds: number;
    /** All frames show the same picture. */
    still: boolean;
    /** `null` until the file is written. */
    bytes: number | null;
  }[];
  notes: string[];
}

export type ExportResult =
  | { kind: 'bootanimation'; report: BuildReport }
  | {
      kind: 'magisk';
      report: {
        module_zip_path: string;
        module_zip_size_bytes: number;
        module_id: string;
        target_overlay_path: string;
        inner_build_report: BuildReport;
        install_instructions: string[];
      };
    }
  | {
      kind: 'samsung';
      report: {
        module_zip_path: string;
        module_zip_size_bytes: number;
        module_id: string;
        plan: SamsungPlan;
        install_instructions: string[];
      };
    }
  | { kind: 'video'; output_path: string; seconds: number };

export interface FfmpegInfo {
  available: boolean;
  binary_path: string;
  version_line: string | null;
}
