//! A small generated animation for trying things out.
//!
//! It is only ever created on request, and shows the three building blocks of
//! a good boot animation: an intro, a loop that waits for Android, and an
//! outro that always plays to the end.

use crate::error::CoreError;
use crate::import::{import_to_project, ExistingProject, ImportOptions};
use crate::manifest::{ProjectManifest, MANIFEST_FILE_NAME};
use crate::model::{PlaybackMode, RepeatCount};
use crate::transform::encode_png;
use crate::util::parallel_map;
use image::{Rgba, RgbaImage};
use std::f32::consts::TAU;
use std::path::Path;

const WIDTH: u32 = 360;
const HEIGHT: u32 = 780;
const INTRO_FRAMES: usize = 24;
const LOOP_FRAMES: usize = 36;
const OUTRO_FRAMES: usize = 20;

/// Generate the sample project in `project_dir`, replacing an earlier sample.
pub fn create_sample_project(project_dir: &Path) -> Result<ProjectManifest, CoreError> {
    let source = tempfile::tempdir()?;
    for (part, count) in [
        ("part0", INTRO_FRAMES),
        ("part1", LOOP_FRAMES),
        ("part2", OUTRO_FRAMES),
    ] {
        let dir = source.path().join(part);
        std::fs::create_dir(&dir)?;
        let indices: Vec<usize> = (0..count).collect();
        for result in parallel_map(&indices, |_, &i| -> Result<(), CoreError> {
            let image = draw(ring_for(part, i as f32 / count as f32, i + 1 == count));
            std::fs::write(dir.join(format!("{i:05}.png")), encode_png(&image, false)?)?;
            Ok(())
        }) {
            result?;
        }
    }

    let options = ImportOptions {
        fps: Some(30),
        existing: ExistingProject::Replace,
        ..Default::default()
    };
    let mut manifest = import_to_project(source.path(), project_dir, &options)?;
    manifest.name = "Sample animation".to_string();
    manifest.descriptor.parts[1].repeat = RepeatCount::Infinite;
    manifest.descriptor.parts[2].mode = PlaybackMode::PlayToCompletion;
    manifest.descriptor.parts[2].pause_frames = 6;
    manifest.save_to_file(&project_dir.join(MANIFEST_FILE_NAME))?;
    Ok(manifest)
}

struct Ring {
    /// Start angle and length of the arc, in turns.
    start: f32,
    sweep: f32,
    radius: f32,
    opacity: f32,
}

fn ring_for(part: &str, t: f32, is_last: bool) -> Ring {
    const ARC: f32 = 0.72;
    const RADIUS: f32 = 82.0;
    let ease = |t: f32| 1.0 - (1.0 - t).powi(3);
    match part {
        "part0" => Ring {
            start: 0.0,
            sweep: ARC * ease(t),
            radius: RADIUS,
            opacity: ease(t),
        },
        "part1" => Ring {
            start: t,
            sweep: ARC,
            radius: RADIUS,
            opacity: 1.0,
        },
        _ => Ring {
            start: 0.0,
            sweep: ARC + (1.0 - ARC) * ease((t * 1.6).min(1.0)),
            radius: RADIUS + 60.0 * t * t,
            opacity: if is_last { 0.0 } else { 1.0 - t * t },
        },
    }
}

/// Render an anti-aliased gradient arc with round caps on black.
fn draw(ring: Ring) -> RgbaImage {
    const HALF_WIDTH: f32 = 13.0;
    const STOPS: [[f32; 3]; 4] = [
        [250.0, 77.0, 86.0],
        [238.0, 83.0, 150.0],
        [165.0, 110.0, 255.0],
        [120.0, 169.0, 255.0],
    ];
    let (cx, cy) = (WIDTH as f32 / 2.0, HEIGHT as f32 / 2.0);
    let point = |turn: f32| {
        let a = turn * TAU;
        (ring.radius * a.cos(), ring.radius * a.sin())
    };
    let caps = [point(ring.start), point(ring.start + ring.sweep)];

    RgbaImage::from_fn(WIDTH, HEIGHT, |px, py| {
        let (x, y) = (px as f32 + 0.5 - cx, py as f32 + 0.5 - cy);
        let turn = (y.atan2(x) / TAU - ring.start).rem_euclid(1.0);
        let distance = if turn <= ring.sweep {
            (x.hypot(y) - ring.radius).abs()
        } else {
            caps.iter()
                .map(|(cx, cy)| (x - cx).hypot(y - cy))
                .fold(f32::MAX, f32::min)
        };
        let coverage = (HALF_WIDTH + 0.5 - distance).clamp(0.0, 1.0) * ring.opacity;
        let position = ((x + y) / (2.6 * ring.radius) + 0.5).clamp(0.0, 1.0) * 3.0;
        let stop = (position as usize).min(2);
        let mix = position - stop as f32;
        let channel = |c: usize| {
            let color = STOPS[stop][c] * (1.0 - mix) + STOPS[stop + 1][c] * mix;
            (color * coverage).round() as u8
        };
        Rgba([channel(0), channel(1), channel(2), 255])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validator::{validate_project, ValidationOutcome};

    #[test]
    fn sample_is_valid_and_can_be_recreated() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("sample");
        create_sample_project(&project).unwrap();
        let manifest = create_sample_project(&project).unwrap();
        assert_eq!(manifest.parts.len(), 3);
        let report = validate_project(&manifest, &project).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::Valid, "{report:?}");
        let (loaded, _) = ProjectManifest::load_project(&project).unwrap();
        assert_eq!(loaded, manifest);
    }
}
