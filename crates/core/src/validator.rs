use crate::archive::{
    extract_inner_animation, inspect_zip_file, is_safe_archive_entry_path, split_entry_path,
    ArchiveContent, ArchiveInspection, MAX_SINGLE_ENTRY_BYTES,
};
use crate::descriptor::validate_part_name;
use crate::error::CoreError;
use crate::frames::{order_frame_names, FrameFormat};
use crate::manifest::ProjectManifest;
use crate::model::{AnimationDescriptor, PlaybackMode, RepeatCount, TrimRect};
use crate::qmg::{frame_limit_bytes, is_qmg_file_name, QmgReader};
use crate::samsung::SamsungClipRole;
use crate::util::parallel_map;
use image::{ColorType, GenericImageView};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use zip::ZipArchive;
use DiagnosticSeverity::{Error, Info, Warning};

/// Largest width or height accepted for an animation or a frame.
pub const MAX_DIMENSION: u32 = 16_384;
/// Highest frame rate accepted for a project.
pub const MAX_FPS: u32 = 240;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationOutcome {
    Valid,
    ValidWithWarnings,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub severity: DiagnosticSeverity,
    pub message: String,
    pub file_or_part: Option<String>,
    pub line: Option<usize>,
    pub remediation: String,
    pub blocks_export: bool,
}

impl Diagnostic {
    fn new(
        severity: DiagnosticSeverity,
        code: &str,
        target: Option<&str>,
        message: impl Into<String>,
        remediation: impl Into<String>,
    ) -> Self {
        Self {
            code: code.to_string(),
            severity,
            message: message.into(),
            file_or_part: target.map(str::to_string),
            line: None,
            remediation: remediation.into(),
            blocks_export: severity == Error,
        }
    }

    fn at_line(mut self, line: usize) -> Self {
        self.line = Some(line);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerformanceSummary {
    pub total_frames: usize,
    pub total_image_bytes: u64,
    pub archive_size_bytes: u64,
    pub per_part_frames: BTreeMap<String, usize>,
    pub finite_duration_seconds: Option<f64>,
    pub has_infinite_loop: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidationReport {
    pub outcome: ValidationOutcome,
    pub diagnostics: Vec<Diagnostic>,
    pub performance: PerformanceSummary,
    pub descriptor: Option<AnimationDescriptor>,
}

impl ValidationReport {
    pub fn from_parts(
        mut diagnostics: Vec<Diagnostic>,
        performance: PerformanceSummary,
        descriptor: Option<AnimationDescriptor>,
    ) -> Self {
        // Most severe first; the sort is stable, so related findings stay together.
        diagnostics.sort_by_key(|d| std::cmp::Reverse((d.blocks_export, d.severity)));
        let outcome = if diagnostics
            .iter()
            .any(|d| d.severity == Error || d.blocks_export)
        {
            ValidationOutcome::Invalid
        } else if diagnostics.iter().any(|d| d.severity == Warning) {
            ValidationOutcome::ValidWithWarnings
        } else {
            ValidationOutcome::Valid
        };

        Self {
            outcome,
            diagnostics,
            performance,
            descriptor,
        }
    }
}

/// Everything the validator needs to know about one image, without its pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ImageProbe {
    byte_len: u64,
    decoded: Result<(u32, u32, ColorType), String>,
}

impl ImageProbe {
    /// Fully decodes the image: a truncated PNG has a perfectly good header.
    fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            byte_len: bytes.len() as u64,
            decoded: image::load_from_memory(bytes)
                .map(|img| {
                    let (w, h) = img.dimensions();
                    (w, h, img.color())
                })
                .map_err(|e| e.to_string()),
        }
    }
}

type FileStamp = (u64, Option<SystemTime>);

/// Remembers decoded-image facts between validations of the same project.
///
/// An editor re-validates after every small edit; without this each edit would
/// decode every frame again. Entries are invalidated by file size and
/// modification time.
#[derive(Debug, Default)]
pub struct ValidationCache {
    probes: HashMap<PathBuf, (FileStamp, ImageProbe)>,
}

impl ValidationCache {
    /// Probe all `paths`, decoding only files that are new or changed.
    /// `None` marks a file that cannot be read.
    fn probe_files(&mut self, paths: &HashSet<PathBuf>) -> HashMap<PathBuf, Option<ImageProbe>> {
        let paths: Vec<&PathBuf> = paths.iter().collect();
        let known = &self.probes;
        let probed = parallel_map(&paths, |_, path| {
            let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
            let stamp = (meta.len(), meta.modified().ok());
            if let Some((_, probe)) = known.get(*path).filter(|(s, _)| *s == stamp) {
                return Some((stamp, probe.clone()));
            }
            let bytes = std::fs::read(path).ok()?;
            Some((stamp, ImageProbe::from_bytes(&bytes)))
        });

        // Entries that are no longer referenced are kept: undo brings them back.
        let mut results = HashMap::with_capacity(paths.len());
        for (path, result) in paths.into_iter().zip(probed) {
            match &result {
                Some(entry) => self.probes.insert(path.clone(), entry.clone()),
                None => self.probes.remove(path),
            };
            results.insert(path.clone(), result.map(|(_, probe)| probe));
        }
        results
    }
}

/// Assets of one part directory, as found in an archive or referenced by a project.
#[derive(Debug, Default)]
struct PartAssets {
    frames: Vec<String>,
    trim_text: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// A finished archive: judged by what a device would do with it.
    Archive,
    /// An editable project: judged by whether it can be built.
    Project,
}

/// Validate whatever somebody points at: a `bootanimation.zip`, a module that
/// contains one, or the `.qmg` files of Samsung phones, alone or in a module.
pub fn validate_file(path: &Path) -> Result<ValidationReport, CoreError> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut samsung = SamsungCheck::default();
    if is_qmg_file_name(&name) {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        samsung.play(&name, size, file);
        return Ok(samsung.report(size));
    }

    let inspection = inspect_zip_file(path)?;
    match inspection.content() {
        ArchiveContent::BootAnimation | ArchiveContent::Unknown => validate_archive_file(path),
        ArchiveContent::Module(inner) => {
            let dir = tempfile::tempdir()?;
            let unpacked = dir.path().join("bootanimation.zip");
            extract_inner_animation(path, inner, &unpacked)?;
            validate_archive_file(&unpacked)
        }
        ArchiveContent::Samsung => {
            let mut module = ZipArchive::new(BufReader::new(File::open(path)?))
                .map_err(|e| CoreError::Archive(e.to_string()))?;
            for file in inspection.samsung_animations() {
                match module.by_name(&file.name) {
                    Ok(entry) => samsung.play(&file.name, file.uncompressed_size, entry),
                    Err(e) => samsung.complain(&file.name, e.to_string()),
                }
            }
            Ok(samsung.report(inspection.archive_size_bytes))
        }
    }
}

/// Compare the length of a Samsung animation with what is known to work.
pub(crate) fn diagnose_samsung_length(
    role: SamsungClipRole,
    file: &str,
    frames: usize,
) -> Option<Diagnostic> {
    /// The longest animations that people use on their phones.
    const LONGEST_KNOWN: usize = 256;
    // Samsung's guidelines for companies. Its own phones exceed them, too.
    let allowed = match role {
        SamsungClipRole::Intro | SamsungClipRole::Loop => 99,
        SamsungClipRole::Shutdown => 30,
    };
    let (severity, message, remediation) = if frames > LONGEST_KNOWN {
        (
            Warning,
            format!("'{file}' has {frames} frames. No Samsung animation we know of has more than {LONGEST_KNOWN}, so a phone may refuse it."),
            "Shorten it to be safe.",
        )
    } else if frames > allowed {
        (
            Info,
            format!("'{file}' has {frames} frames. Samsung's guidelines allow {allowed}, although longer ones are in use."),
            "Shorten it if your phone does not play it.",
        )
    } else {
        return None;
    };
    Some(Diagnostic::new(
        severity,
        "BA-QMG-003",
        Some(file),
        message,
        remediation,
    ))
}

/// Findings about the animations of a Samsung phone.
#[derive(Default)]
struct SamsungCheck {
    diagnostics: Vec<Diagnostic>,
    frames: BTreeMap<String, usize>,
    bytes: u64,
}

impl SamsungCheck {
    /// Read a file from start to end, like the phone would.
    fn play(&mut self, name: &str, size: u64, file: impl Read) {
        let mut frames = 0;
        let played = QmgReader::new(BufReader::new(file)).and_then(|mut reader| {
            while reader.next_frame()?.is_some() {
                frames += 1;
            }
            let limit = frame_limit_bytes(reader.info().width, reader.info().height);
            Ok(reader.largest_frame_bytes() as u64 <= limit)
        });
        match played {
            Ok(true) => {}
            Ok(false) => self.diagnostics.push(Diagnostic::new(
                Error,
                "BA-QMG-002",
                Some(name),
                format!("'{name}' has a frame that takes more space than its bare pixels, so a phone refuses it"),
                "Make the animation again from pictures with less noise.",
            )),
            Err(CoreError::Qmg(text)) => self.complain(name, text),
            Err(other) => self.complain(name, other.to_string()),
        }
        if let Some(role) = SamsungClipRole::of_file(name) {
            self.diagnostics
                .extend(diagnose_samsung_length(role, name, frames));
        }
        self.frames.insert(name.to_string(), frames);
        self.bytes = self.bytes.saturating_add(size);
    }

    fn complain(&mut self, name: &str, problem: String) {
        self.diagnostics.push(Diagnostic::new(
            Error,
            "BA-QMG-001",
            Some(name),
            format!("'{name}': {problem}"),
            "Export the file again, or get a fresh copy of it.",
        ));
    }

    fn report(self, file_size: u64) -> ValidationReport {
        let performance = PerformanceSummary {
            total_frames: self.frames.values().sum(),
            total_image_bytes: self.bytes,
            archive_size_bytes: file_size,
            per_part_frames: self.frames,
            finite_duration_seconds: None,
            has_infinite_loop: false,
        };
        ValidationReport::from_parts(self.diagnostics, performance, None)
    }
}

/// Validate a `bootanimation.zip` archive on disk.
pub fn validate_archive_file(path: &Path) -> Result<ValidationReport, CoreError> {
    let inspection = inspect_zip_file(path)?;
    let mut diagnostics = Vec::new();
    diagnose_archive_structure(&inspection, &mut diagnostics);

    let mut zip = ZipArchive::new(BufReader::new(File::open(path)?))
        .map_err(|e| CoreError::Archive(format!("not a readable ZIP file: {e}")))?;

    let mut parts: BTreeMap<String, PartAssets> = BTreeMap::new();
    let mut has_clock_font = false;
    let mut has_progress_font = false;
    let mut total_image_bytes: u64 = 0;
    for info in inspection.entries.iter().filter(|e| !e.is_dir) {
        let name = info.name.as_str();
        match name {
            "clock_font.png" => has_clock_font = true,
            "progress_font.png" => has_progress_font = true,
            _ if !is_safe_archive_entry_path(name) => {}
            _ => {
                let Some((dir, leaf)) = split_entry_path(name) else {
                    continue;
                };
                let part = parts.entry(dir.to_string()).or_default();
                match leaf {
                    "trim.txt" => {
                        let mut text = String::new();
                        if let Ok(entry) = zip.by_name(name) {
                            // Unreadable text surfaces as malformed trim lines below.
                            let _ = entry.take(MAX_SINGLE_ENTRY_BYTES).read_to_string(&mut text);
                        }
                        part.trim_text = Some(text);
                    }
                    "audio.wav" => {}
                    _ => {
                        part.frames.push(leaf.to_string());
                        total_image_bytes =
                            total_image_bytes.saturating_add(info.uncompressed_size);
                    }
                }
            }
        }
    }

    if let Some(desc) = &inspection.parsed_descriptor {
        diagnose_descriptor(
            desc,
            &parts,
            (has_clock_font, has_progress_font),
            Source::Archive,
            &mut diagnostics,
        );

        let mut checked = HashSet::new();
        for decl in desc.parts.iter().filter(|p| !p.is_system()) {
            let Some(assets) = parts.get(&decl.path) else {
                continue;
            };
            if !checked.insert(decl.path.as_str()) {
                continue;
            }
            diagnose_frame_names(&decl.path, &assets.frames, &mut diagnostics);

            // Android sorts frames by byte order and pairs trim.txt lines with
            // that order, whatever order the archive stores them in.
            let mut ordered = assets.frames.clone();
            ordered.sort();
            let trims = assets
                .trim_text
                .as_deref()
                .map(parse_trim_lines)
                .unwrap_or_default();

            let mut findings = FrameFindings::default();
            const CHUNK: usize = 32;
            for (chunk_index, chunk) in ordered.chunks(CHUNK).enumerate() {
                let loaded: Vec<Result<Vec<u8>, String>> = chunk
                    .iter()
                    .map(|leaf| {
                        let entry = zip
                            .by_name(&format!("{}/{leaf}", decl.path))
                            .map_err(|e| e.to_string())?;
                        let mut bytes = Vec::new();
                        entry
                            .take(MAX_SINGLE_ENTRY_BYTES)
                            .read_to_end(&mut bytes)
                            .map_err(|e| e.to_string())?;
                        Ok(bytes)
                    })
                    .collect();
                let probes = parallel_map(&loaded, |_, item| match item {
                    Ok(bytes) => ImageProbe::from_bytes(bytes),
                    Err(message) => ImageProbe {
                        byte_len: 0,
                        decoded: Err(message.clone()),
                    },
                });
                for (offset, (leaf, probe)) in chunk.iter().zip(&probes).enumerate() {
                    let expected = trims
                        .get(chunk_index * CHUNK + offset)
                        .copied()
                        .flatten()
                        .map_or((desc.width, desc.height), |r| (r.width, r.height));
                    findings.check(&format!("{}/{leaf}", decl.path), probe, Some(expected));
                }
            }
            findings.report(&decl.path, &mut diagnostics);
        }
    }

    let performance = summarize_performance(
        inspection.parsed_descriptor.as_ref(),
        count_frames(&parts),
        total_image_bytes,
        inspection.archive_size_bytes,
        &mut diagnostics,
    );
    Ok(ValidationReport::from_parts(
        diagnostics,
        performance,
        inspection.parsed_descriptor,
    ))
}

/// Validate a local `ProjectManifest` and its referenced source files on disk.
pub fn validate_project(
    manifest: &ProjectManifest,
    project_dir: &Path,
) -> Result<ValidationReport, CoreError> {
    validate_project_cached(manifest, project_dir, &mut ValidationCache::default())
}

/// [`validate_project`], reusing image facts from earlier calls.
pub fn validate_project_cached(
    manifest: &ProjectManifest,
    project_dir: &Path,
    cache: &mut ValidationCache,
) -> Result<ValidationReport, CoreError> {
    let mut diagnostics = Vec::new();
    let desc = &manifest.descriptor;
    diagnose_transforms(manifest, &mut diagnostics);

    // Only declared parts are built, and two declarations may share one directory.
    let mut seen = HashSet::new();
    let declared: Vec<_> = desc
        .parts
        .iter()
        .filter(|p| !p.is_system() && seen.insert(p.path.as_str()))
        .filter_map(|p| manifest.part(&p.path))
        .collect();

    let wanted: HashSet<PathBuf> = declared
        .iter()
        .flat_map(|part| &part.frames)
        .filter_map(|f| ProjectManifest::resolve_asset_path(project_dir, &f.relative_path).ok())
        .collect();
    let probes = cache.probe_files(&wanted);

    let mut parts: BTreeMap<String, PartAssets> = BTreeMap::new();
    let mut total_image_bytes: u64 = 0;
    for part in declared {
        let mut findings = FrameFindings::default();
        for frame in &part.frames {
            let path = match ProjectManifest::resolve_asset_path(project_dir, &frame.relative_path)
            {
                Ok(path) => path,
                Err(err) => {
                    diagnostics.push(Diagnostic::new(
                        Error,
                        "BA-ARC-002",
                        Some(&frame.relative_path),
                        format!("Unsafe asset path '{}': {err}", frame.relative_path),
                        "Use a relative path inside the project folder.",
                    ));
                    continue;
                }
            };
            let Some(Some(probe)) = probes.get(&path) else {
                findings.missing.push(frame.relative_path.clone());
                continue;
            };
            total_image_bytes = total_image_bytes.saturating_add(probe.byte_len);
            // An explicit resize accepts any input size.
            let expected = manifest.transforms.resize.is_none().then(|| {
                frame
                    .trim
                    .map_or((desc.width, desc.height), |t| (t.width, t.height))
            });
            findings.check(&frame.relative_path, probe, expected);
        }
        findings.report(&part.name, &mut diagnostics);

        if let Some(audio) = &part.audio_relative_path {
            if !project_dir.join(audio).is_file() {
                diagnostics.push(Diagnostic::new(
                    Error,
                    "BA-DSC-005",
                    Some(&part.name),
                    format!("Part '{}' references missing audio '{audio}'", part.name),
                    "Restore the audio file or remove it from the part.",
                ));
            }
        }

        let full_canvas = TrimRect {
            width: desc.width,
            height: desc.height,
            x: 0,
            y: 0,
        };
        let trim_text = part.frames.iter().any(|f| f.trim.is_some()).then(|| {
            part.frames
                .iter()
                .map(|f| f.trim.unwrap_or(full_canvas).to_string())
                .collect::<Vec<_>>()
                .join("\n")
        });
        parts.insert(
            part.name.clone(),
            PartAssets {
                frames: part
                    .frames
                    .iter()
                    .map(|f| f.relative_path.clone())
                    .collect(),
                trim_text,
            },
        );
    }

    diagnose_descriptor(
        desc,
        &parts,
        (
            project_dir.join("clock_font.png").exists(),
            project_dir.join("progress_font.png").exists(),
        ),
        Source::Project,
        &mut diagnostics,
    );

    let performance = summarize_performance(
        Some(desc),
        count_frames(&parts),
        total_image_bytes,
        total_image_bytes,
        &mut diagnostics,
    );
    Ok(ValidationReport::from_parts(
        diagnostics,
        performance,
        Some(desc.clone()),
    ))
}

fn count_frames(parts: &BTreeMap<String, PartAssets>) -> BTreeMap<String, usize> {
    parts
        .iter()
        .map(|(name, assets)| (name.clone(), assets.frames.len()))
        .collect()
}

fn diagnose_archive_structure(inspection: &ArchiveInspection, diagnostics: &mut Vec<Diagnostic>) {
    for path in &inspection.unsafe_paths {
        diagnostics.push(Diagnostic::new(
            Error,
            "BA-ARC-002",
            Some(path),
            format!("Archive entry has unsafe path: '{path}'"),
            "Remove parent-directory ('..'), absolute, or backslash paths from the archive.",
        ));
    }
    for dup in &inspection.duplicate_entries {
        diagnostics.push(Diagnostic::new(
            Error,
            "BA-ARC-003",
            Some(dup),
            format!("Duplicate archive entry: '{dup}'"),
            "Ensure every file in bootanimation.zip has a unique path.",
        ));
    }
    if let Some(first) = inspection.compressed_entries.first() {
        diagnostics.push(Diagnostic::new(
            Error,
            "BA-ARC-001",
            Some(first),
            format!(
                "{} archive entries use compression instead of ZIP_STORED (0), e.g. '{first}'",
                inspection.compressed_entries.len()
            ),
            "Repackage bootanimation.zip using ZIP_STORED (compression method 0) for all entries.",
        ));
    }
    if !inspection.has_desc_txt {
        // The classic mistake: zipping the folder instead of its contents.
        let wrapped = inspection
            .entries
            .iter()
            .find(|e| e.name.ends_with("/desc.txt"));
        let message = match wrapped {
            Some(entry) => format!(
                "desc.txt is inside a folder ('{}') instead of at the root of the archive",
                entry.name
            ),
            None => "Missing required 'desc.txt' at root of archive".to_string(),
        };
        diagnostics.push(Diagnostic::new(
            Error,
            "BA-ARC-004",
            Some("desc.txt"),
            message,
            "Place 'desc.txt' at the root level of bootanimation.zip.",
        ));
    }
    if let Some(message) = &inspection.descriptor_error {
        let mut finding = Diagnostic::new(
            Error,
            "BA-DSC-001",
            Some("desc.txt"),
            format!("Failed to parse desc.txt: {message}"),
            "Fix the syntax error in desc.txt according to AOSP FORMAT.md.",
        );
        finding.line = extract_line_from_error(message);
        diagnostics.push(finding);
    }
    for lint in &inspection.descriptor_lints {
        diagnostics.push(
            Diagnostic::new(
                if lint.breaks_playback { Error } else { Warning },
                "BA-DSC-008",
                Some("desc.txt"),
                lint.message.clone(),
                format!(
                    "{} Importing the archive and building it again also fixes this.",
                    lint.remediation
                ),
            )
            .at_line(lint.line),
        );
    }
}

fn diagnose_transforms(manifest: &ProjectManifest, diagnostics: &mut Vec<Diagnostic>) {
    if let Some((w, h, _)) = manifest.transforms.resize {
        if !(1..=MAX_DIMENSION).contains(&w) || !(1..=MAX_DIMENSION).contains(&h) {
            diagnostics.push(Diagnostic::new(
                Error,
                "BA-DSC-002",
                None,
                format!("Resize target {w}x{h} is out of range"),
                format!("Choose a width and height between 1 and {MAX_DIMENSION}."),
            ));
        }
    }
    if let Some(fps) = manifest.transforms.target_fps {
        if !(1..=MAX_FPS).contains(&fps) {
            diagnostics.push(Diagnostic::new(
                Error,
                "BA-DSC-002",
                None,
                format!("Target frame rate {fps} is out of range"),
                format!("Choose a frame rate between 1 and {MAX_FPS}."),
            ));
        }
    }
}

fn diagnose_frame_names(part: &str, files: &[String], diagnostics: &mut Vec<Diagnostic>) {
    if files.is_empty() {
        return;
    }
    match order_frame_names(files) {
        Ok(report) => {
            let natural: Vec<&str> = report
                .frames
                .iter()
                .map(|f| f.source_name.as_str())
                .collect();
            let mut device = natural.clone();
            device.sort_unstable();
            if natural != device {
                diagnostics.push(Diagnostic::new(
                    Warning,
                    "BA-FRM-004",
                    Some(part),
                    format!("Frames in '{part}' are not zero-padded, so Android plays them out of order"),
                    "Use zero-padded frame names (e.g. 00000.png, 00001.png). Importing and rebuilding renumbers them.",
                ));
            }
            if report.has_numbering_gaps {
                diagnostics.push(Diagnostic::new(
                    Info,
                    "BA-FRM-004",
                    Some(part),
                    format!("Part '{part}' has gaps in frame numbering sequence"),
                    "Android ignores the gap. Check that no frames were dropped by accident.",
                ));
            }
        }
        Err(err) => diagnostics.push(Diagnostic::new(
            Error,
            "BA-FRM-002",
            Some(part),
            format!("Frame sequence error in '{part}': {err}"),
            "Remove unsupported files or duplicate frame numbers from the part directory.",
        )),
    }

    if let Some(pair) = files.windows(2).find(|pair| pair[1] < pair[0]) {
        diagnostics.push(Diagnostic::new(
            Warning,
            "BA-ARC-005",
            Some(part),
            format!(
                "Archive entries in '{part}' are not stored in lexicographical order ('{}' after '{}')",
                pair[1], pair[0]
            ),
            "Rebuild the archive so frame entries are written in sorted order.",
        ));
    }
}

fn diagnose_descriptor(
    desc: &AnimationDescriptor,
    parts: &BTreeMap<String, PartAssets>,
    (has_clock_font, has_progress_font): (bool, bool),
    source: Source,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let desc_txt = Some("desc.txt");
    let in_range = |v: u32| (1..=MAX_DIMENSION).contains(&v);
    if !in_range(desc.width) || !in_range(desc.height) || !in_range(desc.fps) {
        diagnostics.push(
            Diagnostic::new(
                Error,
                "BA-DSC-002",
                desc_txt,
                format!(
                    "Invalid header dimensions or FPS: {}x{} @ {}fps",
                    desc.width, desc.height, desc.fps
                ),
                format!(
                    "Use a width and height between 1 and {MAX_DIMENSION} and a positive frame rate."
                ),
            )
            .at_line(1),
        );
    } else if desc.fps > 120 {
        diagnostics.push(
            Diagnostic::new(
                Warning,
                "BA-DSC-002",
                desc_txt,
                format!(
                    "Unusually high FPS ({}) may drop frames on Android boot surfaceflinger",
                    desc.fps
                ),
                "Use 30 or 60 FPS for reliable device playback.",
            )
            .at_line(1),
        );
    }

    if desc.show_progress && !has_progress_font {
        diagnostics.push(Diagnostic::new(
            Info,
            "BA-DSC-006",
            desc_txt,
            "Boot progress uses the device's built-in font because 'progress_font.png' is not included",
            "Nothing to do. Add progress_font.png at the project root for custom digits.",
        ));
    }

    for unknown in &desc.preserved_directives {
        let mut finding = Diagnostic::new(
            Warning,
            "BA-DSC-007",
            desc_txt,
            format!(
                "Unrecognized directive on line {}: '{}'",
                unknown.line_number, unknown.raw_line
            ),
            "Remove the directive. Stock Android ignores it, but a vendor build may not.",
        )
        .at_line(unknown.line_number);
        // A device simply skips the line, but rewriting desc.txt would drop it.
        finding.blocks_export = source == Source::Project;
        diagnostics.push(finding);
    }

    if desc.parts.is_empty() {
        diagnostics.push(Diagnostic::new(
            Error,
            "BA-DSC-003",
            desc_txt,
            "The animation has no parts",
            "Add at least one part with frames.",
        ));
    }

    if let Some(colors) = &desc.dynamic_colors {
        if !desc.parts.iter().any(|p| p.path == colors.part_path) {
            diagnostics.push(
                Diagnostic::new(
                    Warning,
                    "BA-DSC-006",
                    desc_txt,
                    format!(
                        "dynamic_colors references part '{}' which is not declared in desc.txt",
                        colors.part_path
                    ),
                    "Point dynamic_colors to an existing part name.",
                )
                .at_line(2),
            );
        }
    }

    let mut checked = HashSet::new();
    for part in desc.parts.iter().filter(|p| !p.is_system()) {
        let target = Some(part.path.as_str());
        if part.mode == PlaybackMode::PlayToCompletion && part.repeat == RepeatCount::Infinite {
            diagnostics.push(Diagnostic::new(
                Warning,
                "BA-DSC-004",
                target,
                format!(
                    "Part '{}' uses 'c' (play to completion) with COUNT=0 (infinite loop), which can prevent Android from finishing boot",
                    part.path
                ),
                "Use mode 'p' for a loop that stops when boot completes, or give this part a finite repeat count.",
            ));
        }
        if part.clock.is_some() && !has_clock_font {
            diagnostics.push(Diagnostic::new(
                Info,
                "BA-DSC-006",
                target,
                format!(
                    "The clock in part '{}' uses the device's built-in font because 'clock_font.png' is not included",
                    part.path
                ),
                "Nothing to do. Add clock_font.png at the project root for custom digits.",
            ));
        }
        if !checked.insert(part.path.as_str()) {
            continue; // Assets of a repeated directory were already examined.
        }
        if let Err(err) = validate_part_name(&part.path) {
            diagnostics.push(Diagnostic::new(
                Error,
                "BA-DSC-009",
                target,
                err.to_string(),
                "Rename the part using letters, digits, '-', '_' or '.'.",
            ));
        }

        match parts.get(&part.path) {
            Some(assets) if !assets.frames.is_empty() => {
                if let Some(text) = &assets.trim_text {
                    diagnose_trim(desc, &part.path, text, assets.frames.len(), diagnostics);
                }
            }
            _ => diagnostics.push(Diagnostic::new(
                Error,
                "BA-DSC-005",
                target,
                format!("Part '{}' has no frames", part.path),
                "Add frame images to the part, or remove the part.",
            )),
        }
    }
}

fn diagnose_trim(
    desc: &AnimationDescriptor,
    part: &str,
    text: &str,
    frame_count: usize,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let target = format!("{part}/trim.txt");
    let rects = parse_trim_lines(text);
    if rects.len() != frame_count {
        diagnostics.push(Diagnostic::new(
            Error,
            "BA-TRM-001",
            Some(&target),
            format!(
                "Part '{part}' trim.txt has {} lines, but part contains {frame_count} frames",
                rects.len()
            ),
            "Ensure trim.txt has exactly one WxH+X+Y line per frame in the part.",
        ));
    }
    for (idx, rect) in rects.iter().enumerate() {
        let finding = match rect {
            None => Diagnostic::new(
                Error,
                "BA-TRM-001",
                Some(&target),
                format!("Malformed trim.txt entry on line {} in '{part}'", idx + 1),
                "Format each trim.txt line as WxH+X+Y (e.g. 500x300+100+200).",
            ),
            Some(r)
                if r.x.saturating_add(r.width) > desc.width
                    || r.y.saturating_add(r.height) > desc.height =>
            {
                Diagnostic::new(
                    Error,
                    "BA-TRM-001",
                    Some(&target),
                    format!(
                        "trim.txt line {} ({r}) in '{part}' exceeds animation bounds {}x{}",
                        idx + 1,
                        desc.width,
                        desc.height
                    ),
                    "Ensure X+W <= WIDTH and Y+H <= HEIGHT for every trim rectangle.",
                )
            }
            Some(_) => continue,
        };
        diagnostics.push(finding.at_line(idx + 1));
    }
}

type Size = (u32, u32);

/// Per-frame problems of one part, grouped so that a wrongly sized 600-frame
/// sequence is one finding instead of 600.
#[derive(Default)]
struct FrameFindings {
    missing: Vec<String>,
    unsupported: Vec<String>,
    corrupt: Vec<(String, String)>,
    deep_color: Vec<String>,
    /// (actual, expected) dimensions -> affected frames
    wrong_size: BTreeMap<(Size, Size), Vec<String>>,
}

impl FrameFindings {
    fn check(&mut self, name: &str, probe: &ImageProbe, expected: Option<(u32, u32)>) {
        let ext = Path::new(name)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        if FrameFormat::from_extension(ext).is_none() {
            self.unsupported.push(name.to_string());
            return;
        }
        match &probe.decoded {
            Err(message) => self.corrupt.push((name.to_string(), message.clone())),
            Ok((w, h, color)) => {
                if let Some(expected) = expected.filter(|e| *e != (*w, *h)) {
                    self.wrong_size
                        .entry(((*w, *h), expected))
                        .or_default()
                        .push(name.to_string());
                }
                if matches!(
                    color,
                    ColorType::Rgb16 | ColorType::Rgba16 | ColorType::L16 | ColorType::La16
                ) {
                    self.deep_color.push(name.to_string());
                }
            }
        }
    }

    fn report(self, part: &str, diagnostics: &mut Vec<Diagnostic>) {
        let describe = |names: &[String]| match names {
            [only] => format!("1 frame in '{part}' ('{only}')"),
            _ => format!("{} frames in '{part}' (first: '{}')", names.len(), names[0]),
        };
        let mut push = |severity, code, message: String, fix| {
            diagnostics.push(Diagnostic::new(severity, code, Some(part), message, fix));
        };
        if !self.missing.is_empty() {
            push(
                Error,
                "BA-DSC-005",
                format!("Missing on disk: {}", describe(&self.missing)),
                "Restore the missing files, or remove these frames from the part.",
            );
        }
        if !self.unsupported.is_empty() {
            push(
                Error,
                "BA-FRM-002",
                format!("Not PNG or JPEG: {}", describe(&self.unsupported)),
                "Use PNG (.png) or JPEG (.jpg) images for animation frames.",
            );
        }
        for (name, message) in &self.corrupt {
            push(
                Error,
                "BA-FRM-001",
                format!("Corrupt or unreadable image '{name}': {message}"),
                "Replace or re-export the corrupted frame image.",
            );
        }
        for (((w, h), (ew, eh)), names) in &self.wrong_size {
            push(
                Warning,
                "BA-FRM-003",
                format!(
                    "Size {w}x{h} instead of {ew}x{eh}: {}. Android stretches frames to fit",
                    describe(names)
                ),
                "Match the animation size to the frames, or resize the frames when building.",
            );
        }
        if !self.deep_color.is_empty() {
            push(
                Warning,
                "BA-FRM-005",
                format!(
                    "16-bit colour, which some Android boot renderers reject: {}",
                    describe(&self.deep_color)
                ),
                "Convert frames to 8-bit RGB or RGBA PNG.",
            );
        }
    }
}

fn summarize_performance(
    desc: Option<&AnimationDescriptor>,
    per_part_frames: BTreeMap<String, usize>,
    total_image_bytes: u64,
    archive_size_bytes: u64,
    diagnostics: &mut Vec<Diagnostic>,
) -> PerformanceSummary {
    const GIB: u64 = 1024 * 1024 * 1024;
    let total_frames: usize = per_part_frames.values().sum();
    let mut has_infinite_loop = false;
    let mut finite_ticks: u64 = 0;
    let mut looping_frames: u64 = 0;
    let mut fps = 30;

    if let Some(desc) = desc {
        fps = desc.fps.max(1);
        for part in desc.parts.iter().filter(|p| !p.is_system()) {
            let frames = *per_part_frames.get(&part.path).unwrap_or(&0) as u64;
            if part.repeat != RepeatCount::Finite(1) {
                looping_frames += frames;
            }
            match part.repeat {
                RepeatCount::Infinite => has_infinite_loop = true,
                RepeatCount::Finite(n) => {
                    let ticks = frames.saturating_add(part.pause_frames as u64);
                    finite_ticks = finite_ticks.saturating_add(ticks.saturating_mul(n as u64));
                }
            }
        }
        let pixels = desc.width as u64 * desc.height as u64;
        if pixels > 3840 * 2160 {
            diagnostics.push(
                Diagnostic::new(
                    Info,
                    "BA-PRF-001",
                    Some("desc.txt"),
                    format!(
                        "Resolution {}x{} exceeds 4K UHD and may exhaust boot surface memory",
                        desc.width, desc.height
                    ),
                    "Consider matching the target device panel resolution.",
                )
                .at_line(1),
            );
        }
        // Android keeps every frame of a repeating part as an uncompressed texture.
        let texture_bytes = pixels.saturating_mul(4).saturating_mul(looping_frames);
        if texture_bytes > GIB {
            diagnostics.push(Diagnostic::new(
                Info,
                "BA-PRF-002",
                None,
                format!(
                    "Repeating parts need up to {:.1} GiB of graphics memory while looping",
                    texture_bytes as f64 / GIB as f64
                ),
                "Shorten the loop, lower the resolution, or generate trim.txt.",
            ));
        }
    }

    if total_image_bytes > 100 * 1024 * 1024 {
        diagnostics.push(Diagnostic::new(
            Info,
            "BA-PRF-001",
            None,
            format!(
                "Animation image payload is large ({:.1} MiB across {total_frames} frames)",
                total_image_bytes as f64 / (1024.0 * 1024.0)
            ),
            "Consider lossless PNG optimization or trim.txt if boot playback stutters.",
        ));
    }

    PerformanceSummary {
        total_frames,
        total_image_bytes,
        archive_size_bytes,
        per_part_frames,
        finite_duration_seconds: (!has_infinite_loop).then(|| finite_ticks as f64 / fps as f64),
        has_infinite_loop,
    }
}

pub(crate) fn parse_trim_lines(text: &str) -> Vec<Option<TrimRect>> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(TrimRect::parse_line)
        .collect()
}

fn extract_line_from_error(msg: &str) -> Option<usize> {
    let marker = "line ";
    let idx = msg.find(marker)?;
    let rest = &msg[idx + marker.len()..];
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// Helper to encode a small solid-color RGBA PNG in memory (useful for tests and fixtures).
pub fn encode_solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Result<Vec<u8>, CoreError> {
    let mut img = image::RgbaImage::new(width, height);
    for pixel in img.pixels_mut() {
        *pixel = image::Rgba(rgba);
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png)
        .map_err(|e| CoreError::Archive(format!("png encode error: {e}")))?;
    Ok(buf.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::{write_stored_bootanimation_zip, ArchiveBuildEntry};
    use zip::CompressionMethod;

    #[test]
    fn validates_minimal_valid_archive() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("valid.zip");
        let png = encode_solid_png(64, 64, [255, 0, 0, 255]).unwrap();

        let entries = vec![
            ArchiveBuildEntry {
                archive_path: "desc.txt".to_string(),
                bytes: b"64 64 30\np 1 0 part0\n".to_vec(),
            },
            ArchiveBuildEntry {
                archive_path: "part0/00000.png".to_string(),
                bytes: png.clone(),
            },
            ArchiveBuildEntry {
                archive_path: "part0/00001.png".to_string(),
                bytes: png,
            },
        ];

        write_stored_bootanimation_zip(&entries, &zip_path).unwrap();
        let report = validate_archive_file(&zip_path).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::Valid);
        assert!(report.diagnostics.is_empty());
        assert_eq!(report.performance.total_frames, 2);
    }

    #[test]
    fn modules_and_samsung_files_are_judged_by_their_animation() {
        use crate::{create_sample_project, export_magisk_module, export_samsung_module};
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let manifest = create_sample_project(&project).unwrap();
        let (module, samsung) = (
            dir.path().join("module.zip"),
            dir.path().join("samsung.zip"),
        );
        export_magisk_module(&manifest, &project, &module).unwrap();
        export_samsung_module(&manifest, &project, &samsung).unwrap();

        let report = validate_file(&module).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::Valid);
        assert_eq!(report.descriptor.as_ref(), Some(&manifest.descriptor));

        let report = validate_file(&samsung).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::Valid);
        assert_eq!(report.performance.per_part_frames.len(), 2);
        assert_eq!(report.performance.total_frames, 24);

        // The same module with an animation that ends too early.
        let (mut whole, damaged) = (Vec::new(), dir.path().join("damaged.zip"));
        let mut module = ZipArchive::new(File::open(&samsung).unwrap()).unwrap();
        let name = "system/media/bootsamsungloop.qmg";
        module
            .by_name(name)
            .unwrap()
            .read_to_end(&mut whole)
            .unwrap();
        let mut zip = zip::ZipWriter::new(File::create(&damaged).unwrap());
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, &whole[..whole.len() / 2]).unwrap();
        zip.finish().unwrap();
        let report = validate_file(&damaged).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::Invalid);
        assert_eq!(codes(&report), ["BA-QMG-001"]);
        assert!(report.diagnostics[0].message.contains(name));
    }

    #[test]
    fn samsung_files_are_compared_with_the_limits_of_phones() {
        use crate::qmg::{write_qmg, QmgFormat};
        let dir = tempfile::tempdir().unwrap();
        let validate = |name: &str, frames: usize, pixels: Vec<u16>| {
            let path = dir.path().join(name);
            let format = QmgFormat {
                width: 16,
                height: 16,
                frame_delay_ms: 83,
                repeats: false,
            };
            let mut file = File::create(&path).unwrap();
            write_qmg(&mut file, format, &vec![0; frames], |_| Ok(pixels.clone())).unwrap();
            validate_file(&path).unwrap()
        };
        let calm = vec![0; 256];

        let usual = validate("bootsamsung.qmg", 99, calm.clone());
        assert!(usual.diagnostics.is_empty());
        let long = validate("shutdown.qmg", 62, calm.clone());
        assert_eq!(codes(&long), ["BA-QMG-003"]);
        assert_eq!(long.outcome, ValidationOutcome::Valid);
        let very_long = validate("bootsamsungloop.qmg", 257, calm.clone());
        assert_eq!(very_long.outcome, ValidationOutcome::ValidWithWarnings);
        let another_name = validate("my idea.qmg", 257, calm);
        assert!(another_name.diagnostics.is_empty(), "it could be anything");

        // Neighbours far apart, so that every pixel is stored as it is.
        let noise = (0..256u32).map(|i| ((i * 40_503) >> 3) as u16).collect();
        let refused = validate("bootsamsung.qmg", 2, noise);
        assert_eq!(codes(&refused), ["BA-QMG-002"]);
        assert_eq!(refused.outcome, ValidationOutcome::Invalid);
    }

    #[test]
    fn flags_compressed_entries_and_corrupt_png_and_c_infinite_loop() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("invalid.zip");
        {
            let f = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated);
            zw.start_file("desc.txt", opts).unwrap();
            use std::io::Write;
            zw.write_all(b"64 64 30\nc 0 0 part0\n").unwrap();
            zw.start_file("part0/00000.png", opts).unwrap();
            zw.write_all(b"not-a-valid-png").unwrap();
            zw.finish().unwrap();
        }

        let report = validate_archive_file(&zip_path).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::Invalid);
        let codes: Vec<&str> = report.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert!(
            codes.contains(&"BA-ARC-001"),
            "must report compressed entry"
        );
        assert!(
            codes.contains(&"BA-DSC-004"),
            "must warn on c 0 infinite loop"
        );
        assert!(codes.contains(&"BA-FRM-001"), "must report corrupt PNG");
    }

    #[test]
    fn golden_fixtures_cover_trim_missing_dirs_and_fonts() {
        let dir = tempfile::tempdir().unwrap();
        let trimmed_zip = dir.path().join("trimmed.zip");
        let small_png = encode_solid_png(32, 32, [0, 255, 0, 255]).unwrap();
        let font_png = encode_solid_png(160, 144, [255, 255, 255, 255]).unwrap();

        // Valid trimmed animation with progress_font.png and clock_font.png
        let entries = vec![
            ArchiveBuildEntry {
                archive_path: "desc.txt".to_string(),
                bytes: b"64 64 30 1\np 1 5 part0 #000000 c -12\n".to_vec(),
            },
            ArchiveBuildEntry {
                archive_path: "clock_font.png".to_string(),
                bytes: font_png.clone(),
            },
            ArchiveBuildEntry {
                archive_path: "progress_font.png".to_string(),
                bytes: font_png,
            },
            ArchiveBuildEntry {
                archive_path: "part0/trim.txt".to_string(),
                bytes: b"32x32+16+16\n".to_vec(),
            },
            ArchiveBuildEntry {
                archive_path: "part0/00000.png".to_string(),
                bytes: small_png.clone(),
            },
        ];
        write_stored_bootanimation_zip(&entries, &trimmed_zip).unwrap();
        let report = validate_archive_file(&trimmed_zip).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::Valid);

        // Invalid trim.txt out of bounds + missing part1 directory
        let bad_trim_zip = dir.path().join("bad_trim.zip");
        let bad_entries = vec![
            ArchiveBuildEntry {
                archive_path: "desc.txt".to_string(),
                bytes: b"64 64 30 1\np 1 0 part0\np 1 0 part1\n".to_vec(),
            },
            ArchiveBuildEntry {
                archive_path: "part0/trim.txt".to_string(),
                bytes: b"32x32+50+50\n".to_vec(),
            },
            ArchiveBuildEntry {
                archive_path: "part0/00000.png".to_string(),
                bytes: small_png,
            },
        ];
        write_stored_bootanimation_zip(&bad_entries, &bad_trim_zip).unwrap();
        let bad_report = validate_archive_file(&bad_trim_zip).unwrap();
        assert_eq!(bad_report.outcome, ValidationOutcome::Invalid);
        let codes: Vec<&str> = bad_report
            .diagnostics
            .iter()
            .map(|d| d.code.as_str())
            .collect();
        assert!(codes.contains(&"BA-TRM-001"));
        assert!(codes.contains(&"BA-DSC-005"));
        assert!(codes.contains(&"BA-DSC-006"));
    }

    fn zip_of(entries: &[(&str, Vec<u8>)]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("boot.zip");
        let entries: Vec<ArchiveBuildEntry> = entries
            .iter()
            .map(|(name, bytes)| ArchiveBuildEntry {
                archive_path: name.to_string(),
                bytes: bytes.clone(),
            })
            .collect();
        write_stored_bootanimation_zip(&entries, &path).unwrap();
        (dir, path)
    }

    fn codes(report: &ValidationReport) -> Vec<&str> {
        report.diagnostics.iter().map(|d| d.code.as_str()).collect()
    }

    #[test]
    fn binary_descriptor_is_invalid() {
        let (_dir, path) = zip_of(&[("desc.txt", vec![0xff, 0x00, 0xfe])]);
        let report = validate_archive_file(&path).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::Invalid);
        assert!(codes(&report).contains(&"BA-DSC-001"));
    }

    #[test]
    fn missing_trailing_newline_is_reported_because_android_drops_the_line() {
        let png = encode_solid_png(8, 8, [1, 2, 3, 255]).unwrap();
        let (_dir, path) = zip_of(&[
            ("desc.txt", b"8 8 30\np 1 0 part0".to_vec()),
            ("part0/0.png", png),
        ]);
        let report = validate_archive_file(&path).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::Invalid);
        assert!(codes(&report).contains(&"BA-DSC-008"));
    }

    #[test]
    fn nested_and_repeated_part_directories_validate() {
        let png = encode_solid_png(8, 8, [1, 2, 3, 255]).unwrap();
        let (_dir, path) = zip_of(&[
            ("desc.txt", b"8 8 30\np 1 0 a/b\nc 1 0 a/b\n".to_vec()),
            ("a/b/0.png", png),
        ]);
        let report = validate_archive_file(&path).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::Valid, "{report:?}");
        assert_eq!(report.performance.finite_duration_seconds, Some(2.0 / 30.0));
    }

    #[test]
    fn unknown_directives_do_not_invalidate_a_finished_archive() {
        let png = encode_solid_png(8, 8, [1, 2, 3, 255]).unwrap();
        let (_dir, path) = zip_of(&[
            ("desc.txt", b"8 8 30\np 1 0 a\nvendor_thing x\n".to_vec()),
            ("a/0.png", png),
        ]);
        let report = validate_archive_file(&path).unwrap();
        assert_eq!(report.outcome, ValidationOutcome::ValidWithWarnings);
    }

    #[test]
    fn wrong_sizes_are_grouped_into_one_finding() {
        let png = encode_solid_png(4, 4, [1, 2, 3, 255]).unwrap();
        let names: Vec<String> = (0..70).map(|i| format!("a/{i:05}.png")).collect();
        let mut entries = vec![("desc.txt", b"8 8 30\np 1 0 a\n".to_vec())];
        entries.extend(names.iter().map(|n| (n.as_str(), png.clone())));
        let (_dir, path) = zip_of(&entries);
        let report = validate_archive_file(&path).unwrap();
        assert_eq!(codes(&report), vec!["BA-FRM-003"]);
        assert!(report.diagnostics[0].message.contains("70 frames"));
    }

    #[test]
    fn trim_lines_pair_with_sorted_frames_not_archive_order() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("boot.zip");
        let mut zw = zip::ZipWriter::new(File::create(&path).unwrap());
        let opts =
            zip::write::SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let big = encode_solid_png(8, 8, [1, 2, 3, 255]).unwrap();
        let small = encode_solid_png(2, 2, [1, 2, 3, 255]).unwrap();
        for (name, bytes) in [
            ("desc.txt", b"8 8 30\np 1 0 a\n".as_slice()),
            ("a/trim.txt", b"8x8+0+0\n2x2+1+1\n".as_slice()),
            ("a/1.png", &small),
            ("a/0.png", &big),
        ] {
            zw.start_file(name, opts).unwrap();
            zw.write_all(bytes).unwrap();
        }
        zw.finish().unwrap();
        // Only the storage order is worth a note; the sizes match their lines.
        let report = validate_archive_file(&path).unwrap();
        assert_eq!(codes(&report), vec!["BA-ARC-005"]);
    }

    #[test]
    fn cache_notices_changed_files() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        std::fs::write(&file, encode_solid_png(4, 4, [0, 0, 0, 255]).unwrap()).unwrap();
        let paths = HashSet::from([file.clone()]);
        let mut cache = ValidationCache::default();
        let first = cache.probe_files(&paths)[&file].clone().unwrap();
        assert!(first.decoded.is_ok());
        assert_eq!(cache.probe_files(&paths)[&file].as_ref(), Some(&first));
        std::fs::write(&file, b"broken").unwrap();
        assert!(cache.probe_files(&paths)[&file]
            .as_ref()
            .unwrap()
            .decoded
            .is_err());
        std::fs::remove_file(&file).unwrap();
        assert!(cache.probe_files(&paths)[&file].is_none());
    }
}
