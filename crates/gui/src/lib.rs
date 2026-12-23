//! Studio session: everything the desktop app can do, without any Tauri types.
//!
//! [`Studio`] is shared between IPC calls that run on different threads. The
//! session lock is only held to read or swap state; decoding, importing, and
//! building always work on a copy, so the interface stays responsive.

use bootanimix_core::{
    add_frames_to_part, build_playback_schedule, build_project_to_archive, create_sample_project,
    detect_ffmpeg, export_magisk_module, export_preview_video_with_ffmpeg, export_samsung_module,
    holds_project, import_to_project, is_frame_file_name, plan_samsung_export, set_part_audio,
    validate_project_cached, AnimationDescriptor, BuildReport, CoreError, EditableProjectSession,
    FfmpegInfo, ImportOptions, MagiskExportReport, MagiskExportSettings, PlaybackSchedule,
    ProjectManifest, SamsungExportReport, SamsungExportSettings, SamsungPlan, ScheduleOptions,
    SourceKind, TransformSettings, ValidationCache, ValidationReport, CURRENT_SCHEMA_VERSION,
    MANIFEST_FILE_NAME,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Longest stretch of timeline sent to the interface: a minute at 60 fps.
const PREVIEW_TICKS: usize = 3600;
/// How often an endless part plays before the preview pretends boot finished.
const PREVIEW_LOOPS: u32 = 2;
const MAX_FRAME_BYTES: u64 = 64 * 1024 * 1024;

/// What the timeline should show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PreviewOptions {
    /// Show only this part (index into `descriptor.parts`).
    pub selected_part: Option<usize>,
    /// Simulate Android finishing boot at this tick.
    pub boot_exit_tick: Option<usize>,
}

impl PreviewOptions {
    fn schedule_options(self) -> ScheduleOptions {
        ScheduleOptions {
            max_window_ticks: PREVIEW_TICKS,
            selected_part_only: self.selected_part,
            simulated_boot_exit_tick: self.boot_exit_tick.filter(|_| self.selected_part.is_none()),
            infinite_loop_limit: Some(PREVIEW_LOOPS),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    /// `None` while no project is open.
    pub project_dir: Option<String>,
    pub manifest: ProjectManifest,
    pub validation: ValidationReport,
    pub schedule: PlaybackSchedule,
    pub undo_label: Option<String>,
    pub redo_label: Option<String>,
    pub dirty: bool,
}

/// What the import dialog needs to know about a picked or dropped path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceInfo {
    /// Already a project; open it instead of importing.
    Project { path: String },
    Import {
        path: String,
        source: SourceKind,
        suggested_name: String,
        suggested_parent: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportKind {
    Bootanimation,
    Magisk,
    Samsung,
    Video,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExportResult {
    Bootanimation { report: BuildReport },
    Magisk { report: MagiskExportReport },
    Samsung { report: SamsungExportReport },
    Video { output_path: String, seconds: f64 },
}

struct Session {
    project_dir: Option<PathBuf>,
    editor: EditableProjectSession,
}

pub struct Studio {
    session: Mutex<Session>,
    cache: Mutex<ValidationCache>,
}

impl Default for Studio {
    fn default() -> Self {
        Self {
            session: Mutex::new(blank_session()),
            cache: Mutex::default(),
        }
    }
}

/// The studio starts with no project: no parts, no frames, nothing invented.
fn blank_session() -> Session {
    Session {
        project_dir: None,
        editor: EditableProjectSession::new(ProjectManifest {
            schema_version: CURRENT_SCHEMA_VERSION,
            name: "untitled".to_string(),
            descriptor: AnimationDescriptor {
                width: 1080,
                height: 2400,
                fps: 30,
                show_progress: false,
                dynamic_colors: None,
                parts: Vec::new(),
                preserved_directives: Vec::new(),
            },
            parts: Vec::new(),
            transforms: TransformSettings::default(),
            magisk: MagiskExportSettings::default(),
            samsung: SamsungExportSettings::default(),
            source_archive: None,
            import_warnings: Vec::new(),
        }),
    }
}

/// The message alone. Prefixes such as "pipeline error:" mean nothing to users.
fn message(err: CoreError) -> String {
    match err {
        CoreError::InvalidDescriptor(text)
        | CoreError::FrameOrder(text)
        | CoreError::Manifest(text)
        | CoreError::Archive(text)
        | CoreError::Pipeline(text)
        | CoreError::Qmg(text) => text,
        other => other.to_string(),
    }
}

const NO_PROJECT: &str = "No project is open.";

impl Studio {
    /// A panic elsewhere must not lock the user out of saving their work.
    fn session(&self) -> MutexGuard<'_, Session> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open_files(&self) -> Result<(ProjectManifest, PathBuf), String> {
        let session = self.session();
        let dir = session.project_dir.clone().ok_or(NO_PROJECT)?;
        Ok((session.editor.current().clone(), dir))
    }

    pub fn snapshot(&self, preview: PreviewOptions) -> Result<WorkspaceSnapshot, String> {
        let (manifest, project_dir, undo_label, redo_label, dirty) = {
            let session = self.session();
            (
                session.editor.current().clone(),
                session.project_dir.clone(),
                session.editor.undo_label().map(str::to_string),
                session.editor.redo_label().map(str::to_string),
                session.editor.is_dirty(),
            )
        };
        let validation = {
            let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            let dir = project_dir.as_deref().unwrap_or(Path::new(""));
            validate_project_cached(&manifest, dir, &mut cache).map_err(message)?
        };
        Ok(WorkspaceSnapshot {
            schedule: build_playback_schedule(&manifest, preview.schedule_options()),
            project_dir: project_dir.map(|p| p.display().to_string()),
            manifest,
            validation,
            undo_label,
            redo_label,
            dirty,
        })
    }

    fn install(
        &self,
        manifest: ProjectManifest,
        dir: PathBuf,
    ) -> Result<WorkspaceSnapshot, String> {
        *self.session() = Session {
            project_dir: Some(dir),
            editor: EditableProjectSession::new(manifest),
        };
        self.snapshot(PreviewOptions::default())
    }

    // --------------------------------------------------------------- projects

    /// Open a project folder, or the manifest file inside it.
    pub fn open_project(&self, path: &Path) -> Result<WorkspaceSnapshot, String> {
        let (manifest, dir) = ProjectManifest::load_project(path).map_err(message)?;
        self.install(
            manifest,
            std::path::absolute(dir).map_err(|e| e.to_string())?,
        )
    }

    pub fn close_project(&self) -> Result<WorkspaceSnapshot, String> {
        *self.session() = blank_session();
        self.snapshot(PreviewOptions::default())
    }

    /// Open an untouched sample project.
    ///
    /// It lives in `dir`. If the user has changed that one, it is theirs now,
    /// and a fresh sample goes into a numbered folder next to it.
    pub fn open_sample(&self, dir: &Path) -> Result<WorkspaceSnapshot, String> {
        let scratch = tempfile::tempdir().map_err(|e| e.to_string())?;
        let original = create_sample_project(&scratch.path().join("sample")).map_err(message)?;
        for number in 1u32.. {
            let candidate = match number {
                1 => dir.to_path_buf(),
                _ => PathBuf::from(format!("{} {number}", dir.display())),
            };
            if !holds_project(&candidate) {
                let manifest = create_sample_project(&candidate).map_err(message)?;
                return self.install(manifest, candidate);
            }
            let existing = ProjectManifest::load_project(&candidate);
            if existing.is_ok_and(|(manifest, _)| manifest == original) {
                return self.install(original, candidate);
            }
        }
        unreachable!("some numbered folder is free")
    }

    /// Classify something the user picked or dropped onto the window.
    pub fn inspect_source(&self, path: &Path) -> Result<SourceInfo, String> {
        if !path.exists() {
            return Err(format!("'{}' no longer exists.", path.display()));
        }
        let text = path.display().to_string();
        let is_manifest = path.file_name().is_some_and(|n| n == MANIFEST_FILE_NAME);
        if is_manifest || path.join(MANIFEST_FILE_NAME).is_file() {
            return Ok(SourceInfo::Project { path: text });
        }
        // A single dropped frame stands for the sequence it belongs to.
        let is_frame = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_frame_file_name);
        let source = match path.parent() {
            Some(folder) if path.is_file() && is_frame => folder,
            _ => path,
        };
        let name = if source.is_dir() {
            source.file_name()
        } else {
            source.file_stem()
        };
        Ok(SourceInfo::Import {
            path: source.display().to_string(),
            source: SourceKind::detect(source),
            suggested_name: format!(
                "{} project",
                name.and_then(|n| n.to_str()).unwrap_or("boot animation")
            ),
            suggested_parent: source
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
        })
    }

    pub fn destination_holds_project(&self, dir: &Path) -> bool {
        holds_project(dir)
    }

    /// Import `source` into `project_dir` and open the result.
    pub fn import(
        &self,
        source: &Path,
        project_dir: &Path,
        options: &ImportOptions,
    ) -> Result<WorkspaceSnapshot, String> {
        if !project_dir.is_absolute() {
            return Err("Choose a destination folder first.".to_string());
        }
        // Normalized, so one folder is always spelled the same way.
        let project_dir = std::path::absolute(project_dir).map_err(|e| e.to_string())?;
        let manifest = import_to_project(source, &project_dir, options).map_err(message)?;
        self.install(manifest, project_dir)
    }

    pub fn save(&self, preview: PreviewOptions) -> Result<WorkspaceSnapshot, String> {
        {
            let mut session = self.session();
            let dir = session.project_dir.clone().ok_or(NO_PROJECT)?;
            session
                .editor
                .current()
                .save_to_file(&dir.join(MANIFEST_FILE_NAME))
                .map_err(message)?;
            session.editor.mark_saved();
        }
        self.snapshot(preview)
    }

    // ---------------------------------------------------------------- editing

    /// Replace the manifest as one undoable step.
    pub fn replace_manifest(
        &self,
        manifest: ProjectManifest,
        label: &str,
        preview: PreviewOptions,
    ) -> Result<WorkspaceSnapshot, String> {
        {
            let mut session = self.session();
            if session.project_dir.is_none() {
                return Err(NO_PROJECT.to_string());
            }
            session
                .editor
                .edit(label, |current| {
                    *current = manifest;
                    Ok(())
                })
                .map_err(message)?;
        }
        self.snapshot(preview)
    }

    pub fn undo(&self, preview: PreviewOptions) -> Result<WorkspaceSnapshot, String> {
        self.session().editor.undo();
        self.snapshot(preview)
    }

    pub fn redo(&self, preview: PreviewOptions) -> Result<WorkspaceSnapshot, String> {
        self.session().editor.redo();
        self.snapshot(preview)
    }

    /// Copy images into a part, after `insert_at` existing frames.
    pub fn add_frames(
        &self,
        part: &str,
        files: &[PathBuf],
        insert_at: Option<usize>,
        preview: PreviewOptions,
    ) -> Result<WorkspaceSnapshot, String> {
        let (mut manifest, dir) = self.open_files()?;
        let added =
            add_frames_to_part(&mut manifest, &dir, part, files, insert_at).map_err(message)?;
        let plural = if added == 1 { "" } else { "s" };
        let label = format!("Add {added} frame{plural} to '{part}'");
        self.replace_manifest(manifest, &label, preview)
    }

    /// Use a WAV file as the boot sound of a part.
    pub fn set_audio(
        &self,
        part: &str,
        file: &Path,
        preview: PreviewOptions,
    ) -> Result<WorkspaceSnapshot, String> {
        let (mut manifest, dir) = self.open_files()?;
        set_part_audio(&mut manifest, &dir, part, file).map_err(message)?;
        self.replace_manifest(manifest, &format!("Add sound to '{part}'"), preview)
    }

    /// Raw bytes of one project image, for display.
    pub fn read_frame(&self, relative_path: &str) -> Result<Vec<u8>, String> {
        let dir = self.session().project_dir.clone().ok_or(NO_PROJECT)?;
        let path = ProjectManifest::resolve_asset_path(&dir, relative_path).map_err(message)?;
        let is_image = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_frame_file_name);
        if !is_image {
            return Err(format!("'{relative_path}' is not a frame image."));
        }
        let size = std::fs::metadata(&path)
            .map_err(|e| format!("'{relative_path}': {e}"))?
            .len();
        if size > MAX_FRAME_BYTES {
            return Err(format!("'{relative_path}' is too large to display."));
        }
        std::fs::read(&path).map_err(|e| format!("'{relative_path}': {e}"))
    }

    // -------------------------------------------------------------- exporting

    /// Default place for an export: a `dist` folder inside the project.
    pub fn suggest_output(&self, kind: ExportKind) -> Result<String, String> {
        let (manifest, dir) = self.open_files()?;
        let name = match kind {
            ExportKind::Bootanimation => "bootanimation.zip".to_string(),
            ExportKind::Magisk => format!("{}.zip", manifest.magisk.module_id.trim()),
            ExportKind::Samsung => format!("{}-samsung.zip", manifest.magisk.module_id.trim()),
            ExportKind::Video => "preview.mp4".to_string(),
        };
        Ok(dir.join("dist").join(name).display().to_string())
    }

    /// What a Samsung phone would show with settings that are not stored yet.
    pub fn plan_samsung(
        &self,
        samsung: SamsungExportSettings,
        transforms: TransformSettings,
    ) -> Result<SamsungPlan, String> {
        let (mut manifest, _) = self.open_files()?;
        manifest.samsung = samsung;
        manifest.transforms = transforms;
        plan_samsung_export(&manifest).map_err(message)
    }

    /// Export the current state of the project, including unsaved edits.
    pub fn export(&self, kind: ExportKind, output: &Path) -> Result<ExportResult, String> {
        let (manifest, dir) = self.open_files()?;
        if output.as_os_str().is_empty() {
            return Err("Choose where to write the file first.".to_string());
        }
        // The app's working directory is arbitrary; the project is not.
        let output = dir.join(output);
        match kind {
            ExportKind::Bootanimation => build_project_to_archive(&manifest, &dir, &output)
                .map(|report| ExportResult::Bootanimation { report }),
            ExportKind::Magisk => export_magisk_module(&manifest, &dir, &output)
                .map(|report| ExportResult::Magisk { report }),
            ExportKind::Samsung => export_samsung_module(&manifest, &dir, &output)
                .map(|report| ExportResult::Samsung { report }),
            ExportKind::Video => {
                let options = PreviewOptions::default().schedule_options();
                export_preview_video_with_ffmpeg(&manifest, &dir, &output, options, None).map(
                    |schedule| ExportResult::Video {
                        output_path: output.display().to_string(),
                        seconds: schedule.frames.len() as f64 / schedule.fps as f64,
                    },
                )
            }
        }
        .map_err(message)
    }

    pub fn ffmpeg(&self) -> FfmpegInfo {
        detect_ffmpeg(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bootanimix_core::{encode_solid_png, ExistingProject, RepeatCount, ValidationOutcome};

    const ALL: PreviewOptions = PreviewOptions {
        selected_part: None,
        boot_exit_tick: None,
    };

    fn sample() -> (tempfile::TempDir, Studio, WorkspaceSnapshot) {
        let dir = tempfile::tempdir().unwrap();
        let studio = Studio::default();
        let snapshot = studio.open_sample(&dir.path().join("sample")).unwrap();
        (dir, studio, snapshot)
    }

    #[test]
    fn starts_and_closes_without_a_project() {
        let (_dir, studio, opened) = sample();
        assert!(opened.project_dir.is_some());
        for snapshot in [
            Studio::default().snapshot(ALL).unwrap(),
            studio.close_project().unwrap(),
        ] {
            assert_eq!(snapshot.project_dir, None);
            assert!(snapshot.manifest.parts.is_empty());
            assert!(snapshot.schedule.frames.is_empty());
            assert!(!snapshot.dirty);
        }
        assert!(studio.save(ALL).is_err());
        assert!(studio.suggest_output(ExportKind::Video).is_err());
        let manifest = opened.manifest;
        assert!(studio.replace_manifest(manifest, "x", ALL).is_err());
    }

    #[test]
    fn consecutive_edits_accumulate_and_undo_one_by_one() {
        let (_dir, studio, snapshot) = sample();
        let mut manifest = snapshot.manifest;
        manifest.descriptor.fps = 60;
        let first = studio.replace_manifest(manifest, "Set fps", ALL).unwrap();
        let mut manifest = first.manifest;
        manifest.descriptor.show_progress = true;
        let second = studio.replace_manifest(manifest, "Progress", ALL).unwrap();
        assert_eq!(second.manifest.descriptor.fps, 60);
        assert_eq!(second.undo_label.as_deref(), Some("Progress"));
        assert!(second.dirty);

        let undone = studio.undo(ALL).unwrap();
        assert!(!undone.manifest.descriptor.show_progress);
        assert_eq!(undone.manifest.descriptor.fps, 60);
        let undone = studio.undo(ALL).unwrap();
        assert!(!undone.dirty);
        assert_eq!(undone.undo_label, None);
        assert_eq!(studio.redo(ALL).unwrap().manifest.descriptor.fps, 60);
    }

    #[test]
    fn save_survives_reopening() {
        let (_dir, studio, snapshot) = sample();
        let dir = PathBuf::from(snapshot.project_dir.unwrap());
        let mut manifest = snapshot.manifest;
        manifest.descriptor.parts[0].repeat = RepeatCount::Finite(3);
        studio.replace_manifest(manifest, "Repeat", ALL).unwrap();
        assert!(!studio.save(ALL).unwrap().dirty);
        let reopened = Studio::default().open_project(&dir).unwrap();
        assert_eq!(
            reopened.manifest.descriptor.parts[0].repeat,
            RepeatCount::Finite(3)
        );
    }

    #[test]
    fn an_edited_sample_is_never_replaced() {
        let (dir, studio, snapshot) = sample();
        let path = dir.path().join("sample");
        assert_eq!(
            studio.open_sample(&path).unwrap().project_dir,
            snapshot.project_dir
        );

        let mut manifest = snapshot.manifest.clone();
        manifest.descriptor.fps = 60;
        studio.replace_manifest(manifest, "Speed", ALL).unwrap();
        studio.save(ALL).unwrap();

        let fresh = studio.open_sample(&path).unwrap();
        assert_ne!(fresh.project_dir, snapshot.project_dir);
        assert_eq!(fresh.manifest, snapshot.manifest);
        let edited = studio.open_project(&path).unwrap();
        assert_eq!(edited.manifest.descriptor.fps, 60);
    }

    #[test]
    fn preview_reaches_the_outro_and_can_simulate_boot() {
        let (_dir, studio, snapshot) = sample();
        // 24 intro + 2 x 36 loop frames, then boot "finishes".
        assert_eq!(snapshot.schedule.boot_exit_tick, Some(96));
        assert_eq!(snapshot.schedule.frames.last().unwrap().part_name, "part2");

        let early = studio
            .snapshot(PreviewOptions {
                boot_exit_tick: Some(10),
                ..ALL
            })
            .unwrap();
        assert_eq!(early.schedule.frames[10].part_name, "part2");

        let only_loop = studio
            .snapshot(PreviewOptions {
                selected_part: Some(1),
                boot_exit_tick: Some(10),
            })
            .unwrap();
        assert_eq!(only_loop.schedule.frames.len(), 72);
    }

    #[test]
    fn frames_are_added_undoably_and_only_images_are_readable() {
        let (dir, studio, snapshot) = sample();
        let new = dir.path().join("extra.png");
        std::fs::write(&new, encode_solid_png(360, 780, [1, 2, 3, 255]).unwrap()).unwrap();
        let after = studio
            .add_frames("part0", std::slice::from_ref(&new), Some(0), ALL)
            .unwrap();
        let path = after.manifest.parts[0].frames[0].relative_path.clone();
        assert_eq!(
            studio.read_frame(&path).unwrap(),
            std::fs::read(&new).unwrap()
        );
        assert_eq!(studio.undo(ALL).unwrap().manifest, snapshot.manifest);

        for bad in ["../extra.png", "project.bootanimix.json", "assets/none.png"] {
            assert!(studio.read_frame(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn boot_sounds_must_be_wav_files() {
        let (dir, studio, snapshot) = sample();
        let sound = dir.path().join("chime.wav");
        std::fs::write(&sound, b"ID3 not a wav file").unwrap();
        assert!(studio.set_audio("part0", &sound, ALL).is_err());
        std::fs::write(&sound, b"RIFF\x24\0\0\0WAVEfmt ").unwrap();
        studio.set_audio("part0", &sound, ALL).unwrap();
        let again = studio.set_audio("part0", &sound, ALL).unwrap();
        let path = again.manifest.parts[0].audio_relative_path.clone().unwrap();
        assert_eq!(path, "assets/part0/audio_2.wav");
        let project = PathBuf::from(snapshot.project_dir.unwrap());
        assert!(project.join(path).is_file());
    }

    #[test]
    fn sources_are_classified_for_the_import_dialog() {
        let (dir, studio, snapshot) = sample();
        let project = PathBuf::from(snapshot.project_dir.unwrap());
        assert!(matches!(
            studio.inspect_source(&project).unwrap(),
            SourceInfo::Project { .. }
        ));
        assert!(matches!(
            studio
                .inspect_source(&project.join(MANIFEST_FILE_NAME))
                .unwrap(),
            SourceInfo::Project { .. }
        ));
        let frame = project.join("assets/part0/00000.png");
        match studio.inspect_source(&frame).unwrap() {
            SourceInfo::Import { path, source, .. } => {
                assert_eq!(source, SourceKind::Folder);
                assert!(path.ends_with("part0"));
            }
            other => panic!("{other:?}"),
        }
        assert!(studio.inspect_source(&dir.path().join("gone")).is_err());

        let target = dir.path().join("copy");
        let options = ImportOptions::default();
        let source = frame.parent().unwrap();
        studio.import(source, &target, &options).unwrap();
        assert!(studio.destination_holds_project(&target));
        assert!(studio.import(source, &target, &options).is_err());
        let replace = ImportOptions {
            existing: ExistingProject::Replace,
            ..options
        };
        studio.import(source, &target, &replace).unwrap();
        assert!(studio
            .import(source, Path::new("relative"), &replace)
            .is_err());
    }

    #[test]
    fn a_samsung_plan_shows_choices_before_they_are_stored() {
        let (_dir, studio, snapshot) = sample();
        let mut settings = snapshot.manifest.samsung.clone();
        let transforms = snapshot.manifest.transforms.clone();
        let plan = studio.plan_samsung(settings.clone(), transforms.clone());
        assert_eq!(plan.unwrap().clips.len(), 2);

        settings.fps = 24;
        settings.shutdown_part = Some("part2".to_string());
        let plan = studio.plan_samsung(settings.clone(), transforms.clone());
        let plan = plan.unwrap();
        assert_eq!((plan.fps, plan.clips.len()), (24, 3));
        assert!(!plan.notes.iter().any(|note| note.contains("Left out")));
        let manifest = studio.snapshot(ALL).unwrap().manifest;
        assert_eq!(manifest.samsung, snapshot.manifest.samsung, "still a draft");

        settings.fps = 0;
        let problem = studio.plan_samsung(settings, transforms).unwrap_err();
        assert!(problem.starts_with("Choose between"), "{problem}");
    }

    #[test]
    fn exports_land_inside_the_project_by_default() {
        let (_dir, studio, snapshot) = sample();
        assert_eq!(snapshot.validation.outcome, ValidationOutcome::Valid);
        for kind in [
            ExportKind::Bootanimation,
            ExportKind::Magisk,
            ExportKind::Samsung,
        ] {
            let output = PathBuf::from(studio.suggest_output(kind).unwrap());
            studio.export(kind, &output).unwrap();
            assert!(output.is_file());
        }
        // A relative path must not depend on the working directory.
        studio
            .export(ExportKind::Bootanimation, Path::new("here.zip"))
            .unwrap();
        let dir = PathBuf::from(snapshot.project_dir.unwrap());
        assert!(dir.join("here.zip").is_file());
        assert!(studio
            .export(ExportKind::Bootanimation, Path::new(""))
            .is_err());
    }
}
