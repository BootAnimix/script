pub mod archive;
pub mod descriptor;
pub mod editor;
pub mod error;
pub mod ffmpeg;
pub mod frames;
pub mod import;
pub mod magisk;
pub mod manifest;
pub mod model;
pub mod pipeline;
pub mod playback;
pub mod qmg;
pub mod sample;
pub mod samsung;
pub mod transform;
mod util;
pub mod validator;

pub use archive::{
    inspect_inner_animation, inspect_zip_file, inspect_zip_reader, is_safe_archive_entry_path,
    safe_extract_zip, write_stored_bootanimation_zip, ArchiveBuildEntry, ArchiveContent,
    ArchiveEntryInfo, ArchiveInspection,
};
pub use descriptor::{
    lint_descriptor_text, parse_descriptor, parse_descriptor_lenient, serialize_descriptor,
    validate_part_name, DescriptorLint,
};
pub use editor::{EditableProjectSession, HistoryEntry};
pub use error::CoreError;
pub use ffmpeg::{detect_ffmpeg, FfmpegInfo};
pub use frames::{
    is_frame_file_name, normalized_frame_name, order_frame_names, scan_directory_frames,
    FrameFormat, FrameSequenceReport, OrderedFrame,
};
pub use image::RgbaImage;
pub use import::{
    add_frames_to_part, holds_project, import_archive_to_project, import_frame_sequence_dir,
    import_to_project, set_part_audio, ExistingProject, ImportOptions, SourceKind,
};
pub use magisk::{
    export_magisk_module, format_module_prop, validate_magisk_settings, MagiskExportReport,
};
pub use manifest::{
    ensure_safe_relative_path, FrameAssetRef, MagiskExportSettings, ProjectManifest, ProjectPart,
    ResizeMode, SamsungExportSettings, TransformSettings, CURRENT_SCHEMA_VERSION,
    MANIFEST_FILE_NAME,
};
pub use model::*;
pub use pipeline::{build_project_to_archive, BuildReport};
pub use playback::{
    build_playback_schedule, export_preview_video_with_ffmpeg, render_frame, PlaybackSchedule,
    ScheduleOptions, ScheduledFrame,
};
pub use qmg::{inspect_qmg_file, is_qmg_file_name, QmgInfo, QmgInspection, MAX_QMG_SIDE};
pub use sample::create_sample_project;
pub use samsung::{
    export_samsung_files, export_samsung_module, plan_samsung_export, SamsungClip, SamsungClipRole,
    SamsungExportReport, SamsungPlan, MAX_SAMSUNG_FPS, SAMSUNG_INTRO_FILE, SAMSUNG_LOOP_FILE,
    SAMSUNG_SHUTDOWN_FILE,
};
pub use transform::{compute_trimmed_subimage, scale_to};
pub use validator::{
    encode_solid_png, validate_archive_file, validate_file, validate_project,
    validate_project_cached, Diagnostic, DiagnosticSeverity, PerformanceSummary, ValidationCache,
    ValidationOutcome, ValidationReport, MAX_DIMENSION, MAX_FPS,
};
