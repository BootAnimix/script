//! Tauri 2 shell for BootAnimix Studio.
//!
//! This crate owns the desktop window and the IPC surface. All real work is
//! delegated to `bootanimix-core` through the `bootanimix-gui` session, so the
//! studio runs the same code paths as the CLI and TUI.
//!
//! Command names and argument names are a contract with
//! `apps/gui/src/lib/bridge.ts`. Every command is `async`: Tauri runs plain
//! commands on the main thread, where decoding a project would freeze the
//! window.

use bootanimix_core::{
    FfmpegInfo, ImportOptions, ProjectManifest, SamsungExportSettings, SamsungPlan,
    TransformSettings,
};
use bootanimix_gui_lib::{
    ExportKind, ExportResult, PreviewOptions, SourceInfo, Studio, WorkspaceSnapshot,
};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use tauri::{Manager, State};

type Session<'a> = State<'a, Studio>;
type Snapshot = Result<WorkspaceSnapshot, String>;

/// Turn a panic into an error. Otherwise the IPC call would never be answered
/// and the interface would wait for it forever.
fn guarded<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err("Something went wrong inside the app. Please try again.".into()))
}

#[tauri::command(async)]
fn studio_snapshot(studio: Session<'_>, preview: PreviewOptions) -> Snapshot {
    guarded(|| studio.snapshot(preview))
}

#[tauri::command(async)]
fn studio_open(studio: Session<'_>, path: PathBuf) -> Snapshot {
    guarded(|| studio.open_project(&path))
}

#[tauri::command(async)]
fn studio_close(studio: Session<'_>) -> Snapshot {
    guarded(|| studio.close_project())
}

/// Create the sample in the app's own data folder and open it.
#[tauri::command(async)]
fn studio_open_sample(app: tauri::AppHandle, studio: Session<'_>) -> Snapshot {
    guarded(|| {
        let data = app.path().app_local_data_dir().map_err(|e| e.to_string())?;
        studio.open_sample(&data.join("Sample animation"))
    })
}

#[tauri::command(async)]
fn studio_inspect_source(studio: Session<'_>, path: PathBuf) -> Result<SourceInfo, String> {
    guarded(|| studio.inspect_source(&path))
}

#[tauri::command(async)]
fn studio_destination_holds_project(studio: Session<'_>, path: PathBuf) -> bool {
    studio.destination_holds_project(&path)
}

/// Join a folder and a project name with the platform's separator.
#[tauri::command(async)]
fn studio_join_path(parent: PathBuf, name: String) -> String {
    parent.join(name).display().to_string()
}

#[tauri::command(async)]
fn studio_import(
    studio: Session<'_>,
    source: PathBuf,
    destination: PathBuf,
    options: ImportOptions,
) -> Snapshot {
    guarded(|| studio.import(&source, &destination, &options))
}

#[tauri::command(async)]
fn studio_save(studio: Session<'_>, preview: PreviewOptions) -> Snapshot {
    guarded(|| studio.save(preview))
}

#[tauri::command(async)]
fn studio_replace_manifest(
    studio: Session<'_>,
    manifest: ProjectManifest,
    label: String,
    preview: PreviewOptions,
) -> Snapshot {
    guarded(|| studio.replace_manifest(manifest, &label, preview))
}

#[tauri::command(async)]
fn studio_undo(studio: Session<'_>, preview: PreviewOptions) -> Snapshot {
    guarded(|| studio.undo(preview))
}

#[tauri::command(async)]
fn studio_redo(studio: Session<'_>, preview: PreviewOptions) -> Snapshot {
    guarded(|| studio.redo(preview))
}

#[tauri::command(async)]
fn studio_add_frames(
    studio: Session<'_>,
    part: String,
    files: Vec<PathBuf>,
    insert_at: Option<usize>,
    preview: PreviewOptions,
) -> Snapshot {
    guarded(|| studio.add_frames(&part, &files, insert_at, preview))
}

#[tauri::command(async)]
fn studio_set_audio(
    studio: Session<'_>,
    part: String,
    file: PathBuf,
    preview: PreviewOptions,
) -> Snapshot {
    guarded(|| studio.set_audio(&part, &file, preview))
}

/// Image bytes, sent as a raw body instead of a JSON array of numbers.
#[tauri::command(async)]
fn studio_read_frame(
    studio: Session<'_>,
    relative_path: String,
) -> Result<tauri::ipc::Response, String> {
    guarded(|| studio.read_frame(&relative_path)).map(tauri::ipc::Response::new)
}

#[tauri::command(async)]
fn studio_suggest_output(studio: Session<'_>, kind: ExportKind) -> Result<String, String> {
    guarded(|| studio.suggest_output(kind))
}

#[tauri::command(async)]
fn studio_plan_samsung(
    studio: Session<'_>,
    samsung: SamsungExportSettings,
    transforms: TransformSettings,
) -> Result<SamsungPlan, String> {
    guarded(|| studio.plan_samsung(samsung, transforms))
}

#[tauri::command(async)]
fn studio_export(
    studio: Session<'_>,
    kind: ExportKind,
    output: PathBuf,
) -> Result<ExportResult, String> {
    guarded(|| studio.export(kind, &output))
}

#[tauri::command(async)]
fn studio_ffmpeg(studio: Session<'_>) -> FfmpegInfo {
    studio.ffmpeg()
}

/// Build and run the desktop studio.
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Studio::default())
        .invoke_handler(tauri::generate_handler![
            studio_snapshot,
            studio_open,
            studio_close,
            studio_open_sample,
            studio_inspect_source,
            studio_destination_holds_project,
            studio_join_path,
            studio_import,
            studio_save,
            studio_replace_manifest,
            studio_undo,
            studio_redo,
            studio_add_frames,
            studio_set_audio,
            studio_read_frame,
            studio_suggest_output,
            studio_plan_samsung,
            studio_export,
            studio_ffmpeg
        ])
        .run(tauri::generate_context!())
        .expect("error while running BootAnimix Studio");
}
