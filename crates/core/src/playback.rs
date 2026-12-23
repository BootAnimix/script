//! Frame-accurate model of `BootAnimation::playAnimation`, plus MP4 rendering.

use crate::error::CoreError;
use crate::ffmpeg::{detect_ffmpeg, ffmpeg_command};
use crate::manifest::{FrameAssetRef, ProjectManifest, ProjectPart};
use crate::model::{PartDeclaration, PlaybackMode, RepeatCount, RgbColor, TrimRect};
use crate::transform::{decode, place_on_canvas};
use crate::util::{persist_over, temp_file_beside};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::Path;
use std::process::Stdio;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScheduledFrame {
    pub timeline_tick: usize,
    pub timestamp_seconds: f64,
    pub part_index: usize,
    pub part_name: String,
    pub loop_iteration: u32,
    pub frame_index_in_part: usize,
    pub relative_path: String,
    pub is_pause_hold: bool,
    pub fade_opacity: f32,
    pub background_color: RgbColor,
    pub trim: Option<TrimRect>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackSchedule {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub is_infinite: bool,
    /// Only populated when the animation ends by itself or the boot exit is simulated.
    /// Never invents a fake finite duration for infinite loops.
    pub finite_duration_seconds: Option<f64>,
    pub window_capped: bool,
    /// Tick at which the simulated device finished booting, if it did.
    #[serde(default)]
    pub boot_exit_tick: Option<usize>,
    pub frames: Vec<ScheduledFrame>,
    pub fidelity_warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleOptions {
    /// Maximum number of timeline ticks to materialize in the preview window (e.g. 600 ticks).
    pub max_window_ticks: usize,
    /// Optional filter to preview only a single part index.
    pub selected_part_only: Option<usize>,
    /// Optional simulated tick at which `service.bootanim.exit` fires (to preview `p`/`f`/`c` interruption).
    pub simulated_boot_exit_tick: Option<usize>,
    /// Play an infinite part this many times, then simulate the end of boot so
    /// the parts behind it can be seen. `None` loops until the window is full.
    pub infinite_loop_limit: Option<u32>,
}

impl Default for ScheduleOptions {
    fn default() -> Self {
        Self {
            max_window_ticks: 600,
            selected_part_only: None,
            simulated_boot_exit_tick: None,
            infinite_loop_limit: None,
        }
    }
}

/// Playback state that carries across parts, named after `playAnimation`.
struct Simulation {
    exit_tick: Option<usize>,
    /// Frames already faded; only the first interrupted `f` part fades.
    faded_frames: u32,
    fading_done: bool,
}

impl Simulation {
    fn exited(&self, tick: usize) -> bool {
        self.exit_tick.is_some_and(|exit| tick >= exit)
    }

    /// Mirrors `shouldStopPlayingPart`.
    fn should_stop(&self, mode: PlaybackMode, tick: usize) -> bool {
        self.exited(tick)
            && match mode {
                PlaybackMode::PlayToCompletion => false,
                PlaybackMode::FadeOut(length) => length == 0 || self.fading_done,
                PlaybackMode::PlayInterruptible | PlaybackMode::SystemFallback => true,
            }
    }

    fn next_opacity(&mut self, mode: PlaybackMode, tick: usize) -> f32 {
        match mode {
            PlaybackMode::FadeOut(length) if length > 0 && self.exited(tick) => {
                self.faded_frames += 1;
                self.fading_done = self.faded_frames >= length;
                1.0 - self.faded_frames as f32 / length as f32
            }
            _ => 1.0,
        }
    }
}

/// Build a deterministic frame playback schedule from a `ProjectManifest`.
/// Does not load any image buffers into RAM — schedules lightweight asset references and timestamps.
pub fn build_playback_schedule(
    manifest: &ProjectManifest,
    options: ScheduleOptions,
) -> PlaybackSchedule {
    let desc = &manifest.descriptor;
    let fps = desc.fps.max(1);
    let selected: Vec<(usize, &PartDeclaration)> = desc
        .parts
        .iter()
        .enumerate()
        .filter(|(idx, _)| options.selected_part_only.is_none_or(|sel| sel == *idx))
        .collect();

    let playable: Vec<(usize, &PartDeclaration, &ProjectPart)> = selected
        .iter()
        .filter(|(_, decl)| !decl.is_system())
        .filter_map(|(idx, decl)| Some((*idx, *decl, manifest.part(&decl.path)?)))
        .filter(|(_, _, part)| !part.frames.is_empty())
        .collect();
    let is_infinite = playable
        .iter()
        .any(|(_, decl, _)| decl.repeat == RepeatCount::Infinite);

    let mut frames: Vec<ScheduledFrame> = Vec::new();
    let mut window_capped = false;
    let mut sim = Simulation {
        exit_tick: options.simulated_boot_exit_tick,
        faded_frames: 0,
        fading_done: false,
    };

    'parts: for (part_index, decl, part) in &playable {
        let background = decl.background_color.unwrap_or(RgbColor::new(0, 0, 0));
        let scheduled =
            |tick: usize, index: usize, is_pause_hold: bool, fade_opacity: f32, iteration: u32| {
                let frame = &part.frames[index];
                ScheduledFrame {
                    timeline_tick: tick,
                    timestamp_seconds: tick as f64 / fps as f64,
                    part_index: *part_index,
                    part_name: decl.path.clone(),
                    loop_iteration: iteration,
                    frame_index_in_part: index,
                    relative_path: frame.relative_path.clone(),
                    is_pause_hold,
                    fade_opacity,
                    background_color: background,
                    trim: frame.trim,
                }
            };
        let mut iteration = 0u32;
        loop {
            let still_fading = sim.faded_frames > 0 && !sim.fading_done;
            let plays_left = match decl.repeat {
                RepeatCount::Infinite => true,
                RepeatCount::Finite(count) => iteration < count,
            };
            if !(plays_left || still_fading) || sim.should_stop(decl.mode, frames.len()) {
                break;
            }

            for index in 0..part.frames.len() {
                let tick = frames.len();
                if tick >= options.max_window_ticks {
                    window_capped = true;
                    break 'parts;
                }
                if sim.should_stop(decl.mode, tick) {
                    break;
                }
                let opacity = sim.next_opacity(decl.mode, tick);
                frames.push(scheduled(tick, index, false, opacity, iteration));
            }
            for _ in 0..decl.pause_frames {
                let tick = frames.len();
                if sim.exited(tick) {
                    break; // Android cuts the pause short once boot completes.
                }
                if tick >= options.max_window_ticks {
                    window_capped = true;
                    break 'parts;
                }
                frames.push(scheduled(tick, part.frames.len() - 1, true, 1.0, iteration));
            }
            iteration = iteration.saturating_add(1);

            if decl.repeat == RepeatCount::Infinite {
                // An infinite part that cannot fade ends once boot is complete, even a `c` part.
                let fades = matches!(decl.mode, PlaybackMode::FadeOut(n) if n > 0);
                if sim.exited(frames.len()) && !fades {
                    break;
                }
                if sim.exit_tick.is_none()
                    && options.infinite_loop_limit.is_some_and(|n| iteration >= n)
                {
                    if options.selected_part_only.is_some() {
                        break;
                    }
                    sim.exit_tick = Some(frames.len());
                }
            }
        }
    }

    let exit_tick = sim
        .exit_tick
        .filter(|_| options.selected_part_only.is_none());
    let finite_duration_seconds = if is_infinite && options.simulated_boot_exit_tick.is_none() {
        None
    } else if !window_capped {
        Some(frames.len() as f64 / fps as f64)
    } else if options.simulated_boot_exit_tick.is_none() {
        // Longer than the window, but still exactly known.
        let ticks: u64 = playable
            .iter()
            .map(|(_, decl, part)| {
                (part.frames.len() as u64 + decl.pause_frames as u64)
                    .saturating_mul(decl.repeat.to_raw() as u64)
            })
            .fold(0, u64::saturating_add);
        Some(ticks as f64 / fps as f64)
    } else {
        None
    };

    PlaybackSchedule {
        width: desc.width,
        height: desc.height,
        fps,
        is_infinite,
        finite_duration_seconds,
        window_capped,
        boot_exit_tick: exit_tick,
        frames,
        fidelity_warnings: fidelity_warnings(manifest, &selected),
    }
}

/// What a desktop preview cannot show faithfully.
fn fidelity_warnings(
    manifest: &ProjectManifest,
    selected: &[(usize, &PartDeclaration)],
) -> Vec<String> {
    let mut warnings = Vec::new();
    if manifest.descriptor.show_progress {
        warnings.push(
            "The boot percentage comes from Android while it starts, so the preview does not draw it."
                .to_string(),
        );
    }
    if manifest.descriptor.dynamic_colors.is_some() {
        warnings.push(
            "Dynamic colours are applied by Android from the user's wallpaper. The preview shows the raw colour masks."
                .to_string(),
        );
    }
    for (_, decl) in selected {
        if decl.is_system() {
            warnings.push(
                "The $SYSTEM part plays the device's own animation and is skipped in the preview."
                    .to_string(),
            );
        }
        if decl.clock.is_some() {
            warnings.push(format!(
                "Part '{}' shows a clock on watches. The preview does not draw it.",
                decl.path
            ));
        }
        if manifest
            .part(&decl.path)
            .is_some_and(|p| p.audio_relative_path.is_some())
        {
            warnings.push(format!(
                "Part '{}' has a boot sound. The preview is silent, and many devices mute it.",
                decl.path
            ));
        }
    }
    warnings
}

/// Compose one scheduled frame the way the device shows it, at animation size.
pub fn render_frame(
    project_dir: &Path,
    frame: &ScheduledFrame,
    canvas: (u32, u32),
) -> Result<RgbaImage, CoreError> {
    let asset = FrameAssetRef {
        relative_path: frame.relative_path.clone(),
        trim: frame.trim,
    };
    compose_frame(
        project_dir,
        &asset,
        frame.background_color,
        frame.fade_opacity,
        canvas,
    )
}

/// Draw a frame over its background, at animation size.
pub(crate) fn compose_frame(
    project_dir: &Path,
    frame: &FrameAssetRef,
    bg: RgbColor,
    opacity: f32,
    canvas: (u32, u32),
) -> Result<RgbaImage, CoreError> {
    let path = ProjectManifest::resolve_asset_path(project_dir, &frame.relative_path)?;
    let bytes = std::fs::read(&path)?;
    let layer = place_on_canvas(&decode(&bytes)?.to_rgba8(), frame.trim, canvas);
    let mut out = RgbaImage::from_pixel(canvas.0, canvas.1, Rgba([bg.r, bg.g, bg.b, 255]));
    for (dst, src) in out.pixels_mut().zip(layer.pixels()) {
        let alpha = src[3] as f32 / 255.0 * opacity;
        for c in 0..3 {
            dst[c] = (src[c] as f32 * alpha + dst[c] as f32 * (1.0 - alpha)).round() as u8;
        }
    }
    Ok(out)
}

/// Render a preview MP4 of the animation, including backgrounds, trims and fades.
/// Never claims to be the authoritative bootanimation artifact.
pub fn export_preview_video_with_ffmpeg(
    manifest: &ProjectManifest,
    project_dir: &Path,
    output_mp4: &Path,
    options: ScheduleOptions,
    ffmpeg_bin: Option<&str>,
) -> Result<PlaybackSchedule, CoreError> {
    let ff = detect_ffmpeg(ffmpeg_bin);
    if !ff.available {
        return Err(CoreError::Ffmpeg(
            "ffmpeg is required to export a preview video; install FFmpeg and try again"
                .to_string(),
        ));
    }
    let schedule = build_playback_schedule(manifest, options);
    if schedule.frames.is_empty() {
        return Err(CoreError::Pipeline(
            "the animation has no frames to render".to_string(),
        ));
    }

    let extension = output_mp4
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp4");
    let temp = temp_file_beside(output_mp4, &format!(".{extension}"))?;
    let canvas = (schedule.width, schedule.height);
    let mut child = ffmpeg_command(&ff.binary_path)
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "rawvideo", "-pix_fmt", "rgba"])
        .args(["-s", &format!("{}x{}", canvas.0, canvas.1)])
        .args(["-r", &schedule.fps.to_string(), "-i", "-"])
        // H.264 with 4:2:0 chroma only supports even dimensions.
        .args(["-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p"])
        .args(["-c:v", "libx264", "-crf", "18", "-movflags", "+faststart"])
        .arg(std::path::absolute(temp.path())?)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| CoreError::Ffmpeg(format!("failed to start ffmpeg: {e}")))?;

    // Drain stderr concurrently, or a chatty FFmpeg would block on a full pipe.
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });

    let mut stdin = child.stdin.take().expect("stdin is piped");
    let mut feed = || -> Result<(), CoreError> {
        let mut last: Option<((&str, u32), RgbaImage)> = None;
        for frame in &schedule.frames {
            let key = (frame.relative_path.as_str(), frame.fade_opacity.to_bits());
            if last.as_ref().is_none_or(|(k, _)| *k != key) {
                last = Some((key, render_frame(project_dir, frame, canvas)?));
            }
            if let Some((_, pixels)) = &last {
                stdin.write_all(pixels.as_raw())?;
            }
        }
        Ok(())
    };
    let fed = feed();
    drop(stdin);
    let status = child.wait()?;
    let errors = errors.join().unwrap_or_default();

    if !status.success() {
        return Err(CoreError::Ffmpeg(format!(
            "ffmpeg preview export failed: {}",
            errors.trim().lines().last().unwrap_or("unknown error")
        )));
    }
    fed?;
    persist_over(temp, output_mp4)?;
    Ok(schedule)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{
        FrameAssetRef, MagiskExportSettings, ProjectPart, SamsungExportSettings, TransformSettings,
        CURRENT_SCHEMA_VERSION,
    };
    use crate::model::{AnimationDescriptor, PartDeclaration};

    fn sample_manifest(repeat_part1: RepeatCount, mode_part1: PlaybackMode) -> ProjectManifest {
        ProjectManifest {
            schema_version: CURRENT_SCHEMA_VERSION,
            name: "sched_test".to_string(),
            descriptor: AnimationDescriptor {
                width: 100,
                height: 100,
                fps: 10,
                show_progress: true,
                dynamic_colors: None,
                parts: vec![
                    PartDeclaration {
                        mode: PlaybackMode::PlayInterruptible,
                        repeat: RepeatCount::Finite(2),
                        pause_frames: 1,
                        path: "part0".to_string(),
                        background_color: None,
                        clock: None,
                    },
                    PartDeclaration {
                        mode: mode_part1,
                        repeat: repeat_part1,
                        pause_frames: 0,
                        path: "part1".to_string(),
                        background_color: Some(RgbColor::new(16, 32, 48)),
                        clock: None,
                    },
                ],
                preserved_directives: vec![],
            },
            parts: vec![
                ProjectPart {
                    name: "part0".to_string(),
                    frames: vec![
                        FrameAssetRef {
                            relative_path: "assets/part0/00.png".to_string(),
                            trim: None,
                        },
                        FrameAssetRef {
                            relative_path: "assets/part0/01.png".to_string(),
                            trim: None,
                        },
                    ],
                    audio_relative_path: None,
                },
                ProjectPart {
                    name: "part1".to_string(),
                    frames: vec![FrameAssetRef {
                        relative_path: "assets/part1/00.png".to_string(),
                        trim: None,
                    }],
                    audio_relative_path: None,
                },
            ],
            transforms: TransformSettings::default(),
            magisk: MagiskExportSettings::default(),
            samsung: SamsungExportSettings::default(),
            source_archive: None,
            import_warnings: vec![],
        }
    }

    #[test]
    fn finite_schedule_computes_repeats_and_pause_holds_accurately() {
        let manifest = sample_manifest(RepeatCount::Finite(3), PlaybackMode::PlayToCompletion);
        let sched = build_playback_schedule(&manifest, ScheduleOptions::default());

        // part0: 2 loops * (2 frames + 1 pause frame) = 6 ticks
        // part1: 3 loops * (1 frame + 0 pause) = 3 ticks -> total 9 ticks @ 10fps = 0.9s
        assert!(!sched.is_infinite);
        assert_eq!(sched.frames.len(), 9);
        assert_eq!(sched.finite_duration_seconds, Some(0.9));
        assert!(sched.frames[2].is_pause_hold);
        assert!(sched.frames[5].is_pause_hold);
        assert!(!sched.fidelity_warnings.is_empty());
    }

    #[test]
    fn infinite_loop_does_not_invent_finite_duration_and_caps_at_window() {
        let manifest = sample_manifest(RepeatCount::Infinite, PlaybackMode::PlayInterruptible);
        let sched = build_playback_schedule(
            &manifest,
            ScheduleOptions {
                max_window_ticks: 25,
                ..Default::default()
            },
        );
        assert!(sched.is_infinite);
        assert_eq!(sched.finite_duration_seconds, None);
        assert!(sched.window_capped);
        assert_eq!(sched.frames.len(), 25);
    }

    #[test]
    fn fade_out_part_fades_when_interrupted() {
        let manifest = sample_manifest(RepeatCount::Infinite, PlaybackMode::FadeOut(3));
        let sched = build_playback_schedule(
            &manifest,
            ScheduleOptions {
                max_window_ticks: 50,
                simulated_boot_exit_tick: Some(7),
                ..Default::default()
            },
        );
        // part0 takes ticks 0..6, part1 starts at tick 6, interrupted at tick 7 -> 3 fade frames (ticks 7, 8, 9)
        assert_eq!(sched.frames.len(), 10);
        assert!(sched.frames[7].fade_opacity < 1.0);
        assert!(sched.frames[9].fade_opacity < sched.frames[7].fade_opacity);
        assert_eq!(sched.frames[9].fade_opacity, 0.0);
    }

    #[test]
    fn loop_limit_reveals_the_parts_behind_an_infinite_one() {
        let mut manifest = sample_manifest(RepeatCount::Infinite, PlaybackMode::PlayInterruptible);
        for (name, mode) in [
            ("skipped", PlaybackMode::PlayInterruptible),
            ("outro", PlaybackMode::PlayToCompletion),
        ] {
            let mut decl = PartDeclaration::simple(name);
            decl.mode = mode;
            decl.pause_frames = 5;
            manifest.descriptor.parts.push(decl);
            let mut part = manifest.parts[0].clone();
            part.name = name.to_string();
            manifest.parts.push(part);
        }
        let sched = build_playback_schedule(
            &manifest,
            ScheduleOptions {
                infinite_loop_limit: Some(2),
                ..Default::default()
            },
        );
        // 6 ticks of part0, 2 loops of part1, then only the `c` part, without its pause.
        assert_eq!(sched.boot_exit_tick, Some(8));
        let names: Vec<&str> = sched.frames.iter().map(|f| f.part_name.as_str()).collect();
        assert_eq!(names[6..], ["part1", "part1", "outro", "outro"]);
        assert!(sched.is_infinite);
        assert_eq!(sched.finite_duration_seconds, None);
    }

    #[test]
    fn fade_part_reached_after_boot_still_fades_once() {
        let mut manifest = sample_manifest(RepeatCount::Finite(1), PlaybackMode::FadeOut(2));
        let mut second = manifest.descriptor.parts[1].clone();
        second.mode = PlaybackMode::FadeOut(4);
        manifest.descriptor.parts.push(second);
        let sched = build_playback_schedule(
            &manifest,
            ScheduleOptions {
                simulated_boot_exit_tick: Some(1),
                ..Default::default()
            },
        );
        // One frame of part0, then a two-frame fade of the one-frame part; the second `f` is skipped.
        let opacities: Vec<f32> = sched.frames.iter().map(|f| f.fade_opacity).collect();
        assert_eq!(opacities, vec![1.0, 0.5, 0.0]);
    }

    #[test]
    fn capped_window_still_reports_the_real_duration() {
        let manifest = sample_manifest(RepeatCount::Finite(100), PlaybackMode::PlayToCompletion);
        let sched = build_playback_schedule(
            &manifest,
            ScheduleOptions {
                max_window_ticks: 10,
                ..Default::default()
            },
        );
        assert!(sched.window_capped);
        assert_eq!(sched.finite_duration_seconds, Some(10.6));
    }

    #[test]
    fn preview_video_handles_trims_alpha_and_odd_sizes() {
        if !detect_ffmpeg(None).available {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest(RepeatCount::Finite(1), PlaybackMode::FadeOut(2));
        manifest.descriptor.width = 33;
        manifest.descriptor.height = 21;
        for part in &mut manifest.parts {
            for frame in &mut part.frames {
                let path = dir.path().join(&frame.relative_path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                let png = crate::encode_solid_png(5, 4, [250, 10, 10, 128]).unwrap();
                std::fs::write(path, png).unwrap();
                frame.trim = TrimRect::parse_line("5x4+3+2");
            }
        }
        let out = dir.path().join("it's 100%.mp4");
        export_preview_video_with_ffmpeg(&manifest, dir.path(), &out, Default::default(), None)
            .unwrap();
        assert!(std::fs::metadata(&out).unwrap().len() > 500);

        let background = manifest.descriptor.parts[1].background_color.unwrap();
        let sched = build_playback_schedule(&manifest, ScheduleOptions::default());
        let last = render_frame(dir.path(), sched.frames.last().unwrap(), (33, 21)).unwrap();
        assert_eq!(last.get_pixel(0, 0)[2], background.b);
        assert!(last.get_pixel(4, 3)[0] > 100);
    }
}
