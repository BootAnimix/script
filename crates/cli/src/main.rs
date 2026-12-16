use bootanimix_core::{
    build_playback_schedule, build_project_to_archive, create_sample_project, detect_ffmpeg,
    export_magisk_module, export_preview_video_with_ffmpeg, holds_project,
    import_archive_to_project, import_to_project, inspect_zip_file, validate_archive_file,
    validate_project, DiagnosticSeverity, ExistingProject, FrameFormat, ImportOptions,
    PlaybackMode, ProjectManifest, RepeatCount, ResizeMode, RgbColor, ScheduleOptions,
    ValidationOutcome, MAX_DIMENSION,
};
use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Print a line to stdout, ending quietly when the reader has gone away.
///
/// `println!` panics on a closed pipe, which `bootanimix inspect x.zip | head`
/// would hit every time.
macro_rules! out {
    ($($arg:tt)*) => { write_line(format_args!($($arg)*)) };
}

fn write_line(args: std::fmt::Arguments) {
    if let Err(err) = writeln!(std::io::stdout().lock(), "{args}") {
        if err.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(0);
        }
        eprintln!("error: cannot write to stdout: {err}");
        std::process::exit(1);
    }
}

fn print_json<T: Serialize>(value: &T) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    out!("{text}");
    Ok(())
}

#[derive(Parser, Debug)]
#[command(
    name = "bootanimix",
    version,
    about = "Inspect, validate, import, preview, and package Android boot animations",
    after_help = "Exit codes: 0 success, 1 error, 2 the validated animation is invalid.\n\nNew here? Try:\n  bootanimix sample ./my-first-animation\n  bootanimix build ./my-first-animation --output bootanimation.zip"
)]
struct Cli {
    /// Emit machine-readable JSON output
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Inspect a bootanimation.zip archive without modifying it
    Inspect {
        /// Path to bootanimation.zip
        archive: PathBuf,
    },
    /// Validate a bootanimation.zip archive or project directory
    Validate {
        /// Path to bootanimation.zip or project directory / project.bootanimix.json
        target: PathBuf,
    },
    /// Import frames, a bootanimation.zip, a Magisk module, or a video into a project
    ///
    /// A folder may hold numbered PNG/JPG frames, one sub-folder per part, or an
    /// unpacked boot animation with its desc.txt.
    Import {
        /// Source folder, .zip archive, or video file
        source: PathBuf,
        /// Destination project directory
        #[arg(short, long)]
        output: PathBuf,
        /// Frame rate [default: 30, or the archive's own rate]
        #[arg(long)]
        fps: Option<u32>,
        /// Fit video frames into WIDTHxHEIGHT, with black bars if needed (e.g. 1080x2400)
        #[arg(long)]
        dimensions: Option<String>,
        /// Start time in seconds (video only)
        #[arg(long)]
        start: Option<f64>,
        /// End time in seconds (video only)
        #[arg(long)]
        end: Option<f64>,
        /// Replace the project already in the destination directory
        #[arg(long)]
        force: bool,
    },
    /// Create a small sample project to experiment with
    Sample {
        /// Destination project directory
        output: PathBuf,
        /// Replace the project already in the destination directory
        #[arg(long)]
        force: bool,
    },
    /// Build a validated, uncompressed (ZIP_STORED) bootanimation.zip from a project
    Build {
        /// Project directory or path to project.bootanimix.json
        project: PathBuf,
        /// Destination bootanimation.zip path
        #[arg(short, long)]
        output: PathBuf,
        /// Explicit resize WidthxHeight (e.g. 1080x2400)
        #[arg(long)]
        resize: Option<String>,
        /// Resize mode when --resize is used
        #[arg(long, value_enum, default_value_t = CliResizeMode::Contain)]
        resize_mode: CliResizeMode,
        /// Explicitly flatten alpha channel against #RRGGBB background
        #[arg(long)]
        flatten_alpha: Option<String>,
        /// Explicitly convert frames to png or jpg during build
        #[arg(long, value_enum)]
        format: Option<CliFrameFormat>,
        /// Apply verified lossless PNG recompression
        #[arg(long)]
        optimize_png: bool,
        /// Compute and emit trim.txt bounding boxes per part
        #[arg(long)]
        generate_trim: bool,
        /// Drop unrecognized desc.txt lines that came with an imported archive
        #[arg(long)]
        drop_unknown: bool,
    },
    /// Generate a playback schedule or MP4 preview video from a project or archive
    Preview {
        /// Project directory or bootanimation.zip
        target: PathBuf,
        /// Optional output MP4 path (requires FFmpeg)
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Maximum timeline ticks to schedule in preview window
        #[arg(long, default_value_t = 300, value_parser = parse_max_ticks)]
        max_ticks: usize,
        /// Simulate Android finishing boot at this tick
        #[arg(long)]
        boot_exit_tick: Option<usize>,
        /// Play infinite parts this many times, then simulate the end of boot
        #[arg(long, conflicts_with = "boot_exit_tick")]
        loop_limit: Option<u32>,
    },
    /// Export artifacts such as a flashable Magisk module
    Export {
        #[command(subcommand)]
        kind: ExportSubcommand,
    },
    /// Show summary information about a BootAnimix project
    Info {
        /// Project directory or path to project.bootanimix.json
        project: PathBuf,
    },
    /// Check local environment and optional dependencies (such as FFmpeg)
    Doctor,
}

#[derive(Subcommand, Debug)]
enum ExportSubcommand {
    /// Package a project into a flashable Magisk module ZIP with a verified inner bootanimation.zip
    Magisk {
        /// Project directory or path to project.bootanimix.json
        project: PathBuf,
        /// Destination Magisk module ZIP path
        #[arg(short, long)]
        output: PathBuf,
        /// Override Magisk module ID (^[a-zA-Z][a-zA-Z0-9._-]+$)
        #[arg(long)]
        id: Option<String>,
        /// Override Magisk module display name
        #[arg(long)]
        name: Option<String>,
        /// Override the module version text (e.g. v1.2.0)
        #[arg(long)]
        module_version: Option<String>,
        /// Override the numeric module version used for updates
        #[arg(long)]
        version_code: Option<u32>,
        /// Override the module author
        #[arg(long)]
        author: Option<String>,
        /// Override the module description
        #[arg(long)]
        description: Option<String>,
        /// Override system overlay target path (e.g. system/product/media/bootanimation.zip)
        #[arg(long)]
        target_path: Option<String>,
    },
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum CliResizeMode {
    Stretch,
    Contain,
    Crop,
}

impl From<CliResizeMode> for ResizeMode {
    fn from(v: CliResizeMode) -> Self {
        match v {
            CliResizeMode::Stretch => ResizeMode::Stretch,
            CliResizeMode::Contain => ResizeMode::Contain,
            CliResizeMode::Crop => ResizeMode::Crop,
        }
    }
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum CliFrameFormat {
    Png,
    Jpg,
}

impl From<CliFrameFormat> for FrameFormat {
    fn from(v: CliFrameFormat) -> Self {
        match v {
            CliFrameFormat::Png => FrameFormat::Png,
            CliFrameFormat::Jpg => FrameFormat::Jpeg,
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run_cli(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}

fn describe_mode(mode: PlaybackMode) -> String {
    match mode {
        PlaybackMode::PlayInterruptible => "p, stops when boot completes".to_string(),
        PlaybackMode::PlayToCompletion => "c, always plays to the end".to_string(),
        PlaybackMode::FadeOut(frames) => format!("f, fades out over {frames} frames"),
        PlaybackMode::SystemFallback => "device animation".to_string(),
    }
}

fn describe_repeat(repeat: RepeatCount) -> String {
    match repeat {
        RepeatCount::Infinite => "loops until boot completes".to_string(),
        RepeatCount::Finite(1) => "plays once".to_string(),
        RepeatCount::Finite(n) => format!("plays {n} times"),
    }
}

fn existing_policy(force: bool) -> ExistingProject {
    if force {
        ExistingProject::Replace
    } else {
        ExistingProject::Refuse
    }
}

fn print_warnings(manifest: &ProjectManifest) {
    for warning in &manifest.import_warnings {
        out!("Note: {warning}");
    }
}

fn run_cli(cli: Cli) -> Result<ExitCode, String> {
    match cli.command {
        Commands::Inspect { archive } => {
            let info = inspect_zip_file(&archive).map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&info)?;
                return Ok(ExitCode::SUCCESS);
            }
            out!("Archive: {}", archive.display());
            out!("Size:    {} bytes", info.archive_size_bytes);
            out!("Entries: {}", info.entries.len());
            match (&info.parsed_descriptor, &info.descriptor_error) {
                (Some(desc), _) => {
                    out!(
                        "Header:  {}x{} @ {} FPS (progress={})",
                        desc.width,
                        desc.height,
                        desc.fps,
                        desc.show_progress
                    );
                    out!("Parts:   {}", desc.parts.len());
                    for p in &desc.parts {
                        let count = info.part_frame_counts.get(&p.path).copied().unwrap_or(0);
                        out!(
                            "  - {}: {count} frames, {} ({}), pause {} frames",
                            p.path,
                            describe_repeat(p.repeat),
                            describe_mode(p.mode),
                            p.pause_frames
                        );
                    }
                }
                (None, Some(err)) => out!("WARNING: desc.txt cannot be read: {err}"),
                (None, None) => out!("WARNING: no desc.txt at the archive root"),
            }
            for (count, problem) in [
                (
                    info.compressed_entries.len(),
                    "compressed entries (must be Stored)",
                ),
                (info.duplicate_entries.len(), "duplicate entry names"),
                (info.unsafe_paths.len(), "unsafe entry paths"),
                (
                    info.descriptor_lints.len(),
                    "desc.txt problems (see `validate`)",
                ),
            ] {
                if count > 0 {
                    out!("WARNING: {count} {problem}");
                }
            }
        }

        Commands::Validate { target } => {
            let is_project = target.is_dir()
                || target
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"));
            let report = if is_project {
                let (manifest, dir) = load_project(&target)?;
                validate_project(&manifest, &dir)
            } else {
                validate_archive_file(&target)
            }
            .map_err(|e| e.to_string())?;

            if cli.json {
                print_json(&report)?;
            } else {
                out!(
                    "Outcome: {}",
                    match report.outcome {
                        ValidationOutcome::Valid => "valid",
                        ValidationOutcome::ValidWithWarnings => "valid, with warnings",
                        ValidationOutcome::Invalid => "INVALID",
                    }
                );
                out!(
                    "Frames:  {} ({} image bytes)",
                    report.performance.total_frames,
                    report.performance.total_image_bytes
                );
                for d in &report.diagnostics {
                    let label = match d.severity {
                        DiagnosticSeverity::Error => "error",
                        DiagnosticSeverity::Warning => "warning",
                        DiagnosticSeverity::Info => "note",
                    };
                    out!("\n{label} [{}]: {}", d.code, d.message);
                    out!("  fix: {}", d.remediation);
                }
            }
            if report.outcome == ValidationOutcome::Invalid {
                return Ok(ExitCode::from(2));
            }
        }

        Commands::Import {
            source,
            output,
            fps,
            dimensions,
            start,
            end,
            force,
        } => {
            let options = ImportOptions {
                fps,
                dimensions: dimensions
                    .as_deref()
                    .map(parse_dimensions_arg)
                    .transpose()?,
                start_seconds: start,
                end_seconds: end,
                existing: existing_policy(force),
                ffmpeg_binary: None,
            };
            if !force && holds_project(&output) {
                return Err(format!(
                    "'{}' already contains a project; pass --force to replace it",
                    output.display()
                ));
            }
            let manifest =
                import_to_project(&source, &output, &options).map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&manifest)?;
            } else {
                out!("Imported into {}", output.display());
                print_project_summary(&manifest);
                print_warnings(&manifest);
                out!(
                    "\nNext: bootanimix build {} --output bootanimation.zip",
                    output.display()
                );
            }
        }

        Commands::Sample { output, force } => {
            if !force && holds_project(&output) {
                return Err(format!(
                    "'{}' already contains a project; pass --force to replace it",
                    output.display()
                ));
            }
            let manifest = create_sample_project(&output).map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&manifest)?;
            } else {
                out!("Created a sample project in {}", output.display());
                print_project_summary(&manifest);
                out!(
                    "\nNext: bootanimix build {} --output bootanimation.zip",
                    output.display()
                );
            }
        }

        Commands::Build {
            project,
            output,
            resize,
            resize_mode,
            flatten_alpha,
            format,
            optimize_png,
            generate_trim,
            drop_unknown,
        } => {
            let (mut manifest, project_dir) = load_project(&project)?;
            if let Some(size) = resize {
                let (w, h) = parse_dimensions_arg(&size)?;
                manifest.transforms.resize = Some((w, h, resize_mode.into()));
            }
            if let Some(hex) = flatten_alpha {
                let color = RgbColor::parse_hex(&hex)
                    .ok_or_else(|| format!("invalid hex color '{hex}' (expected #RRGGBB)"))?;
                manifest.transforms.flatten_alpha_to = Some(color);
            }
            if let Some(format) = format {
                manifest.transforms.convert_format = Some(format.into());
            }
            manifest.transforms.lossless_optimize_png |= optimize_png;
            manifest.transforms.generate_trim_txt |= generate_trim;
            if drop_unknown {
                manifest.descriptor.preserved_directives.clear();
            }

            let report = build_project_to_archive(&manifest, &project_dir, &output)
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&report)?;
            } else {
                out!("Built {}", report.output_path);
                out!(
                    "{} frames in {} parts, {}x{} @ {} FPS, {} bytes. Uncompressed storage verified.",
                    report.frame_count,
                    report.part_count,
                    report.width,
                    report.height,
                    report.fps,
                    report.output_size_bytes
                );
                let problems = report
                    .validation
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == DiagnosticSeverity::Warning);
                for d in problems {
                    out!("warning [{}]: {}", d.code, d.message);
                }
            }
        }

        Commands::Preview {
            target,
            output,
            max_ticks,
            boot_exit_tick,
            loop_limit,
        } => {
            let temp_project;
            let is_archive = target
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
            let (manifest, project_dir) = if is_archive {
                temp_project = tempfile::tempdir().map_err(|e| e.to_string())?;
                let manifest = import_archive_to_project(&target, temp_project.path())
                    .map_err(|e| e.to_string())?;
                (manifest, temp_project.path().to_path_buf())
            } else {
                load_project(&target)?
            };

            let options = ScheduleOptions {
                max_window_ticks: max_ticks,
                selected_part_only: None,
                simulated_boot_exit_tick: boot_exit_tick,
                infinite_loop_limit: loop_limit,
            };
            let schedule = match &output {
                Some(video) => {
                    export_preview_video_with_ffmpeg(&manifest, &project_dir, video, options, None)
                        .map_err(|e| e.to_string())?
                }
                None => build_playback_schedule(&manifest, options),
            };

            if cli.json {
                print_json(&schedule)?;
            } else {
                if let Some(video) = &output {
                    out!("Wrote {}", video.display());
                }
                out!(
                    "{}x{} @ {} FPS, {} frames shown{}",
                    schedule.width,
                    schedule.height,
                    schedule.fps,
                    schedule.frames.len(),
                    if schedule.window_capped {
                        " (cut off at --max-ticks)"
                    } else {
                        ""
                    }
                );
                match schedule.finite_duration_seconds {
                    Some(seconds) => out!("Duration: {seconds:.2}s"),
                    None => out!("Duration: loops until boot completes"),
                }
                for warning in &schedule.fidelity_warnings {
                    out!("Note: {warning}");
                }
            }
        }

        Commands::Export {
            kind:
                ExportSubcommand::Magisk {
                    project,
                    output,
                    id,
                    name,
                    module_version,
                    version_code,
                    author,
                    description,
                    target_path,
                },
        } => {
            let (mut manifest, project_dir) = load_project(&project)?;
            let settings = &mut manifest.magisk;
            for (field, value) in [
                (&mut settings.module_id, id),
                (&mut settings.module_name, name),
                (&mut settings.version, module_version),
                (&mut settings.author, author),
                (&mut settings.description, description),
                (&mut settings.target_path, target_path),
            ] {
                if let Some(value) = value {
                    *field = value;
                }
            }
            if let Some(code) = version_code {
                settings.version_code = code;
            }
            let report = export_magisk_module(&manifest, &project_dir, &output)
                .map_err(|e| e.to_string())?;
            if cli.json {
                print_json(&report)?;
            } else {
                out!("Exported Magisk module {}", report.module_zip_path);
                out!("Module ID: {}", report.module_id);
                out!("Replaces:  /{}", report.target_overlay_path);
                out!("");
                for (index, step) in report.install_instructions.iter().enumerate() {
                    out!("{}. {step}", index + 1);
                }
            }
        }

        Commands::Info { project } => {
            let (manifest, project_dir) = load_project(&project)?;
            if cli.json {
                print_json(&manifest)?;
            } else {
                out!("Project:    {} ({})", manifest.name, project_dir.display());
                print_project_summary(&manifest);
            }
        }

        Commands::Doctor => {
            let ff = detect_ffmpeg(None);
            if cli.json {
                print_json(&ff)?;
            } else {
                out!("BootAnimix {}", env!("CARGO_PKG_VERSION"));
                out!(
                    "Project format: version {}",
                    bootanimix_core::CURRENT_SCHEMA_VERSION
                );
                match ff.version_line {
                    Some(version) => out!("FFmpeg: {version}"),
                    None => out!(
                        "FFmpeg: not found. Video import and MP4 previews are unavailable; everything else works."
                    ),
                }
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn print_project_summary(manifest: &ProjectManifest) {
    let desc = &manifest.descriptor;
    out!(
        "Resolution: {}x{} @ {} FPS",
        desc.width,
        desc.height,
        desc.fps
    );
    out!("Parts:      {}", desc.parts.len());
    for decl in &desc.parts {
        let frames = manifest.part(&decl.path).map_or(0, |p| p.frames.len());
        out!(
            "  - {}: {frames} frames, {}",
            decl.path,
            describe_repeat(decl.repeat)
        );
    }
}

fn load_project(path: &Path) -> Result<(ProjectManifest, PathBuf), String> {
    ProjectManifest::load_project(path).map_err(|e| e.to_string())
}

fn parse_dimensions_arg(raw: &str) -> Result<(u32, u32), String> {
    let (w_s, h_s) = raw
        .split_once('x')
        .or_else(|| raw.split_once('X'))
        .ok_or_else(|| {
            format!("invalid dimensions '{raw}' (expected WIDTHxHEIGHT, e.g. 1080x2400)")
        })?;
    let w: u32 = w_s
        .parse()
        .map_err(|_| format!("invalid width in '{raw}'"))?;
    let h: u32 = h_s
        .parse()
        .map_err(|_| format!("invalid height in '{raw}'"))?;
    if !(1..=MAX_DIMENSION).contains(&w) || !(1..=MAX_DIMENSION).contains(&h) {
        return Err(format!(
            "dimensions must be between 1 and {MAX_DIMENSION}, got {w}x{h}"
        ));
    }
    Ok((w, h))
}

fn parse_max_ticks(raw: &str) -> Result<usize, String> {
    match raw.parse() {
        Ok(ticks @ 1..=100_000) => Ok(ticks),
        _ => Err("expected a number between 1 and 100000".to_string()),
    }
}
