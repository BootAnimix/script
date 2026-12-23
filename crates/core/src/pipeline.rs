//! Building a verified `bootanimation.zip` from a project.

use crate::archive::{stage_bootanimation_zip, ArchiveBuildEntry};
use crate::descriptor::serialize_descriptor;
use crate::error::CoreError;
use crate::frames::{normalized_frame_name, FrameFormat};
use crate::manifest::ProjectManifest;
use crate::model::RgbColor;
use crate::transform::{process_frame, FrameContext, ProcessedFrame};
use crate::util::{parallel_map, persist_over};
use crate::validator::{
    validate_archive_file, validate_project, ValidationOutcome, ValidationReport,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;
use zip::CompressionMethod;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BuildReport {
    pub output_path: String,
    pub output_size_bytes: u64,
    pub original_image_bytes: u64,
    pub final_image_bytes: u64,
    pub frame_count: usize,
    pub part_count: usize,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub transformations_applied: Vec<String>,
    pub validation: ValidationReport,
    pub invariants_verified: bool,
}

/// Refuse a project that Android could not play.
pub(crate) fn ensure_exportable(
    manifest: &ProjectManifest,
    project_dir: &Path,
) -> Result<(), CoreError> {
    let validation = validate_project(manifest, project_dir)?;
    if validation.outcome == ValidationOutcome::Invalid {
        return Err(CoreError::Pipeline(format!(
            "project validation failed before build: {}",
            blocking_messages(&validation)
        )));
    }
    Ok(())
}

fn blocking_messages(report: &ValidationReport) -> String {
    report
        .diagnostics
        .iter()
        .filter(|d| d.blocks_export)
        .map(|d| format!("[{}] {}", d.code, d.message))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Build a validated, uncompressed (`ZIP_STORED`) `bootanimation.zip` from a `ProjectManifest`.
///
/// Source files are never modified. The archive is written to a temporary file
/// and fully validated there; `dest_zip` is only replaced once it has passed.
pub fn build_project_to_archive(
    manifest: &ProjectManifest,
    project_dir: &Path,
    dest_zip: &Path,
) -> Result<BuildReport, CoreError> {
    ensure_exportable(manifest, project_dir)?;

    let transforms = &manifest.transforms;
    let mut effective_desc = manifest.descriptor.clone();
    let mut transformations_applied = Vec::new();
    if let Some((rw, rh, mode)) = transforms.resize {
        effective_desc.width = rw;
        effective_desc.height = rh;
        transformations_applied.push(format!("resize:{rw}x{rh}:{mode:?}"));
    }
    if let Some(bg) = transforms.flatten_alpha_to {
        transformations_applied.push(format!("flatten_alpha:{bg}"));
    }
    if let Some(fmt) = transforms.convert_format {
        transformations_applied.push(format!("convert_format:{fmt:?}"));
    }
    if let Some(fps) = transforms.target_fps {
        effective_desc.fps = fps;
        transformations_applied.push(format!("target_fps:{fps}"));
    }
    if transforms.lossless_optimize_png {
        transformations_applied.push("lossless_optimize_png".to_string());
    }
    if transforms.generate_trim_txt {
        transformations_applied.push("generate_trim_txt".to_string());
    }

    let mut archive_entries = vec![ArchiveBuildEntry {
        archive_path: "desc.txt".to_string(),
        bytes: serialize_descriptor(&effective_desc)?.into_bytes(),
    }];
    for font_name in ["clock_font.png", "progress_font.png"] {
        let font_path = project_dir.join(font_name);
        if font_path.exists() {
            archive_entries.push(ArchiveBuildEntry {
                archive_path: font_name.to_string(),
                bytes: std::fs::read(font_path)?,
            });
        }
    }

    let mut original_image_bytes: u64 = 0;
    let mut final_image_bytes: u64 = 0;
    let mut frame_count = 0usize;
    let mut part_count = 0usize;
    let mut written = HashSet::new();

    // Walk the declarations, not `manifest.parts`: undeclared parts would be
    // dead weight, and a directory declared twice is stored once.
    for decl in manifest.descriptor.parts.iter().filter(|p| !p.is_system()) {
        if !written.insert(decl.path.as_str()) {
            continue;
        }
        let Some(part) = manifest.part(&decl.path) else {
            continue;
        };
        part_count += 1;
        let context = FrameContext {
            transforms,
            background: decl.background_color.unwrap_or(RgbColor::new(0, 0, 0)),
            canvas: (manifest.descriptor.width, manifest.descriptor.height),
        };

        let processed: Vec<Result<(u64, ProcessedFrame), CoreError>> =
            parallel_map(&part.frames, |_, frame| {
                let path = ProjectManifest::resolve_asset_path(project_dir, &frame.relative_path)?;
                let src = std::fs::read(&path)?;
                let src_len = src.len() as u64;
                let declared = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .and_then(FrameFormat::from_extension)
                    .unwrap_or(FrameFormat::Png);
                process_frame(src, declared, frame.trim, &context)
                    .map(|out| (src_len, out))
                    .map_err(|e| CoreError::Pipeline(format!("'{}': {e}", frame.relative_path)))
            });

        let mut trims = Vec::with_capacity(part.frames.len());
        for (idx, result) in processed.into_iter().enumerate() {
            let (src_len, frame) = result?;
            original_image_bytes = original_image_bytes.saturating_add(src_len);
            final_image_bytes = final_image_bytes.saturating_add(frame.bytes.len() as u64);
            trims.push(frame.trim);
            archive_entries.push(ArchiveBuildEntry {
                archive_path: format!(
                    "{}/{}",
                    part.name,
                    normalized_frame_name(idx, part.frames.len(), frame.format)
                ),
                bytes: frame.bytes,
            });
            frame_count += 1;
        }

        if trims.iter().any(Option::is_some) {
            let full = format!("{}x{}+0+0", effective_desc.width, effective_desc.height);
            let body: String = trims
                .iter()
                .map(|t| t.map_or_else(|| full.clone(), |t| t.to_string()) + "\n")
                .collect();
            archive_entries.push(ArchiveBuildEntry {
                archive_path: format!("{}/trim.txt", part.name),
                bytes: body.into_bytes(),
            });
        }

        if let Some(audio) = &part.audio_relative_path {
            let path = ProjectManifest::resolve_asset_path(project_dir, audio)?;
            archive_entries.push(ArchiveBuildEntry {
                archive_path: format!("{}/audio.wav", part.name),
                bytes: std::fs::read(path)?,
            });
        }
    }

    let (staged, inspection) =
        stage_bootanimation_zip(&archive_entries, dest_zip, CompressionMethod::Stored)?;
    drop(archive_entries);
    let validation = validate_archive_file(staged.path())?;
    if validation.outcome == ValidationOutcome::Invalid {
        return Err(CoreError::Pipeline(format!(
            "built archive failed verification and was discarded: {}",
            blocking_messages(&validation)
        )));
    }
    persist_over(staged, dest_zip)?;

    Ok(BuildReport {
        output_path: dest_zip.display().to_string(),
        output_size_bytes: inspection.archive_size_bytes,
        original_image_bytes,
        final_image_bytes,
        frame_count,
        part_count,
        width: effective_desc.width,
        height: effective_desc.height,
        fps: effective_desc.fps,
        transformations_applied,
        validation,
        invariants_verified: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::{import_archive_to_project, import_frame_sequence_dir};
    use crate::manifest::{ProjectPart, ResizeMode};
    use crate::model::TrimRect;
    use crate::validator::encode_solid_png;
    use image::{Rgba, RgbaImage};

    #[test]
    fn imports_frame_sequence_and_builds_stored_archive_without_touching_source() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("raw_frames");
        std::fs::create_dir_all(&src_dir).unwrap();

        let png_a = encode_solid_png(64, 64, [20, 40, 60, 255]).unwrap();
        let png_b = encode_solid_png(64, 64, [80, 100, 120, 255]).unwrap();
        std::fs::write(src_dir.join("frame_2.png"), &png_b).unwrap();
        std::fs::write(src_dir.join("frame_1.png"), &png_a).unwrap();

        let proj_dir = dir.path().join("my_proj");
        let manifest = import_frame_sequence_dir(&src_dir, &proj_dir, 60).unwrap();
        assert_eq!(manifest.parts[0].frames.len(), 2);
        assert!(manifest.parts[0].frames[0]
            .relative_path
            .ends_with("frame_1.png"));

        let out_zip = dir.path().join("bootanimation.zip");
        let report = build_project_to_archive(&manifest, &proj_dir, &out_zip).unwrap();
        assert!(report.invariants_verified);
        assert_eq!(report.frame_count, 2);
        assert_eq!(report.original_image_bytes, report.final_image_bytes);

        assert_eq!(std::fs::read(src_dir.join("frame_1.png")).unwrap(), png_a);
        assert_eq!(std::fs::read(src_dir.join("frame_2.png")).unwrap(), png_b);
    }

    #[test]
    fn explicit_transforms_and_trim_generation_work_and_pass_validator() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("raw");
        std::fs::create_dir_all(&src_dir).unwrap();

        let mut img = RgbaImage::from_pixel(64, 64, Rgba([0, 0, 0, 255]));
        for y in 16..32 {
            for x in 20..40 {
                img.put_pixel(x, y, Rgba([255, 128, 0, 255]));
            }
        }
        img.save(src_dir.join("000.png")).unwrap();

        let proj_dir = dir.path().join("proj");
        let mut manifest = import_frame_sequence_dir(&src_dir, &proj_dir, 30).unwrap();
        manifest.transforms.lossless_optimize_png = true;
        manifest.transforms.generate_trim_txt = true;

        let out_zip = dir.path().join("trimmed_boot.zip");
        let report = build_project_to_archive(&manifest, &proj_dir, &out_zip).unwrap();
        assert_eq!(report.validation.outcome, ValidationOutcome::Valid);

        let reimported =
            import_archive_to_project(&out_zip, &dir.path().join("reimported")).unwrap();
        assert_eq!(reimported.descriptor.width, 64);
        assert_eq!(
            reimported.parts[0].frames[0].trim,
            Some(TrimRect {
                width: 20,
                height: 16,
                x: 20,
                y: 16
            })
        );

        // Resizing the trimmed project yields full frames again, not stretched cut-outs.
        let mut resized = reimported;
        resized.transforms.resize = Some((128, 128, ResizeMode::Stretch));
        let out = dir.path().join("resized.zip");
        let report =
            build_project_to_archive(&resized, &dir.path().join("reimported"), &out).unwrap();
        assert_eq!(report.validation.outcome, ValidationOutcome::Valid);
        assert_eq!((report.width, report.height), (128, 128));
    }

    #[test]
    fn undeclared_parts_are_left_out_and_outputs_cannot_replace_directories() {
        let dir = tempfile::tempdir().unwrap();
        let src_dir = dir.path().join("raw");
        std::fs::create_dir_all(&src_dir).unwrap();
        std::fs::write(
            src_dir.join("0.png"),
            encode_solid_png(8, 8, [1, 2, 3, 255]).unwrap(),
        )
        .unwrap();
        let proj_dir = dir.path().join("proj");
        let mut manifest = import_frame_sequence_dir(&src_dir, &proj_dir, 30).unwrap();
        manifest.parts.push(ProjectPart {
            name: "unused".to_string(),
            frames: manifest.parts[0].frames.clone(),
            audio_relative_path: None,
        });
        let report =
            build_project_to_archive(&manifest, &proj_dir, &dir.path().join("o.zip")).unwrap();
        assert_eq!((report.part_count, report.frame_count), (1, 1));
        assert!(build_project_to_archive(&manifest, &proj_dir, &src_dir).is_err());
        assert!(src_dir.join("0.png").exists());
    }
}
