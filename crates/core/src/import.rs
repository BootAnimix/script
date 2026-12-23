//! Turning frame folders, archives, videos, and Samsung animations into
//! editable projects.
//!
//! Every importer fills a staging directory first and swaps it in at the end,
//! so a failed import leaves nothing behind and a repeated import never mixes
//! old frames with new ones.

mod samsung;

use crate::archive::{extract_inner_animation, inspect_zip_file, safe_extract_zip, ArchiveContent};
use crate::descriptor::{parse_descriptor_lenient, validate_part_name};
use crate::error::CoreError;
use crate::ffmpeg::{detect_ffmpeg, ffmpeg_command};
use crate::frames::{
    is_frame_file_name, natural_key, order_frame_names, scan_directory_frames, PADDING_WARNING,
};
use crate::magisk::validate_magisk_settings;
use crate::manifest::{
    FrameAssetRef, MagiskExportSettings, ProjectManifest, ProjectPart, SamsungExportSettings,
    TransformSettings, CURRENT_SCHEMA_VERSION, MANIFEST_FILE_NAME,
};
use crate::model::{AnimationDescriptor, PartDeclaration, TrimRect};
use crate::qmg::is_qmg_file_name;
use crate::validator::{parse_trim_lines, MAX_DIMENSION, MAX_FPS};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

const FONT_FILES: [&str; 2] = ["clock_font.png", "progress_font.png"];
const DEFAULT_FPS: u32 = 30;

/// What to do when the destination already holds a project.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExistingProject {
    /// Fail without touching anything.
    #[default]
    Refuse,
    /// Replace its frames and manifest once the new import has succeeded.
    Replace,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportOptions {
    /// Frame rate. Defaults to 30, to the archive's own rate, or for Samsung
    /// animations to 12, which is what most of these phones play.
    pub fps: Option<u32>,
    /// Fit video frames into this size, with black bars where the shape differs.
    pub dimensions: Option<(u32, u32)>,
    /// Video range to import.
    pub start_seconds: Option<f64>,
    pub end_seconds: Option<f64>,
    pub existing: ExistingProject,
    /// FFmpeg executable to use instead of the one on `PATH`.
    pub ffmpeg_binary: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// Images, part folders, or an unpacked boot animation.
    Folder,
    /// A `bootanimation.zip`, or a module that contains one or `.qmg` files.
    Archive,
    Video,
    /// A `.qmg` file, or a folder with the ones of a phone.
    Samsung,
}

impl SourceKind {
    pub fn detect(source: &Path) -> Self {
        if source.is_dir() {
            return if holds_samsung_animation(source) {
                Self::Samsung
            } else {
                Self::Folder
            };
        }
        let extension = source.extension().and_then(|e| e.to_str()).unwrap_or("");
        match extension.to_ascii_lowercase().as_str() {
            "zip" => Self::Archive,
            "qmg" => Self::Samsung,
            _ => Self::Video,
        }
    }
}

/// Whether `.qmg` files are the best that a folder has to offer. Images are
/// better, because they have more colours.
fn holds_samsung_animation(folder: &Path) -> bool {
    let entries: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .collect();
    entries
        .iter()
        .any(|entry| is_qmg_file_name(&entry.file_name().to_string_lossy()))
        && !folder.join("desc.txt").is_file()
        && !holds_images(folder)
        && !entries.iter().any(|entry| holds_images(&entry.path()))
}

/// Whether there are images directly in this folder. `false` for files.
fn holds_images(folder: &Path) -> bool {
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| entry.file_name().to_str().is_some_and(is_frame_file_name))
}

/// Whether importing into `dir` would replace an existing project.
pub fn holds_project(dir: &Path) -> bool {
    dir.join(MANIFEST_FILE_NAME).exists() || dir.join("assets").exists()
}

/// Import any supported source into a project directory.
pub fn import_to_project(
    source: &Path,
    project_dir: &Path,
    options: &ImportOptions,
) -> Result<ProjectManifest, CoreError> {
    if !source.exists() {
        return Err(CoreError::Pipeline(format!(
            "'{}' does not exist",
            source.display()
        )));
    }
    if let Some(fps) = options.fps.filter(|f| !(1..=MAX_FPS).contains(f)) {
        return Err(CoreError::Pipeline(format!(
            "frame rate {fps} is out of range (1 to {MAX_FPS})"
        )));
    }
    let kind = SourceKind::detect(source);
    let has_video_options = options.dimensions.is_some()
        || options.start_seconds.is_some()
        || options.end_seconds.is_some();
    if has_video_options && kind != SourceKind::Video {
        return Err(CoreError::Pipeline(
            "dimensions and start/end times only apply to video files".to_string(),
        ));
    }

    let staging = Staging::begin(source, project_dir, options.existing)?;
    let mut manifest = match kind {
        SourceKind::Folder => stage_folder(source, &staging, options)?,
        SourceKind::Archive => stage_archive(source, &staging, options)?,
        SourceKind::Video => stage_video(source, &staging, options)?,
        SourceKind::Samsung => samsung::stage_files(source, &staging, options)?,
    };
    manifest.name = project_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("bootanimation")
        .to_string();
    staging.commit(&manifest)?;
    Ok(manifest)
}

/// Import a folder of numbered frames into a new project.
pub fn import_frame_sequence_dir(
    source_dir: &Path,
    project_dir: &Path,
    fps: u32,
) -> Result<ProjectManifest, CoreError> {
    if !source_dir.is_dir() {
        return Err(CoreError::Pipeline(format!(
            "source directory '{}' does not exist",
            source_dir.display()
        )));
    }
    let options = ImportOptions {
        fps: Some(fps),
        ..Default::default()
    };
    import_to_project(source_dir, project_dir, &options)
}

/// Import an existing `bootanimation.zip` into a new project.
pub fn import_archive_to_project(
    archive_path: &Path,
    project_dir: &Path,
) -> Result<ProjectManifest, CoreError> {
    let options = ImportOptions::default();
    let staging = Staging::begin(archive_path, project_dir, options.existing)?;
    let mut manifest = stage_archive(archive_path, &staging, &options)?;
    manifest.name = archive_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("bootanimation")
        .to_string();
    staging.commit(&manifest)?;
    Ok(manifest)
}

/// Copy image files into a part and reference them after `insert_at` existing frames.
///
/// Every file is decoded before the first one is copied, so a bad selection
/// changes nothing. Returns the number of frames added.
pub fn add_frames_to_part(
    manifest: &mut ProjectManifest,
    project_dir: &Path,
    part_name: &str,
    files: &[PathBuf],
    insert_at: Option<usize>,
) -> Result<usize, CoreError> {
    validate_part_name(part_name)?;
    let Some(part) = manifest.part_mut(part_name) else {
        return Err(CoreError::Pipeline(format!("no part named '{part_name}'")));
    };
    let mut files: Vec<(&PathBuf, &str)> = files
        .iter()
        .map(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .filter(|n| is_frame_file_name(n))
                .map(|name| (path, name))
                .ok_or_else(|| {
                    CoreError::Pipeline(format!("'{}' is not a PNG or JPEG file", path.display()))
                })
        })
        .collect::<Result<_, _>>()?;
    files.sort_by_cached_key(|(_, name)| natural_key(name));

    let failures = crate::util::parallel_map(&files, |_, (path, name)| {
        let bytes = std::fs::read(path).map_err(|e| format!("'{name}': {e}"))?;
        image::load_from_memory(&bytes)
            .map(|_| ())
            .map_err(|e| format!("'{name}' is not a readable image: {e}"))
    });
    if let Some(Err(message)) = failures.into_iter().find(Result::is_err) {
        return Err(CoreError::Pipeline(message));
    }

    let part_dir = project_dir.join("assets").join(part_name);
    std::fs::create_dir_all(&part_dir)?;
    let mut added = Vec::with_capacity(files.len());
    for (path, name) in &files {
        let target_name = unused_file_name(&part_dir, name);
        std::fs::copy(path, part_dir.join(&target_name))?;
        added.push(FrameAssetRef {
            relative_path: format!("assets/{part_name}/{target_name}"),
            trim: None,
        });
    }
    let count = added.len();
    let at = insert_at
        .unwrap_or(part.frames.len())
        .min(part.frames.len());
    part.frames.splice(at..at, added);
    Ok(count)
}

/// Copy a WAV file into the project as the boot sound of a part.
///
/// The previous sound stays on disk, so the change can be undone.
pub fn set_part_audio(
    manifest: &mut ProjectManifest,
    project_dir: &Path,
    part_name: &str,
    file: &Path,
) -> Result<(), CoreError> {
    validate_part_name(part_name)?;
    let Some(part) = manifest.part_mut(part_name) else {
        return Err(CoreError::Pipeline(format!("no part named '{part_name}'")));
    };
    let mut header = Vec::with_capacity(12);
    std::fs::File::open(file)?
        .take(12)
        .read_to_end(&mut header)?;
    if header.len() < 12 || &header[..4] != b"RIFF" || &header[8..] != b"WAVE" {
        return Err(CoreError::Pipeline(format!(
            "'{}' is not a WAV file, the only sound format Android plays here",
            file.display()
        )));
    }
    let part_dir = project_dir.join("assets").join(part_name);
    std::fs::create_dir_all(&part_dir)?;
    let name = unused_file_name(&part_dir, "audio.wav");
    std::fs::copy(file, part_dir.join(&name))?;
    part.audio_relative_path = Some(format!("assets/{part_name}/{name}"));
    Ok(())
}

fn unused_file_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, "png"));
    (2u32..)
        .map(|n| format!("{stem}_{n}.{ext}"))
        .find(|candidate| !dir.join(candidate).exists())
        .expect("some numbered name is free")
}

/// A temporary directory inside the project that becomes its new contents.
struct Staging {
    project_dir: PathBuf,
    created_project_dir: bool,
    temp: Option<tempfile::TempDir>,
}

impl Staging {
    fn begin(
        source: &Path,
        project_dir: &Path,
        existing: ExistingProject,
    ) -> Result<Self, CoreError> {
        if project_dir.exists() && !project_dir.is_dir() {
            return Err(CoreError::Pipeline(format!(
                "'{}' is a file, not a project folder",
                project_dir.display()
            )));
        }
        if holds_project(project_dir) {
            if existing == ExistingProject::Refuse {
                return Err(CoreError::Pipeline(format!(
                    "'{}' already contains a project; choose another folder or replace it explicitly",
                    project_dir.display()
                )));
            }
            // Replacing would delete the very files being imported.
            let assets = project_dir.join("assets");
            if let (Ok(source), Ok(assets)) = (source.canonicalize(), assets.canonicalize()) {
                if source.starts_with(assets) {
                    return Err(CoreError::Pipeline(
                        "the source is inside the project that would be replaced; choose another destination"
                            .to_string(),
                    ));
                }
            }
        }
        let created_project_dir = !project_dir.exists();
        std::fs::create_dir_all(project_dir)?;
        let temp = tempfile::Builder::new()
            .prefix(".bootanimix-import-")
            .tempdir_in(project_dir)?;
        std::fs::create_dir(temp.path().join("assets"))?;
        Ok(Self {
            project_dir: project_dir.to_path_buf(),
            created_project_dir,
            temp: Some(temp),
        })
    }

    fn root(&self) -> &Path {
        self.temp.as_ref().expect("staging is active").path()
    }

    fn assets(&self) -> PathBuf {
        self.root().join("assets")
    }

    fn commit(self, manifest: &ProjectManifest) -> Result<(), CoreError> {
        // Fail on an unserializable manifest before moving anything.
        manifest.to_json_pretty()?;

        let live = self.project_dir.join("assets");
        let previous = self.root().join("previous-assets");
        let had_previous = live.exists();
        if had_previous {
            std::fs::rename(&live, &previous)?;
        }
        let finish = || -> Result<(), CoreError> {
            std::fs::rename(self.assets(), &live)?;
            manifest.save_to_file(&self.project_dir.join(MANIFEST_FILE_NAME))
        };
        if let Err(err) = finish() {
            if had_previous {
                let _ = std::fs::remove_dir_all(&live);
                let _ = std::fs::rename(&previous, &live);
            }
            return Err(err);
        }
        for font in FONT_FILES {
            let staged = live.join(font);
            let target = self.project_dir.join(font);
            if staged.exists() {
                std::fs::rename(&staged, &target)?;
            } else if had_previous && target.exists() {
                std::fs::remove_file(&target)?;
            }
        }
        Ok(())
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        self.temp.take();
        if self.created_project_dir {
            // Only succeeds when the import failed and left the folder empty.
            let _ = std::fs::remove_dir(&self.project_dir);
        }
    }
}

fn new_manifest(
    descriptor: AnimationDescriptor,
    parts: Vec<ProjectPart>,
    warnings: Vec<String>,
) -> ProjectManifest {
    ProjectManifest {
        schema_version: CURRENT_SCHEMA_VERSION,
        name: String::new(),
        descriptor,
        parts,
        transforms: TransformSettings::default(),
        magisk: MagiskExportSettings::default(),
        samsung: SamsungExportSettings::default(),
        source_archive: None,
        import_warnings: warnings,
    }
}

fn plain_descriptor(
    (width, height): (u32, u32),
    fps: u32,
    parts: &[ProjectPart],
) -> AnimationDescriptor {
    AnimationDescriptor {
        width,
        height,
        fps,
        show_progress: false,
        dynamic_colors: None,
        parts: parts
            .iter()
            .map(|p| PartDeclaration::simple(p.name.as_str()))
            .collect(),
        preserved_directives: vec![],
    }
}

fn image_dimensions(path: &Path) -> Result<(u32, u32), CoreError> {
    let (w, h) = image::ImageReader::open(path)?
        .with_guessed_format()?
        .into_dimensions()
        .map_err(|e| {
            CoreError::Pipeline(format!(
                "failed to decode first frame '{}': {e}",
                path.display()
            ))
        })?;
    if w > MAX_DIMENSION || h > MAX_DIMENSION {
        return Err(CoreError::Pipeline(format!(
            "frames are {w}x{h}; the largest supported size is {MAX_DIMENSION}x{MAX_DIMENSION}"
        )));
    }
    Ok((w, h))
}

// ------------------------------------------------------------------- folders

fn stage_folder(
    source: &Path,
    staging: &Staging,
    options: &ImportOptions,
) -> Result<ProjectManifest, CoreError> {
    let mut images = 0usize;
    let mut unsupported = Vec::new();
    let mut subdirs = Vec::new();
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if path.is_dir() {
            if !name.starts_with('.') {
                subdirs.push(name);
            }
        } else if is_frame_file_name(&name) {
            images += 1;
        } else if name.to_ascii_lowercase().ends_with(".gif")
            || name.to_ascii_lowercase().ends_with(".webp")
            || is_qmg_file_name(&name)
        {
            unsupported.push(name);
        }
    }

    if source.join("desc.txt").is_file() {
        return stage_unpacked_animation(source, staging, options);
    }

    let mut warnings = Vec::new();
    let mut parts = Vec::new();
    if images > 0 {
        parts.push(stage_frame_folder(source, "part0", staging, &mut warnings)?);
        if !unsupported.is_empty() {
            warnings.push(format!(
                "ignored files that are not PNG or JPEG: {}",
                unsupported.join(", ")
            ));
        }
    } else {
        // One part per sub-folder that holds images.
        subdirs.sort_by_cached_key(|name| natural_key(name));
        let mut used = HashSet::new();
        for dir in subdirs {
            let path = source.join(&dir);
            if !holds_images(&path) {
                continue;
            }
            let name = safe_part_name(&dir, &mut used);
            parts.push(stage_frame_folder(&path, &name, staging, &mut warnings)?);
        }
    }

    let Some(first) = parts.first() else {
        return Err(CoreError::Pipeline(if unsupported.is_empty() {
            format!("no PNG or JPEG frames found in '{}'", source.display())
        } else {
            format!(
                "'{}' is an animated or unsupported image format; import the .gif or .webp file itself to extract its frames with FFmpeg",
                unsupported[0]
            )
        }));
    };
    let size = image_dimensions(&staging.root().join(&first.frames[0].relative_path))?;
    let descriptor = plain_descriptor(size, options.fps.unwrap_or(DEFAULT_FPS), &parts);
    Ok(new_manifest(descriptor, parts, warnings))
}

fn safe_part_name(raw: &str, used: &mut HashSet<String>) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    let base = if validate_part_name(&cleaned).is_ok() {
        cleaned
    } else {
        "part".to_string()
    };
    let mut name = base.clone();
    let mut suffix = 2;
    while !used.insert(name.to_lowercase()) {
        name = format!("{base}_{suffix}");
        suffix += 1;
    }
    name
}

fn stage_frame_folder(
    source: &Path,
    part_name: &str,
    staging: &Staging,
    warnings: &mut Vec<String>,
) -> Result<ProjectPart, CoreError> {
    let (paths, report) = scan_directory_frames(source)?;
    let target = staging.assets().join(part_name);
    std::fs::create_dir_all(&target)?;
    let mut frames = Vec::with_capacity(paths.len());
    for (path, frame) in paths.iter().zip(&report.frames) {
        std::fs::copy(path, target.join(&frame.source_name))?;
        frames.push(FrameAssetRef {
            relative_path: format!("assets/{part_name}/{}", frame.source_name),
            trim: None,
        });
    }
    warnings.extend(
        report
            .warnings
            .iter()
            .filter(|w| *w != PADDING_WARNING)
            .map(|w| format!("{part_name}: {w}")),
    );
    Ok(ProjectPart {
        name: part_name.to_string(),
        frames,
        audio_relative_path: None,
    })
}

/// Import a folder laid out like an extracted `bootanimation.zip`.
fn stage_unpacked_animation(
    source: &Path,
    staging: &Staging,
    options: &ImportOptions,
) -> Result<ProjectManifest, CoreError> {
    let descriptor = read_descriptor(&source.join("desc.txt"))?;
    let assets = staging.assets();
    for part in descriptor.parts.iter().filter(|p| !p.is_system()) {
        validate_part_name(&part.path)?;
        let from = source.join(&part.path);
        if !from.is_dir() {
            continue;
        }
        let to = assets.join(&part.path);
        std::fs::create_dir_all(&to)?;
        for entry in std::fs::read_dir(&from)? {
            let entry = entry?;
            if entry.path().is_file() {
                std::fs::copy(entry.path(), to.join(entry.file_name()))?;
            }
        }
    }
    for font in FONT_FILES {
        if source.join(font).is_file() {
            std::fs::copy(source.join(font), assets.join(font))?;
        }
    }
    manifest_from_assets(descriptor, &assets, Vec::new(), options)
}

fn read_descriptor(path: &Path) -> Result<AnimationDescriptor, CoreError> {
    let text = String::from_utf8(std::fs::read(path)?)
        .map_err(|_| CoreError::Pipeline("desc.txt is not valid UTF-8 text".to_string()))?;
    parse_descriptor_lenient(&text)
}

// ------------------------------------------------------------------ archives

fn stage_archive(
    archive_path: &Path,
    staging: &Staging,
    options: &ImportOptions,
) -> Result<ProjectManifest, CoreError> {
    let inspection = inspect_zip_file(archive_path)?;
    let mut warnings = Vec::new();
    match inspection.content() {
        ArchiveContent::BootAnimation => {}
        ArchiveContent::Module(inner) => {
            return stage_magisk_module(archive_path, inner, staging, options);
        }
        ArchiveContent::Samsung => {
            let files = inspection.samsung_animations();
            let names: Vec<String> = files.map(|e| e.name.clone()).collect();
            return samsung::stage_module(archive_path, &names, staging, options);
        }
        ArchiveContent::Unknown => {
            return Err(CoreError::Pipeline(
                "archive does not contain desc.txt at its root, so it is not a boot animation"
                    .to_string(),
            ));
        }
    }

    if !inspection.compressed_entries.is_empty() {
        warnings.push(format!(
            "{} files in the archive were compressed, which Android cannot play; exporting again fixes this",
            inspection.compressed_entries.len()
        ));
    }
    warnings.extend(
        inspection
            .descriptor_lints
            .iter()
            .map(|lint| format!("{} (fixed by the next build)", lint.message)),
    );

    let assets = staging.assets();
    safe_extract_zip(archive_path, &assets)?;
    let descriptor = read_descriptor(&assets.join("desc.txt"))?;
    std::fs::remove_file(assets.join("desc.txt"))?;

    let is_known = |name: &str| {
        name == "desc.txt"
            || FONT_FILES.contains(&name)
            || name
                .rsplit_once('/')
                .is_some_and(|(dir, _)| descriptor.parts.iter().any(|p| p.path == dir))
    };
    let extra = inspection
        .entries
        .iter()
        .filter(|e| !e.is_dir && !is_known(&e.name))
        .count();
    if extra > 0 {
        warnings.push(format!(
            "{extra} files are not used by any declared part and will not be included in builds"
        ));
    }

    let mut manifest = manifest_from_assets(descriptor, &assets, warnings, options)?;
    manifest.source_archive = Some(archive_path.display().to_string());
    Ok(manifest)
}

/// Import the boot animation wrapped inside a Magisk module, keeping the
/// module's identity so it can be exported again.
fn stage_magisk_module(
    module_path: &Path,
    inner_name: &str,
    staging: &Staging,
    options: &ImportOptions,
) -> Result<ProjectManifest, CoreError> {
    let inner_path = staging.root().join("inner.zip");
    extract_inner_animation(module_path, inner_name, &inner_path)?;
    if !inspect_zip_file(&inner_path)?.has_desc_txt {
        return Err(CoreError::Pipeline(format!(
            "'{inner_name}' does not contain desc.txt at its root"
        )));
    }
    let mut manifest = stage_archive(&inner_path, staging, options)?;
    manifest.source_archive = Some(module_path.display().to_string());

    let settings = MagiskExportSettings {
        target_path: inner_name.to_string(),
        ..Default::default()
    };
    let module = std::io::BufReader::new(std::fs::File::open(module_path)?);
    let mut module = zip::ZipArchive::new(module).map_err(|e| CoreError::Archive(e.to_string()))?;
    if let Some(settings) = read_module_settings(&mut module, settings) {
        manifest.magisk = settings;
    }
    Ok(manifest)
}

/// Fill in the name, version and so on from the `module.prop` of a module.
/// `None` if they could not be exported again.
fn read_module_settings<R: Read + Seek>(
    module: &mut zip::ZipArchive<R>,
    mut settings: MagiskExportSettings,
) -> Option<MagiskExportSettings> {
    if let Ok(entry) = module.by_name("module.prop") {
        let mut text = String::new();
        let _ = entry.take(64 * 1024).read_to_string(&mut text);
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let value = value.trim().to_string();
            match key.trim() {
                "id" => settings.module_id = value,
                "name" => settings.module_name = value,
                "version" => settings.version = value,
                "versionCode" => {
                    settings.version_code = value.parse().unwrap_or(settings.version_code)
                }
                "author" => settings.author = value,
                "description" => settings.description = value,
                _ => {}
            }
        }
    }
    validate_magisk_settings(&settings)
        .is_ok()
        .then_some(settings)
}

/// Build the manifest for part directories already present in `assets`.
fn manifest_from_assets(
    mut descriptor: AnimationDescriptor,
    assets: &Path,
    mut warnings: Vec<String>,
    options: &ImportOptions,
) -> Result<ProjectManifest, CoreError> {
    if let Some(fps) = options.fps {
        descriptor.fps = fps;
    }
    let mut parts: Vec<ProjectPart> = Vec::new();
    for decl in descriptor.parts.iter().filter(|p| !p.is_system()) {
        // Two declarations may play the same directory.
        if parts.iter().any(|p| p.name == decl.path) {
            continue;
        }
        let mut part = ProjectPart {
            name: decl.path.clone(),
            frames: Vec::new(),
            audio_relative_path: None,
        };
        let dir = assets.join(&decl.path);
        if dir.is_dir() {
            read_part_assets(&decl.path, &dir, &mut part, &mut warnings)?;
        }
        if part.frames.is_empty() {
            warnings.push(format!("part '{}' contains no frames", decl.path));
        }
        parts.push(part);
    }
    Ok(new_manifest(descriptor, parts, warnings))
}

fn read_part_assets(
    part_name: &str,
    dir: &Path,
    part: &mut ProjectPart,
    warnings: &mut Vec<String>,
) -> Result<(), CoreError> {
    let mut names = Vec::new();
    let mut ignored = 0usize;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.path().is_file() {
            continue;
        }
        match entry.file_name().to_str() {
            Some("trim.txt" | "audio.wav") => {}
            Some(name) if is_frame_file_name(name) => names.push(name.to_string()),
            _ => ignored += 1,
        }
    }
    if ignored > 0 {
        warnings.push(format!(
            "{part_name}: ignored {ignored} files that are not PNG or JPEG frames"
        ));
    }

    // Android pairs trim.txt lines with frames in byte order of their names.
    names.sort();
    let trim_path = dir.join("trim.txt");
    let mut trims: HashMap<String, TrimRect> = HashMap::new();
    if trim_path.is_file() {
        let text = String::from_utf8_lossy(&std::fs::read(&trim_path)?).into_owned();
        let rects = parse_trim_lines(&text);
        if rects.len() != names.len() || rects.iter().any(Option::is_none) {
            warnings.push(format!(
                "{part_name}: trim.txt does not describe every frame; unmatched frames are shown full size"
            ));
        }
        for (name, rect) in names.iter().zip(rects) {
            if let Some(rect) = rect {
                trims.insert(name.clone(), rect);
            }
        }
        std::fs::remove_file(&trim_path)?;
    }

    if !names.is_empty() {
        match order_frame_names(&names) {
            Ok(report) => {
                warnings.extend(report.warnings.iter().map(|w| format!("{part_name}: {w}")));
                names = report.frames.into_iter().map(|f| f.source_name).collect();
            }
            // Ambiguous numbering: keep the order a device would play.
            Err(err) => warnings.push(format!("{part_name}: {err}; kept file name order")),
        }
    }
    part.frames = names
        .into_iter()
        .map(|name| FrameAssetRef {
            trim: trims.get(&name).copied(),
            relative_path: format!("assets/{part_name}/{name}"),
        })
        .collect();
    if dir.join("audio.wav").is_file() {
        part.audio_relative_path = Some(format!("assets/{part_name}/audio.wav"));
    }
    Ok(())
}

// -------------------------------------------------------------------- videos

fn stage_video(
    video_path: &Path,
    staging: &Staging,
    options: &ImportOptions,
) -> Result<ProjectManifest, CoreError> {
    let info = detect_ffmpeg(options.ffmpeg_binary.as_deref());
    if !info.available {
        return Err(CoreError::Ffmpeg(
            "ffmpeg executable not found in PATH; install FFmpeg to import video files".to_string(),
        ));
    }
    let fps = options.fps.unwrap_or(DEFAULT_FPS);
    let in_range = |v: u32| (1..=MAX_DIMENSION).contains(&v);
    if let Some((w, h)) = options
        .dimensions
        .filter(|(w, h)| !in_range(*w) || !in_range(*h))
    {
        return Err(CoreError::Pipeline(format!(
            "video size {w}x{h} is out of range (1 to {MAX_DIMENSION})"
        )));
    }
    let start = options.start_seconds.unwrap_or(0.0);
    if !start.is_finite() || start < 0.0 {
        return Err(CoreError::Pipeline(
            "start time must be zero or positive".to_string(),
        ));
    }
    if options
        .end_seconds
        .is_some_and(|end| !end.is_finite() || end <= start)
    {
        return Err(CoreError::Pipeline(
            "end time must be after the start time".to_string(),
        ));
    }

    let frames_dir = staging.assets().join("part0");
    std::fs::create_dir_all(&frames_dir)?;

    let mut cmd = ffmpeg_command(&info.binary_path);
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    if start > 0.0 {
        cmd.arg("-ss").arg(format!("{start:.3}"));
    }
    if let Some(end) = options.end_seconds {
        cmd.arg("-to").arg(format!("{end:.3}"));
    }
    // An absolute path can be mistaken for neither an option nor a protocol.
    cmd.arg("-i").arg(std::path::absolute(video_path)?);

    let mut filters = vec![format!("fps={fps}")];
    if let Some((w, h)) = options.dimensions {
        // Keep the shape of the video and fill the rest with black.
        filters.push(format!(
            "scale={w}:{h}:flags=lanczos:force_original_aspect_ratio=decrease"
        ));
        filters.push(format!("pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:black"));
        filters.push("setsar=1".to_string());
    }
    // 8-bit output with alpha only if the source has it.
    filters.push("format=pix_fmts=rgb24|rgba".to_string());
    cmd.arg("-vf").arg(filters.join(","));
    // Relative pattern: a '%' in the project path would be read as a counter.
    cmd.args(["-start_number", "0", "%05d.png"])
        .current_dir(&frames_dir);

    let output = cmd
        .output()
        .map_err(|e| CoreError::Ffmpeg(format!("failed to start ffmpeg: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(CoreError::Ffmpeg(format!(
            "could not read '{}' as a video: {}",
            video_path.display(),
            stderr.trim().lines().last().unwrap_or("unknown error")
        )));
    }

    let mut part = ProjectPart {
        name: "part0".to_string(),
        frames: Vec::new(),
        audio_relative_path: None,
    };
    let mut warnings = Vec::new();
    read_part_assets("part0", &frames_dir, &mut part, &mut warnings)?;
    let Some(first) = part.frames.first() else {
        return Err(CoreError::Ffmpeg(
            "no frames were found in the selected part of the video".to_string(),
        ));
    };
    let size = image_dimensions(&staging.root().join(&first.relative_path))?;
    let parts = vec![part];
    Ok(new_manifest(
        plain_descriptor(size, fps, &parts),
        parts,
        warnings,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validator::encode_solid_png;
    use crate::{build_project_to_archive, export_magisk_module, RepeatCount};

    fn write_png(path: &Path, size: u32, shade: u8) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            path,
            encode_solid_png(size, size, [shade, shade, shade, 255]).unwrap(),
        )
        .unwrap();
    }

    fn replace() -> ImportOptions {
        ImportOptions {
            existing: ExistingProject::Replace,
            ..Default::default()
        }
    }

    #[test]
    fn reimport_is_refused_by_default_and_never_mixes_frames() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b, proj) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("proj"),
        );
        for i in 0..3 {
            write_png(&a.join(format!("{i}.png")), 8, 10);
        }
        write_png(&b.join("0.png"), 8, 20);

        import_frame_sequence_dir(&a, &proj, 30).unwrap();
        let before = std::fs::read(proj.join(MANIFEST_FILE_NAME)).unwrap();
        assert!(import_frame_sequence_dir(&b, &proj, 30).is_err());
        assert_eq!(
            std::fs::read(proj.join(MANIFEST_FILE_NAME)).unwrap(),
            before
        );

        let manifest = import_to_project(&b, &proj, &replace()).unwrap();
        assert_eq!(manifest.parts[0].frames.len(), 1);
        let files = std::fs::read_dir(proj.join("assets/part0")).unwrap();
        assert_eq!(files.count(), 1);
    }

    #[test]
    fn failed_replace_keeps_the_old_project_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let (src, proj) = (dir.path().join("src"), dir.path().join("proj"));
        write_png(&src.join("0.png"), 8, 10);
        import_frame_sequence_dir(&src, &proj, 30).unwrap();

        let empty = dir.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        assert!(import_to_project(&empty, &proj, &replace()).is_err());
        assert!(proj.join("assets/part0/0.png").is_file());
        assert_eq!(std::fs::read_dir(&proj).unwrap().count(), 2);

        // A brand new destination is removed again when the import fails.
        let fresh = dir.path().join("fresh");
        assert!(import_to_project(&empty, &fresh, &replace()).is_err());
        assert!(!fresh.exists());
    }

    #[test]
    fn refuses_to_replace_a_project_with_its_own_frames() {
        let dir = tempfile::tempdir().unwrap();
        let (src, proj) = (dir.path().join("src"), dir.path().join("proj"));
        write_png(&src.join("0.png"), 8, 10);
        import_frame_sequence_dir(&src, &proj, 30).unwrap();
        assert!(import_to_project(&proj.join("assets/part0"), &proj, &replace()).is_err());
        assert!(proj.join("assets/part0/0.png").is_file());
    }

    #[test]
    fn part_folders_become_parts_in_natural_order() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        for name in ["part10", "part2", "my loop"] {
            write_png(&src.join(name).join("0.png"), 8, 10);
        }
        std::fs::create_dir(src.join("notes")).unwrap();
        let manifest =
            import_to_project(&src, &dir.path().join("proj"), &Default::default()).unwrap();
        let names: Vec<_> = manifest.parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["my_loop", "part2", "part10"]);
        assert_eq!(manifest.descriptor.parts.len(), 3);
    }

    #[test]
    fn unpacked_animation_folder_keeps_its_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        write_png(&src.join("intro/0.png"), 8, 10);
        write_png(&src.join("loop/0.png"), 4, 10);
        std::fs::write(src.join("loop/trim.txt"), "4x4+2+2\n").unwrap();
        std::fs::write(src.join("desc.txt"), "8 8 24\np 1 0 intro\np 0 0 loop\n").unwrap();
        let manifest =
            import_to_project(&src, &dir.path().join("proj"), &Default::default()).unwrap();
        assert_eq!(manifest.descriptor.fps, 24);
        assert_eq!(manifest.descriptor.parts[1].repeat, RepeatCount::Infinite);
        assert_eq!(manifest.part("loop").unwrap().frames[0].trim.unwrap().x, 2);
    }

    #[test]
    fn archive_with_shared_and_system_parts_rebuilds() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        write_png(&src.join("a/0.png"), 8, 10);
        std::fs::write(src.join("desc.txt"), "8 8 30\np 1 0 a\n$SYSTEM\nc 1 0 a\n").unwrap();
        let proj = dir.path().join("proj");
        let manifest = import_to_project(&src, &proj, &Default::default()).unwrap();
        assert_eq!(manifest.parts.len(), 1);
        let zip = dir.path().join("out.zip");
        let report = build_project_to_archive(&manifest, &proj, &zip).unwrap();
        assert_eq!(report.frame_count, 1);
        let again = import_archive_to_project(&zip, &dir.path().join("again")).unwrap();
        assert_eq!(again.descriptor.parts.len(), 3);
    }

    #[test]
    fn magisk_module_imports_its_animation_and_identity() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        write_png(&src.join("0.png"), 8, 10);
        let proj = dir.path().join("proj");
        let mut manifest = import_frame_sequence_dir(&src, &proj, 30).unwrap();
        manifest.magisk.module_id = "my_boot".to_string();
        manifest.magisk.target_path = "system/product/media/bootanimation.zip".to_string();
        let module = dir.path().join("module.zip");
        export_magisk_module(&manifest, &proj, &module).unwrap();

        let imported =
            import_to_project(&module, &dir.path().join("again"), &Default::default()).unwrap();
        assert_eq!(imported.magisk, manifest.magisk);
        assert_eq!(imported.parts[0].frames.len(), 1);
    }

    #[test]
    fn adding_frames_is_all_or_nothing_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        write_png(&src.join("0.png"), 8, 10);
        let proj = dir.path().join("proj");
        let mut manifest = import_frame_sequence_dir(&src, &proj, 30).unwrap();
        let original = std::fs::read(proj.join("assets/part0/0.png")).unwrap();

        let bad = src.join("1.png");
        std::fs::write(&bad, b"nope").unwrap();
        let files = [src.join("0.png"), bad];
        assert!(add_frames_to_part(&mut manifest, &proj, "part0", &files, None).is_err());
        assert_eq!(manifest.parts[0].frames.len(), 1);

        write_png(&src.join("0.png"), 8, 99);
        let added =
            add_frames_to_part(&mut manifest, &proj, "part0", &files[..1], Some(0)).unwrap();
        assert_eq!(added, 1);
        assert_eq!(
            manifest.parts[0].frames[0].relative_path,
            "assets/part0/0_2.png"
        );
        assert_eq!(
            std::fs::read(proj.join("assets/part0/0.png")).unwrap(),
            original
        );
    }

    #[test]
    fn video_import_works_and_reports_problems() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("sample.mp4");
        std::fs::write(&fake, b"dummy").unwrap();
        let missing = ImportOptions {
            ffmpeg_binary: Some("nonexistent_ffmpeg_binary_xyz".to_string()),
            ..Default::default()
        };
        let err = import_to_project(&fake, &dir.path().join("x"), &missing).unwrap_err();
        assert!(err.to_string().contains("not found"));

        if !detect_ffmpeg(None).available {
            return;
        }
        let err = import_to_project(&fake, &dir.path().join("x"), &Default::default());
        assert!(err.is_err());
        assert!(!dir.path().join("x").exists());

        // A '%' in the path must not be taken for FFmpeg's frame counter.
        let video = dir.path().join("100% real.mp4");
        let status = ffmpeg_command("ffmpeg")
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .args(["color=c=blue:s=64x64:r=10:d=1", "-pix_fmt", "yuv420p"])
            .arg(&video)
            .status()
            .unwrap();
        assert!(status.success());
        let proj = dir.path().join("50% proj");
        let options = ImportOptions {
            fps: Some(10),
            dimensions: Some((32, 48)),
            start_seconds: Some(0.5),
            ..Default::default()
        };
        let manifest = import_to_project(&video, &proj, &options).unwrap();
        assert_eq!(
            (manifest.descriptor.width, manifest.descriptor.height),
            (32, 48)
        );
        assert_eq!(manifest.parts[0].frames.len(), 5);

        let reversed = ImportOptions {
            start_seconds: Some(3.0),
            end_seconds: Some(1.0),
            ..Default::default()
        };
        assert!(import_to_project(&video, &dir.path().join("y"), &reversed).is_err());
    }
}
