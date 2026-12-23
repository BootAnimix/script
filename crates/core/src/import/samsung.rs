//! Reading the animations of Samsung phones: single `.qmg` files, folders that
//! hold the files of a phone, and modules that replace them.

use super::{new_manifest, read_module_settings, ImportOptions, Staging};
use crate::error::CoreError;
use crate::manifest::{
    FrameAssetRef, MagiskExportSettings, ProjectManifest, ProjectPart, SamsungExportSettings,
};
use crate::model::{AnimationDescriptor, PartDeclaration, PlaybackMode, RepeatCount};
use crate::qmg::{from_rgb565, is_qmg_file_name, QmgReader};
use crate::samsung::{SamsungClipRole, MAX_SAMSUNG_FPS, SAMSUNG_LOOP_FILE, SAMSUNG_SHUTDOWN_FILE};
use crate::transform::encode_png;
use crate::util::parallel_map;
use image::{Rgba, RgbaImage};
use std::fs::File;
use std::io::{BufReader, Read, Seek};
use std::path::Path;
use zip::ZipArchive;

/// Pictures that are compressed at the same time.
const BATCH: usize = 16;

/// Where some phones keep the animation for switching off, seen from the folder
/// of the other files.
const NESTED_SHUTDOWN_FILE: &str = "video/shutdown/shutdown.qmg";

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Folder that an animation belongs to. Files in the same one play together.
fn home(path: &str) -> &str {
    let folder = &path[..path.len() - file_name(path).len()];
    match folder.strip_suffix("video/shutdown/") {
        Some(parent) if parent.is_empty() || parent.ends_with('/') => parent,
        _ => folder,
    }
}

/// Import a `.qmg` file, or a folder with the files of a phone.
pub(super) fn stage_files(
    source: &Path,
    staging: &Staging,
    options: &ImportOptions,
) -> Result<ProjectManifest, CoreError> {
    let mut warnings = Vec::new();
    let mut names = Vec::new();
    let folder = if source.is_dir() {
        for entry in std::fs::read_dir(source)? {
            names.push(entry?.file_name().to_string_lossy().into_owned());
        }
        if source.join(NESTED_SHUTDOWN_FILE).is_file() {
            names.push(NESTED_SHUTDOWN_FILE.to_string());
        }
        source
    } else {
        let folder = source.parent().unwrap_or(Path::new(""));
        let picked = source.file_name().unwrap_or_default().to_string_lossy();
        // The phone plays these one after the other, so the first brings the rest.
        if SamsungClipRole::of_file(&picked) == Some(SamsungClipRole::Intro) {
            let mut companions: Vec<&str> = [
                SAMSUNG_LOOP_FILE,
                SAMSUNG_SHUTDOWN_FILE,
                NESTED_SHUTDOWN_FILE,
            ]
            .into_iter()
            .filter(|name| folder.join(name).is_file())
            .collect();
            companions.dedup_by_key(|name| SamsungClipRole::of_file(name));
            if !companions.is_empty() {
                warnings.push(format!(
                    "also imported from the same folder: {}",
                    companions.join(", ")
                ));
            }
            names.extend(companions.into_iter().map(String::from));
        }
        names.push(picked.into_owned());
        folder
    };

    let files = select(&names, &mut warnings)?;
    let mut import = Import::new(staging);
    for (role, name) in &files {
        import.add(*role, name, File::open(folder.join(name))?)?;
    }
    Ok(import.finish(options.fps, warnings))
}

/// Import from an archive, usually a module, that holds `.qmg` files. Keeps the
/// identity of the module, so that it can be exported again.
pub(super) fn stage_module(
    archive_path: &Path,
    names: &[String],
    staging: &Staging,
    options: &ImportOptions,
) -> Result<ProjectManifest, CoreError> {
    let error = |e: zip::result::ZipError| CoreError::Archive(e.to_string());
    let mut zip = ZipArchive::new(BufReader::new(File::open(archive_path)?)).map_err(error)?;
    let mut warnings = Vec::new();
    let mut import = Import::new(staging);
    for (role, name) in &select(names, &mut warnings)? {
        import.add(*role, name, zip.by_name(name).map_err(error)?)?;
    }
    let mut manifest = import.finish(options.fps.or(module_speed(&mut zip)), warnings);
    if let Some(settings) = read_module_settings(&mut zip, MagiskExportSettings::default()) {
        manifest.magisk = settings;
    }
    manifest.source_archive = Some(archive_path.display().to_string());
    Ok(manifest)
}

/// Frame rate that a module sets for the phone.
fn module_speed<R: Read + Seek>(zip: &mut ZipArchive<R>) -> Option<u32> {
    let mut text = String::new();
    let entry = zip.by_name("system.prop").ok()?;
    entry.take(64 * 1024).read_to_string(&mut text).ok()?;
    let (_, fps) = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .rfind(|(key, _)| key.trim() == "boot.fps")?;
    let fps = fps.trim().parse().ok()?;
    (1..=MAX_SAMSUNG_FPS).contains(&fps).then_some(fps)
}

/// Pick the files that belong together, in the order in which they play.
///
/// A module can carry the same files for several places on the phone, so only
/// one folder counts. Without files for booting, a single file is picked.
fn select(
    names: &[String],
    warnings: &mut Vec<String>,
) -> Result<Vec<(SamsungClipRole, String)>, CoreError> {
    let all: Vec<&String> = names.iter().filter(|name| is_qmg_file_name(name)).collect();
    let best = all
        .iter()
        .min_by_key(|name| {
            let rank = SamsungClipRole::of_file(name).map_or(3, |role| role as usize);
            (rank, name.matches('/').count(), **name)
        })
        .ok_or_else(|| CoreError::Pipeline("there is no .qmg file to import".to_string()))?;

    let mut files = Vec::new();
    if matches!(
        SamsungClipRole::of_file(best),
        Some(SamsungClipRole::Intro | SamsungClipRole::Loop)
    ) {
        files.extend(
            all.iter()
                .filter(|name| home(name) == home(best))
                .filter_map(|name| Some((SamsungClipRole::of_file(name)?, name.to_string()))),
        );
        files.sort_by_key(|(role, name)| (*role as usize, name.clone()));
        files.dedup_by_key(|(role, _)| *role);
    } else {
        files.push((SamsungClipRole::Intro, best.to_string()));
    }
    match all.len() - files.len() {
        0 => {}
        1 => warnings.push(
            "1 other .qmg file was not imported; choose it directly to import it".to_string(),
        ),
        left_out => warnings.push(format!(
            "{left_out} other .qmg files were not imported; choose one directly to import it"
        )),
    }
    Ok(files)
}

/// A project that grows file by file.
struct Import<'a> {
    staging: &'a Staging,
    descriptor: AnimationDescriptor,
    parts: Vec<ProjectPart>,
    settings: SamsungExportSettings,
}

impl<'a> Import<'a> {
    fn new(staging: &'a Staging) -> Self {
        Self {
            staging,
            descriptor: AnimationDescriptor {
                width: 0,
                height: 0,
                fps: 0,
                show_progress: false,
                dynamic_colors: None,
                parts: Vec::new(),
                preserved_directives: Vec::new(),
            },
            parts: Vec::new(),
            settings: SamsungExportSettings::default(),
        }
    }

    fn add(
        &mut self,
        role: SamsungClipRole,
        file_name: &str,
        source: impl Read,
    ) -> Result<(), CoreError> {
        let mut part_name = format!("part{}", self.parts.len());
        let (mode, repeat) = match role {
            SamsungClipRole::Intro => (PlaybackMode::PlayToCompletion, RepeatCount::Finite(1)),
            SamsungClipRole::Loop => (PlaybackMode::PlayInterruptible, RepeatCount::Infinite),
            SamsungClipRole::Shutdown => {
                part_name = "shutdown".to_string();
                self.settings.shutdown_part = Some(part_name.clone());
                (PlaybackMode::PlayInterruptible, RepeatCount::Finite(1))
            }
        };

        let in_file = |e: CoreError| match e {
            CoreError::Qmg(text) => CoreError::Qmg(format!("'{file_name}': {text}")),
            other => other,
        };
        let mut reader = QmgReader::new(BufReader::new(source)).map_err(in_file)?;
        if self.parts.is_empty() {
            self.descriptor.width = reader.info().width;
            self.descriptor.height = reader.info().height;
        }
        let frames = self
            .write_frames(&mut reader, &part_name)
            .map_err(in_file)?;
        self.descriptor.parts.push(PartDeclaration {
            mode,
            repeat,
            ..PartDeclaration::simple(part_name.as_str())
        });
        self.parts.push(ProjectPart {
            name: part_name,
            frames,
            audio_relative_path: None,
        });
        Ok(())
    }

    /// Save every frame as a PNG file. Frames that look like the one before use
    /// the same file.
    fn write_frames(
        &self,
        reader: &mut QmgReader<impl Read>,
        part_name: &str,
    ) -> Result<Vec<FrameAssetRef>, CoreError> {
        let folder = self.staging.assets().join(part_name);
        std::fs::create_dir_all(&folder)?;
        let (width, height) = (reader.info().width, reader.info().height);
        let save = |batch: &mut Vec<(String, Vec<u16>)>| {
            let saved = parallel_map(batch, |_, (name, pixels)| {
                let mut colours = pixels.iter().map(|pixel| from_rgb565(*pixel));
                let picture = RgbaImage::from_fn(width, height, |_, _| {
                    let [r, g, b] = colours.next().unwrap_or_default();
                    Rgba([r, g, b, 255])
                });
                std::fs::write(folder.join(name), encode_png(&picture, false)?)?;
                Ok(())
            });
            batch.clear();
            saved.into_iter().collect::<Result<(), CoreError>>()
        };

        let mut frames: Vec<FrameAssetRef> = Vec::new();
        let mut shown = Vec::new();
        let mut batch = Vec::with_capacity(BATCH);
        while let Some(pixels) = reader.next_frame()? {
            if let Some(frame) = frames.last().filter(|_| shown == pixels) {
                frames.push(frame.clone());
                continue;
            }
            shown = pixels.to_vec();
            let name = format!("{:05}.png", frames.len());
            frames.push(FrameAssetRef {
                relative_path: format!("assets/{part_name}/{name}"),
                trim: None,
            });
            batch.push((name, shown.clone()));
            if batch.len() == BATCH {
                save(&mut batch)?;
            }
        }
        save(&mut batch)?;
        Ok(frames)
    }

    fn finish(mut self, fps: Option<u32>, warnings: Vec<String>) -> ProjectManifest {
        self.descriptor.fps = fps.unwrap_or(self.settings.fps);
        self.settings.fps = self.descriptor.fps.min(MAX_SAMSUNG_FPS);
        let mut manifest = new_manifest(self.descriptor, self.parts, warnings);
        manifest.samsung = self.settings;
        manifest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::{import_frame_sequence_dir, import_to_project, SourceKind};
    use crate::samsung::{export_samsung_module, SAMSUNG_INTRO_FILE};
    use crate::validator::encode_solid_png;
    use std::path::PathBuf;

    /// Export a module with an intro, a loop, and an animation for switching
    /// off, and unpack its animations. Returns the module and the folder.
    fn phone(dir: &Path) -> (PathBuf, PathBuf) {
        let source = dir.join("source");
        // The second frame of the intro repeats the first one.
        for (part, levels) in [
            ("a", vec![10, 10, 90, 200]),
            ("b", vec![0, 50]),
            ("c", vec![255, 7]),
        ] {
            std::fs::create_dir_all(source.join(part)).unwrap();
            for (i, level) in levels.into_iter().enumerate() {
                let png = encode_solid_png(20, 36, [level, 0, level, 255]).unwrap();
                std::fs::write(source.join(part).join(format!("{i}.png")), png).unwrap();
            }
        }
        let project = dir.join("project");
        let mut manifest = import_frame_sequence_dir(&source, &project, 24).unwrap();
        manifest.descriptor.parts[1].repeat = RepeatCount::Infinite;
        manifest.samsung.fps = 24;
        manifest.samsung.shutdown_part = Some("c".to_string());
        manifest.magisk.module_id = "my_module".to_string();
        manifest.magisk.author = "Someone".to_string();
        let module = dir.join("module.zip");
        export_samsung_module(&manifest, &project, &module).unwrap();

        let folder = dir.join("media");
        std::fs::create_dir(&folder).unwrap();
        for (name, bytes) in animations(&module) {
            std::fs::write(folder.join(name), bytes).unwrap();
        }
        (module, folder)
    }

    fn animations(module: &Path) -> Vec<(String, Vec<u8>)> {
        let mut zip = ZipArchive::new(File::open(module).unwrap()).unwrap();
        let names: Vec<String> = zip.file_names().map(String::from).collect();
        let mut files: Vec<_> = names
            .into_iter()
            .filter(|name| is_qmg_file_name(name))
            .map(|name| {
                let mut bytes = Vec::new();
                zip.by_name(&name).unwrap().read_to_end(&mut bytes).unwrap();
                (name.rsplit('/').next().unwrap().to_string(), bytes)
            })
            .collect();
        files.sort();
        files
    }

    fn import(source: &Path, target: &Path) -> ProjectManifest {
        import_to_project(source, target, &ImportOptions::default()).unwrap()
    }

    fn part_names(manifest: &ProjectManifest) -> Vec<&str> {
        let parts = manifest.descriptor.parts.iter();
        parts.map(|p| p.path.as_str()).collect()
    }

    #[test]
    fn a_module_survives_the_trip_through_a_project() {
        let dir = tempfile::tempdir().unwrap();
        let (module, _) = phone(dir.path());
        let project = dir.path().join("imported");
        let manifest = import(&module, &project);

        assert_eq!(part_names(&manifest), ["part0", "part1", "shutdown"]);
        assert_eq!(manifest.descriptor.parts[1].repeat, RepeatCount::Infinite);
        assert_eq!((manifest.descriptor.fps, manifest.samsung.fps), (24, 24));
        assert_eq!(manifest.samsung.shutdown_part.as_deref(), Some("shutdown"));
        assert_eq!(manifest.magisk.module_id, "my_module");
        assert_eq!(manifest.magisk.author, "Someone");
        assert_eq!(manifest.import_warnings, Vec::<String>::new());
        let checks = crate::validate_project(&manifest, &project).unwrap();
        assert_eq!(checks.diagnostics, []);

        let again = dir.path().join("again.zip");
        let report = export_samsung_module(&manifest, &project, &again).unwrap();
        assert_eq!(animations(&again), animations(&module));
        assert_eq!(report.plan.notes, Vec::<String>::new());
    }

    #[test]
    fn the_first_file_brings_the_others_along() {
        let dir = tempfile::tempdir().unwrap();
        let (_, folder) = phone(dir.path());
        std::fs::write(folder.join("lowbattery.qmg"), "not read").unwrap();
        std::fs::write(folder.join("._bootsamsung.qmg"), "from macOS").unwrap();

        let first = import(&folder.join(SAMSUNG_INTRO_FILE), &dir.path().join("first"));
        assert_eq!(part_names(&first), ["part0", "part1", "shutdown"]);
        assert_eq!((first.descriptor.fps, first.samsung.fps), (12, 12));
        assert_eq!(
            first.import_warnings,
            ["also imported from the same folder: bootsamsungloop.qmg, shutdown.qmg"]
        );

        let all = import(&folder, &dir.path().join("all"));
        assert_eq!(all.parts, first.parts);
        assert_eq!(
            all.import_warnings,
            ["1 other .qmg file was not imported; choose it directly to import it"]
        );

        let repeated = import(&folder.join(SAMSUNG_LOOP_FILE), &dir.path().join("loop"));
        assert_eq!(part_names(&repeated), ["part0"]);
        assert_eq!(repeated.descriptor.parts[0].repeat, RepeatCount::Infinite);

        let off = import(&folder.join(SAMSUNG_SHUTDOWN_FILE), &dir.path().join("off"));
        assert_eq!(part_names(&off), ["part0"]);
        assert_eq!(off.descriptor.parts[0].repeat, RepeatCount::Finite(1));
        assert_eq!(off.samsung.shutdown_part, None);
    }

    #[test]
    fn the_file_for_switching_off_can_be_in_a_subfolder() {
        let dir = tempfile::tempdir().unwrap();
        let (_, folder) = phone(dir.path());
        std::fs::create_dir_all(folder.join("video/shutdown")).unwrap();
        std::fs::rename(
            folder.join(SAMSUNG_SHUTDOWN_FILE),
            folder.join(NESTED_SHUTDOWN_FILE),
        )
        .unwrap();
        for (n, source) in [folder.clone(), folder.join(SAMSUNG_INTRO_FILE)]
            .iter()
            .enumerate()
        {
            let manifest = import(source, &dir.path().join(format!("imported {n}")));
            assert_eq!(part_names(&manifest), ["part0", "part1", "shutdown"]);
        }

        let names = [
            "system/media/bootsamsung.qmg",
            "system/media/video/shutdown/shutdown.qmg",
            "system/product/media/shutdown.qmg",
        ]
        .map(String::from);
        let files = select(&names, &mut Vec::new()).unwrap();
        assert_eq!(files[1], (SamsungClipRole::Shutdown, names[1].clone()));
    }

    #[test]
    fn frames_keep_their_colours_and_repeated_ones_share_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let (_, folder) = phone(dir.path());
        let project = dir.path().join("imported");
        let manifest = import(&folder, &project);
        let frames = &manifest.parts[0].frames;
        let paths: Vec<&str> = frames.iter().map(|f| f.relative_path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "assets/part0/00000.png",
                "assets/part0/00000.png",
                "assets/part0/00002.png",
                "assets/part0/00003.png"
            ]
        );
        let picture = image::open(project.join(paths[2])).unwrap().to_rgb8();
        assert_eq!(picture.dimensions(), (20, 36));
        assert_eq!(picture.get_pixel(19, 35).0, [90, 0, 90]);
    }

    #[test]
    fn images_are_preferred_over_samsung_files() {
        let dir = tempfile::tempdir().unwrap();
        let (_, folder) = phone(dir.path());
        assert_eq!(SourceKind::detect(&folder), SourceKind::Samsung);

        std::fs::create_dir(folder.join("frames")).unwrap();
        assert_eq!(SourceKind::detect(&folder), SourceKind::Samsung);
        let png = encode_solid_png(20, 36, [1, 2, 3, 255]).unwrap();
        std::fs::write(folder.join("frames/0.png"), &png).unwrap();
        assert_eq!(SourceKind::detect(&folder), SourceKind::Folder);
        assert_eq!(SourceKind::detect(dir.path()), SourceKind::Folder);

        std::fs::write(folder.join("0.png"), &png).unwrap();
        let manifest = import(&folder, &dir.path().join("imported"));
        assert_eq!(manifest.parts[0].frames.len(), 1);
        assert!(manifest.import_warnings[0].contains("bootsamsung.qmg"));
    }

    #[test]
    fn a_damaged_file_is_named_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let (_, folder) = phone(dir.path());
        let damaged = folder.join(SAMSUNG_LOOP_FILE);
        let bytes = std::fs::read(&damaged).unwrap();
        std::fs::write(&damaged, &bytes[..bytes.len() - 4]).unwrap();
        let target = dir.path().join("imported");
        let err = import_to_project(&folder, &target, &ImportOptions::default())
            .unwrap_err()
            .to_string();
        assert!(err.contains("'bootsamsungloop.qmg'"), "{err}");
        assert!(!target.exists());
    }

    #[test]
    fn only_one_folder_of_a_module_counts() {
        let names: Vec<String> = [
            "system/vendor/media/bootsamsungloop.qmg",
            "system/vendor/media/bootsamsung.qmg",
            "system/product/media/bootsamsung.qmg",
            "system/media/audio/ui/lowbattery.qmg",
            "module.prop",
            "__MACOSX/system/media/._bootsamsung.qmg",
        ]
        .map(String::from)
        .to_vec();
        let mut warnings = Vec::new();
        let files = select(&names, &mut warnings).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].1, "system/product/media/bootsamsung.qmg");
        assert!(warnings[0].starts_with("3 other"));

        let mut warnings = Vec::new();
        let files = select(&names[..2], &mut warnings).unwrap();
        assert_eq!(files[0], (SamsungClipRole::Intro, names[1].clone()));
        assert_eq!(files[1], (SamsungClipRole::Loop, names[0].clone()));
        assert!(warnings.is_empty());
        assert!(select(&names[4..], &mut warnings).is_err());
    }
}
