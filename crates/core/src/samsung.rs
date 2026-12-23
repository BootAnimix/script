//! Exporting an animation for Samsung phones.
//!
//! They ignore `bootanimation.zip`. Instead they play `bootsamsung.qmg` once,
//! repeat `bootsamsungloop.qmg` until Android has started, and play
//! `shutdown.qmg` when they are switched off. This module decides what goes into
//! these files, and packs them into a module that puts them on the phone.
//! [`crate::qmg`] knows the format of the files themselves.

use crate::archive::deterministic_file_options;
use crate::error::CoreError;
use crate::magisk::{format_module_prop, INSTALLER_FILES};
use crate::manifest::{ProjectManifest, ProjectPart};
use crate::model::{PartDeclaration, PlaybackMode, RepeatCount, RgbColor};
use crate::pipeline::ensure_exportable;
use crate::playback::compose_frame;
use crate::qmg::{
    frame_limit_bytes, to_rgb565, to_rgb565_dithered, write_qmg, QmgFileSize, QmgFormat, QmgReader,
};
use crate::transform::resize_frame;
use crate::util::{persist_over, temp_file_beside};
use crate::validator::diagnose_samsung_length;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Played once, right after the phone is switched on.
pub const SAMSUNG_INTRO_FILE: &str = "bootsamsung.qmg";
/// Repeated until Android has started.
pub const SAMSUNG_LOOP_FILE: &str = "bootsamsungloop.qmg";
/// Played when the phone is switched off.
pub const SAMSUNG_SHUTDOWN_FILE: &str = "shutdown.qmg";

/// Where most Samsung phones keep their animation. The installer checks.
const MODULE_DIR: &str = "system/media";

/// Samsung's own files never have a single frame, not even for a still picture.
const FEWEST_FRAMES: u64 = 2;
/// The fastest speed on offer. Few screens show more.
pub const MAX_SAMSUNG_FPS: u32 = 60;

/// Copies the files to wherever this phone keeps its own, and checks the phone
/// before anything changes. It runs inside the installer of Magisk, KernelSU, or
/// APatch, which provides `ui_print`, `abort`, and `set_perm_recursive`.
///
/// It runs as root, so it must never touch anything outside of `MODPATH`.
const INSTALL_SCRIPT: &str = r#"# Puts the animation where this phone keeps its own.
SIZE=@SIZE@
# Stop here if this is not the installer of a module.
: "${MODPATH:?}"
# Only set by the tests of BootAnimix.
PHONE=$BOOTANIMIX_TEST_PHONE

# Phones of some carriers have another animation in the folder of the carrier.
CARRIER=$(getprop persist.sys.omc_path 2>/dev/null)
CARRIER="$(getprop persist.sys.omc_respath 2>/dev/null)/media ${CARRIER%/conf}/res/media"

# Prints the folders in which the phone has a file of this name.
folders_with() {
  FOUND=
  for PLACE in /system/media /product/media /system_ext/media /vendor/media $CARRIER; do
    for DIR in "$PLACE" "$PLACE/video/shutdown"; do
      if [ -f "$PHONE$DIR/$1" ]; then
        case " $FOUND " in
          *" $DIR "*) ;;
          *) FOUND="$FOUND $DIR" ;;
        esac
      fi
    done
  done
  echo $FOUND
}

PLACES=$(folders_with bootsamsung.qmg)
if [ -z "$PLACES" ]; then
  if [ "$BOOTMODE" = true ]; then
    ui_print "! There is no bootsamsung.qmg on this phone."
    abort "! Only Samsung phones can use this module. Nothing was changed."
  fi
  ui_print "- The phone's own animation cannot be seen from here."
  ui_print "  Using /system/media, like most Samsung phones. If the old one"
  ui_print "  still shows, install the module in the app, not in recovery."
  PLACES=/system/media
fi

SCREEN=$(wm size 2>/dev/null | sed -n 's/^Physical size: //p')
if [ -n "$SCREEN" ] && [ "$SCREEN" != "$SIZE" ]; then
  ui_print "! This screen is $SCREEN, but the animation is $SIZE."
  ui_print "  If it looks wrong, export it again as $SCREEN."
fi

# Magisk replaces the files of a phone by itself. KernelSU and APatch leave that
# to a metamodule, which may be missing.
REPLACES=true
if [ "$KSU" = true ] || [ "$APATCH" = true ]; then
  if [ ! -e "$PHONE/data/adb/metamodule" ]; then
    REPLACES=false
  fi
fi

mv "$MODPATH/system/media" "$MODPATH/qmg"
rmdir "${MODPATH:?}/system"
for FILE in "$MODPATH"/qmg/*.qmg; do
  NAME=${FILE##*/}
  FOLDERS=$PLACES
  if [ "$NAME" = shutdown.qmg ]; then
    FOLDERS=$(folders_with "$NAME")
    FOLDERS=${FOLDERS:-$PLACES}
  fi
  for DIR in $FOLDERS; do
    case $REPLACES$DIR in
      true/system/*) TARGET=$MODPATH$DIR ;;
      true/product/* | true/system_ext/* | true/vendor/*) TARGET=$MODPATH/system$DIR ;;
      *) TARGET= ;;
    esac
    if [ -n "$TARGET" ]; then
      mkdir -p "$TARGET"
      cp "$FILE" "$TARGET/"
    elif [ -f "$PHONE$DIR/$NAME" ]; then
      echo "$DIR/$NAME" >> "$MODPATH/qmg/places"
    fi
  done
done
if [ ! -f "$MODPATH/qmg/places" ]; then
  rm -r "${MODPATH:?}/qmg" "${MODPATH:?}/post-fs-data.sh"
fi
set_perm_recursive "$MODPATH" 0 0 0755 0644

for DIR in $PLACES; do
  ui_print "- Replacing the animation in $DIR"
done
"#;

/// Runs early in every boot, before the animation starts. Only stays in the
/// module if the phone keeps animations where the root app cannot replace them.
const BOOT_SCRIPT: &str = r#"# Shows the animation in the places that the installer has listed.
MODDIR=${0%/*}
while read -r FILE; do
  mount -o bind "$MODDIR/qmg/${FILE##*/}" "$FILE"
done < "$MODDIR/qmg/places"
"#;

/// When a Samsung phone plays a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamsungClipRole {
    Intro,
    Loop,
    Shutdown,
}

impl SamsungClipRole {
    /// What a file or archive entry is for, going by its name.
    pub(crate) fn of_file(path: &str) -> Option<Self> {
        let name = path.rsplit('/').next().unwrap_or(path);
        [Self::Intro, Self::Loop, Self::Shutdown]
            .into_iter()
            .find(|role| name.eq_ignore_ascii_case(file_name(*role)))
    }
}

/// One of the files that a Samsung phone plays.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SamsungClip {
    pub role: SamsungClipRole,
    pub file_name: String,
    /// Parts of the project that it shows, in order.
    pub parts: Vec<String>,
    pub frame_count: usize,
    pub seconds: f64,
    /// All frames show the same picture.
    pub still: bool,
    /// Size of the file. Unknown until it is written.
    pub bytes: Option<u64>,
}

/// What a Samsung phone will show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SamsungPlan {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub clips: Vec<SamsungClip>,
    /// What will be different from the preview, in plain words.
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SamsungExportReport {
    pub module_zip_path: String,
    pub module_zip_size_bytes: u64,
    pub module_id: String,
    pub plan: SamsungPlan,
    pub install_instructions: Vec<String>,
}

/// A picture of the animation: a frame, drawn the way a declaration says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Shot {
    declaration: usize,
    frame: usize,
}

/// A part that is played a number of times, holding its last frame after each.
#[derive(Debug, Clone, Copy)]
struct Stretch {
    declaration: usize,
    frames: u64,
    hold: u64,
    passes: u64,
}

impl Stretch {
    fn new(declaration: usize, decl: &PartDeclaration, part: &ProjectPart) -> Self {
        Self {
            declaration,
            frames: part.frames.len() as u64,
            hold: decl.pause_frames.into(),
            passes: match decl.repeat {
                RepeatCount::Finite(count) => count.into(),
                RepeatCount::Infinite => 1,
            },
        }
    }

    fn ticks(&self) -> u64 {
        (self.frames + self.hold).saturating_mul(self.passes)
    }

    fn shot(&self, tick: u64) -> Shot {
        let tick = tick % (self.frames + self.hold);
        Shot {
            declaration: self.declaration,
            frame: tick.min(self.frames - 1) as usize,
        }
    }
}

/// The pictures of a file, one for each of its frames.
#[derive(Debug)]
struct Clip {
    role: SamsungClipRole,
    parts: Vec<String>,
    shots: Vec<Shot>,
}

impl Clip {
    /// Pick the picture that the original animation shows at each of the evenly
    /// spaced moments at which the phone changes the picture.
    fn sample(
        role: SamsungClipRole,
        manifest: &ProjectManifest,
        stretches: &[Stretch],
        fps: u32,
    ) -> Result<Self, CoreError> {
        let source_fps = u128::from(source_fps(manifest));
        let ticks: u128 = stretches.iter().map(|s| u128::from(s.ticks())).sum();
        let count = (ticks * u128::from(fps) * 2 + source_fps) / (source_fps * 2);
        let count = count.max(FEWEST_FRAMES.into());
        if count > u16::MAX.into() {
            return Err(CoreError::Qmg(format!(
                "'{}' would have {count} frames, more than the format can hold. Repeat the parts less often, or shorten them.",
                file_name(role)
            )));
        }

        let mut shots = Vec::with_capacity(count as usize);
        for k in 0..count {
            let mut tick = (k * ticks / count) as u64;
            for stretch in stretches {
                if tick < stretch.ticks() {
                    shots.push(stretch.shot(tick));
                    break;
                }
                tick -= stretch.ticks();
            }
        }
        let mut parts: Vec<String> = stretches
            .iter()
            .map(|s| manifest.descriptor.parts[s.declaration].path.clone())
            .collect();
        parts.dedup();
        Ok(Self { role, parts, shots })
    }

    fn describe(&self, fps: u32) -> SamsungClip {
        SamsungClip {
            role: self.role,
            file_name: file_name(self.role).to_string(),
            parts: self.parts.clone(),
            frame_count: self.shots.len(),
            seconds: self.shots.len() as f64 / fps as f64,
            still: self.shots.iter().all(|shot| *shot == self.shots[0]),
            bytes: None,
        }
    }
}

fn file_name(role: SamsungClipRole) -> &'static str {
    match role {
        SamsungClipRole::Intro => SAMSUNG_INTRO_FILE,
        SamsungClipRole::Loop => SAMSUNG_LOOP_FILE,
        SamsungClipRole::Shutdown => SAMSUNG_SHUTDOWN_FILE,
    }
}

/// Speed at which Android would play the project.
fn source_fps(manifest: &ProjectManifest) -> u32 {
    let fps = manifest.transforms.target_fps;
    fps.unwrap_or(manifest.descriptor.fps).max(1)
}

/// Work out what a Samsung phone would show, without rendering anything.
pub fn plan_samsung_export(manifest: &ProjectManifest) -> Result<SamsungPlan, CoreError> {
    let clips = clips(manifest)?;
    Ok(describe(manifest, &clips))
}

/// Divide the parts of an animation into the files that the phone plays.
fn clips(manifest: &ProjectManifest) -> Result<Vec<Clip>, CoreError> {
    let settings = &manifest.samsung;
    if !(1..=MAX_SAMSUNG_FPS).contains(&settings.fps) {
        return Err(CoreError::Qmg(format!(
            "Choose between 1 and {MAX_SAMSUNG_FPS} frames per second for Samsung phones."
        )));
    }
    let declarations = &manifest.descriptor.parts;
    let stretches: Vec<Stretch> = declarations
        .iter()
        .enumerate()
        .filter(|(_, decl)| !decl.is_system())
        .filter_map(|(i, decl)| Some((i, decl, manifest.part(&decl.path)?)))
        .filter(|(_, _, part)| !part.frames.is_empty())
        .map(|(i, decl, part)| Stretch::new(i, decl, part))
        .filter(|stretch| stretch.passes > 0)
        .collect();
    let Some(last) = stretches.last() else {
        return Err(CoreError::Qmg(
            "There is nothing to export yet. Add some frames first.".to_string(),
        ));
    };

    let sample =
        |role, stretches: &[Stretch]| Clip::sample(role, manifest, stretches, settings.fps);
    let endless = stretches
        .iter()
        .position(|s| declarations[s.declaration].repeat == RepeatCount::Infinite);
    let (intro, repeated) = match endless {
        // Without an intro, the phone would show Samsung's.
        Some(0) => (
            sample(SamsungClipRole::Intro, &stretches[..1])?,
            sample(SamsungClipRole::Loop, &stretches[..1])?,
        ),
        Some(at) => (
            sample(SamsungClipRole::Intro, &stretches[..at])?,
            sample(SamsungClipRole::Loop, &stretches[at..=at])?,
        ),
        // Everything plays once, and the last picture stays.
        None => (
            sample(SamsungClipRole::Intro, &stretches)?,
            Clip {
                role: SamsungClipRole::Loop,
                parts: vec![declarations[last.declaration].path.clone()],
                shots: vec![last.shot(last.frames - 1); FEWEST_FRAMES as usize],
            },
        ),
    };
    let mut clips = vec![intro, repeated];

    if let Some(name) = &settings.shutdown_part {
        let stretch = stretches
            .iter()
            .find(|s| declarations[s.declaration].path == *name)
            .ok_or_else(|| {
                CoreError::Qmg(format!(
                    "The part '{name}' is chosen for switching off, but it has no frames. Choose another part, or keep Samsung's animation."
                ))
            })?;
        clips.push(sample(SamsungClipRole::Shutdown, &[*stretch])?);
    }
    Ok(clips)
}

fn describe(manifest: &ProjectManifest, clips: &[Clip]) -> SamsungPlan {
    let (width, height) = target_size(manifest);
    let fps = manifest.samsung.fps;
    let clips: Vec<SamsungClip> = clips.iter().map(|clip| clip.describe(fps)).collect();
    SamsungPlan {
        width,
        height,
        fps,
        notes: notes(manifest, &clips),
        clips,
    }
}

fn target_size(manifest: &ProjectManifest) -> (u32, u32) {
    match manifest.transforms.resize {
        Some((width, height, _)) => (width, height),
        None => (manifest.descriptor.width, manifest.descriptor.height),
    }
}

/// Everything that a Samsung phone cannot show, or shows differently.
fn notes(manifest: &ProjectManifest, clips: &[SamsungClip]) -> Vec<String> {
    let desc = &manifest.descriptor;
    let mut notes = Vec::new();

    let endless = desc
        .parts
        .iter()
        .position(|decl| decl.repeat == RepeatCount::Infinite && !decl.is_system());
    match endless {
        None => notes.push(
            "No part repeats until boot finishes, so the last picture stays on the screen while the phone starts."
                .to_string(),
        ),
        Some(at) => {
            let shutdown_part = manifest.samsung.shutdown_part.as_ref();
            let mut left_out: Vec<String> = desc.parts[at + 1..]
                .iter()
                .filter(|decl| !decl.is_system() && Some(&decl.path) != shutdown_part)
                .map(|decl| format!("'{}'", decl.path))
                .collect();
            left_out.dedup();
            if !left_out.is_empty() {
                notes.push(format!(
                    "Left out: {}. Samsung phones repeat the loop until they have started, and show nothing after it.",
                    left_out.join(", ")
                ));
            }
            if matches!(desc.parts[at].mode, PlaybackMode::FadeOut(n) if n > 0) {
                notes.push(format!(
                    "'{}' ends without its fade-out.",
                    desc.parts[at].path
                ));
            }
        }
    }

    let source_fps = source_fps(manifest);
    if source_fps > manifest.samsung.fps {
        notes.push(format!(
            "Shows {} pictures per second instead of {source_fps}, at the same speed. Movement looks less smooth than in the preview.",
            manifest.samsung.fps
        ));
    }
    for clip in clips {
        let finding = diagnose_samsung_length(clip.role, &clip.file_name, clip.frame_count);
        notes.extend(finding.map(|f| format!("{} {}", f.message, f.remediation)));
    }

    if desc.show_progress {
        notes.push("The boot percentage is not shown.".to_string());
    }
    if desc.dynamic_colors.is_some() {
        notes.push(
            "Colours from the wallpaper are not applied, so the pictures show their raw colour masks."
                .to_string(),
        );
    }
    if desc.parts.iter().any(PartDeclaration::is_system) {
        notes.push("The $SYSTEM part is left out.".to_string());
    }
    if desc.parts.iter().any(|decl| decl.clock.is_some()) {
        notes.push("The clock is not shown.".to_string());
    }
    if manifest
        .parts
        .iter()
        .any(|part| part.audio_relative_path.is_some())
    {
        notes.push("The boot sound is left out.".to_string());
    }
    notes
}

/// Export a module for Magisk, KernelSU, or APatch that replaces the animation
/// of a Samsung phone.
pub fn export_samsung_module(
    manifest: &ProjectManifest,
    project_dir: &Path,
    output_zip: &Path,
) -> Result<SamsungExportReport, CoreError> {
    let module_prop = format_module_prop(&manifest.magisk)?;
    let clips = clips(manifest)?;
    ensure_exportable(manifest, project_dir)?;
    let mut plan = describe(manifest, &clips);

    let install_script =
        INSTALL_SCRIPT.replace("@SIZE@", &format!("{}x{}", plan.width, plan.height));
    let mut speed = format!("boot.fps={}\n", plan.fps);
    if manifest.samsung.shutdown_part.is_some() {
        speed += &format!("shutdown.fps={}\n", plan.fps);
    }
    let texts: [(&str, &str); 4] = [
        ("module.prop", &module_prop),
        ("customize.sh", &install_script),
        ("post-fs-data.sh", BOOT_SCRIPT),
        // Phones without this setting play 12 frames per second, but some
        // firmware sets another speed.
        ("system.prop", &speed),
    ];

    let staged = temp_file_beside(output_zip, ".zip")?;
    let mut sizes = Vec::with_capacity(clips.len());
    {
        let zip_error = |e| CoreError::Archive(format!("failed to write the module: {e}"));
        let mut zip = ZipWriter::new(BufWriter::new(staged.as_file()));
        let stored = deterministic_file_options(CompressionMethod::Stored);
        for (name, text) in INSTALLER_FILES.into_iter().chain(texts) {
            zip.start_file(name, stored).map_err(zip_error)?;
            zip.write_all(text.as_bytes())?;
        }
        let packed = deterministic_file_options(CompressionMethod::Deflated);
        for clip in &clips {
            zip.start_file(module_path(clip.role), packed)
                .map_err(zip_error)?;
            sizes.push(write_clip(manifest, project_dir, clip, &mut zip)?);
        }
        zip.finish().map_err(zip_error)?.flush()?;
    }
    verify_module(staged.path(), &clips, &sizes)?;

    let module_zip_size_bytes = std::fs::metadata(staged.path())?.len();
    persist_over(staged, output_zip)?;
    for (clip, size) in plan.clips.iter_mut().zip(&sizes) {
        clip.bytes = Some(size.bytes);
    }
    Ok(SamsungExportReport {
        module_zip_path: output_zip.display().to_string(),
        module_zip_size_bytes,
        module_id: manifest.magisk.module_id.trim().to_string(),
        plan,
        install_instructions: install_instructions(manifest, output_zip),
    })
}

/// Write only the `.qmg` files into a folder, without a module around them.
/// Replaces files of the same name.
pub fn export_samsung_files(
    manifest: &ProjectManifest,
    project_dir: &Path,
    folder: &Path,
) -> Result<SamsungPlan, CoreError> {
    if folder.is_file() {
        return Err(CoreError::Qmg(format!(
            "'{}' is a file. Choose a folder for the animation.",
            folder.display()
        )));
    }
    let clips = clips(manifest)?;
    ensure_exportable(manifest, project_dir)?;
    let mut plan = describe(manifest, &clips);

    let mut staged = Vec::with_capacity(clips.len());
    for (clip, described) in clips.iter().zip(&mut plan.clips) {
        let target = folder.join(file_name(clip.role));
        let file = temp_file_beside(&target, ".qmg")?;
        let mut out = BufWriter::new(file.as_file());
        let size = write_clip(manifest, project_dir, clip, &mut out)?;
        out.flush()?;
        drop(out);
        play_to_the_end(File::open(file.path())?, clip)?;
        described.bytes = Some(size.bytes);
        staged.push((file, target));
    }
    for (file, target) in staged {
        persist_over(file, &target)?;
    }
    let shutdown = clips.iter().any(|c| c.role == SamsungClipRole::Shutdown);
    if !shutdown && folder.join(SAMSUNG_SHUTDOWN_FILE).exists() {
        plan.notes.push(format!(
            "The folder still has an older {SAMSUNG_SHUTDOWN_FILE}, which does not belong to this export."
        ));
    }
    Ok(plan)
}

fn module_path(role: SamsungClipRole) -> String {
    format!("{MODULE_DIR}/{}", file_name(role))
}

/// Render the pictures of a clip and write them as a QMG file.
fn write_clip(
    manifest: &ProjectManifest,
    project_dir: &Path,
    clip: &Clip,
    out: &mut impl Write,
) -> Result<QmgFileSize, CoreError> {
    let (width, height) = target_size(manifest);
    let format = QmgFormat {
        width,
        height,
        frame_delay_ms: (1000.0 / f64::from(manifest.samsung.fps)).round() as u16,
        repeats: clip.role == SamsungClipRole::Loop,
    };

    // Give every distinct picture a number, so that none is rendered twice.
    let mut numbers = HashMap::new();
    let mut pictures = Vec::new();
    let order: Vec<usize> = clip
        .shots
        .iter()
        .map(|shot| {
            *numbers.entry(*shot).or_insert_with(|| {
                pictures.push(*shot);
                pictures.len() - 1
            })
        })
        .collect();
    let size = write_qmg(out, format, &order, |i| {
        render(manifest, project_dir, pictures[i])
    })?;
    if size.largest_frame_bytes > frame_limit_bytes(width, height) {
        let shot = clip.shots[size.largest_frame];
        return Err(CoreError::Qmg(format!(
            "Frame {} of '{}' has too much noise for a Samsung phone, which refuses frames that cannot be compressed. Blur the frame a little, or leave it out.",
            shot.frame + 1,
            manifest.descriptor.parts[shot.declaration].path
        )));
    }
    Ok(size)
}

/// Draw a picture at the size of the export, as RGB565 pixels.
fn render(
    manifest: &ProjectManifest,
    project_dir: &Path,
    shot: Shot,
) -> Result<Vec<u16>, CoreError> {
    let desc = &manifest.descriptor;
    let transforms = &manifest.transforms;
    let decl = &desc.parts[shot.declaration];
    let frame = manifest
        .part(&decl.path)
        .and_then(|part| part.frames.get(shot.frame))
        .ok_or_else(|| CoreError::Pipeline(format!("part '{}' has lost a frame", decl.path)))?;
    let background = transforms
        .flatten_alpha_to
        .or(decl.background_color)
        .unwrap_or(RgbColor::new(0, 0, 0));

    let canvas = (desc.width, desc.height);
    let mut picture = compose_frame(project_dir, frame, background, 1.0, canvas)
        .map_err(|e| CoreError::Pipeline(format!("'{}': {e}", frame.relative_path)))?;
    if let Some((width, height, mode)) = transforms.resize {
        picture = resize_frame(&picture, width, height, mode, background);
    }
    let smooth = manifest.samsung.smooth_gradients;
    Ok(picture
        .enumerate_pixels()
        .map(|(x, y, pixel)| {
            let [r, g, b, _] = pixel.0;
            if smooth {
                to_rgb565_dithered([r, g, b], x, y)
            } else {
                to_rgb565([r, g, b])
            }
        })
        .collect())
}

/// Open the finished module again and play every animation in it to the end.
fn verify_module(path: &Path, clips: &[Clip], sizes: &[QmgFileSize]) -> Result<(), CoreError> {
    let broken = |e: zip::result::ZipError| CoreError::Archive(e.to_string());
    let mut zip = ZipArchive::new(File::open(path)?).map_err(broken)?;
    for (clip, size) in clips.iter().zip(sizes) {
        let entry = zip.by_name(&module_path(clip.role)).map_err(broken)?;
        if entry.size() != size.bytes {
            return Err(incomplete(clip.role));
        }
        play_to_the_end(entry, clip)?;
    }
    Ok(())
}

/// Read a finished file like a phone would, and make sure that nothing is missing.
fn play_to_the_end(file: impl Read, clip: &Clip) -> Result<(), CoreError> {
    let mut reader = QmgReader::new(BufReader::new(file))?;
    let mut frames = 0;
    while reader.next_frame()?.is_some() {
        frames += 1;
    }
    if frames != clip.shots.len() {
        return Err(incomplete(clip.role));
    }
    Ok(())
}

fn incomplete(role: SamsungClipRole) -> CoreError {
    CoreError::Qmg(format!(
        "'{}' did not pass its check after writing, so nothing was exported. Try again.",
        file_name(role)
    ))
}

fn install_instructions(manifest: &ProjectManifest, output_zip: &Path) -> Vec<String> {
    vec![
        format!("Copy '{}' to your phone.", output_zip.display()),
        "Open Magisk, KernelSU, or APatch, go to Modules, choose to install from storage, and pick the file. It checks that the phone has a Samsung animation before it changes anything.".to_string(),
        "Restart the phone.".to_string(),
        format!(
            "To go back, remove '{}' in the same app and restart. If the phone does not start properly, use the safe mode of Magisk or KernelSU, which switches all modules off.",
            manifest.magisk.module_name.trim()
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::import_frame_sequence_dir;
    use crate::manifest::ResizeMode;
    use crate::validator::encode_solid_png;
    use std::path::PathBuf;

    /// A project whose frames are plain greys: frame `i` of the part numbered
    /// `p` has the level `p * 100 + i`.
    fn project(dir: &Path, parts: &[(&str, usize)]) -> (ProjectManifest, PathBuf) {
        let source = dir.join("source");
        for (p, (name, count)) in parts.iter().enumerate() {
            let part = source.join(name);
            std::fs::create_dir_all(&part).unwrap();
            for i in 0..*count {
                let level = (p * 100 + i) as u8;
                let png = encode_solid_png(20, 36, [level, level, level, 255]).unwrap();
                std::fs::write(part.join(format!("{i:03}.png")), png).unwrap();
            }
        }
        let target = dir.join("project");
        let manifest = import_frame_sequence_dir(&source, &target, 30).unwrap();
        (manifest, target)
    }

    /// Frames of a clip as (declaration, frame).
    fn shown(manifest: &ProjectManifest, role: SamsungClipRole) -> Vec<(usize, usize)> {
        let clips = clips(manifest).unwrap();
        let clip = clips.iter().find(|c| c.role == role).unwrap();
        clip.shots
            .iter()
            .map(|s| (s.declaration, s.frame))
            .collect()
    }

    #[test]
    fn parts_are_divided_into_an_intro_and_a_loop() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, _) = project(dir.path(), &[("a", 30), ("b", 15), ("c", 5)]);
        manifest.descriptor.parts[1].repeat = RepeatCount::Infinite;

        let plan = plan_samsung_export(&manifest).unwrap();
        assert_eq!((plan.width, plan.height, plan.fps), (20, 36, 12));
        let [intro, repeated] = &plan.clips[..] else {
            panic!("{plan:?}")
        };
        assert_eq!(intro.file_name, "bootsamsung.qmg");
        assert_eq!(intro.parts, ["a"]);
        assert_eq!((intro.frame_count, intro.seconds), (12, 1.0));
        assert_eq!(repeated.file_name, "bootsamsungloop.qmg");
        assert_eq!(repeated.parts, ["b"]);
        assert_eq!((repeated.frame_count, repeated.seconds), (6, 0.5));
        assert!(!intro.still && !repeated.still);
        assert!(plan.notes.iter().any(|n| n.starts_with("Left out: 'c'.")));
        assert!(plan.notes.iter().any(|n| n.contains("12 pictures")));

        // A second of 30 frames is shown as 12 pictures, evenly spread.
        let frames: Vec<usize> = shown(&manifest, SamsungClipRole::Intro)
            .into_iter()
            .map(|(_, frame)| frame)
            .collect();
        assert_eq!(frames, [0, 2, 5, 7, 10, 12, 15, 17, 20, 22, 25, 27]);
    }

    #[test]
    fn repeats_and_holds_keep_their_length() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, _) = project(dir.path(), &[("a", 2), ("b", 3)]);
        manifest.descriptor.fps = 12;
        manifest.descriptor.parts[0].repeat = RepeatCount::Finite(2);
        manifest.descriptor.parts[0].pause_frames = 1;
        manifest.descriptor.parts[1].repeat = RepeatCount::Infinite;
        manifest.descriptor.parts[1].pause_frames = 2;
        assert_eq!(
            shown(&manifest, SamsungClipRole::Intro),
            [(0, 0), (0, 1), (0, 1), (0, 0), (0, 1), (0, 1)]
        );
        assert_eq!(
            shown(&manifest, SamsungClipRole::Loop),
            [(1, 0), (1, 1), (1, 2), (1, 2), (1, 2)]
        );
    }

    #[test]
    fn the_last_picture_stays_when_nothing_repeats() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, _) = project(dir.path(), &[("a", 4), ("b", 3)]);
        manifest.descriptor.fps = 12;
        assert_eq!(shown(&manifest, SamsungClipRole::Intro).len(), 7);
        assert_eq!(
            shown(&manifest, SamsungClipRole::Loop),
            [(1, 2), (1, 2)],
            "Samsung's own stills have two frames as well"
        );
        let plan = plan_samsung_export(&manifest).unwrap();
        assert!(plan.notes[0].contains("last picture stays"));
        assert!(!plan.clips[0].still && plan.clips[1].still);
    }

    #[test]
    fn a_loop_without_an_intro_starts_right_away() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, _) = project(dir.path(), &[("a", 24)]);
        manifest.descriptor.parts[0].repeat = RepeatCount::Infinite;
        let intro = shown(&manifest, SamsungClipRole::Intro);
        assert_eq!(intro, shown(&manifest, SamsungClipRole::Loop));
        assert_eq!(intro.len(), 10);
    }

    #[test]
    fn a_part_can_play_when_the_phone_is_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, _) = project(dir.path(), &[("a", 30), ("b", 30)]);
        manifest.descriptor.parts[1].repeat = RepeatCount::Infinite;
        manifest.samsung.shutdown_part = Some("b".to_string());
        let plan = plan_samsung_export(&manifest).unwrap();
        assert_eq!(plan.clips[2].file_name, "shutdown.qmg");
        assert_eq!(plan.clips[2].frame_count, 12);

        manifest.descriptor.parts.pop();
        manifest.normalize_parts();
        assert_eq!(manifest.samsung.shutdown_part, None, "the part is gone");

        manifest.samsung.shutdown_part = Some("b".to_string());
        assert!(plan_samsung_export(&manifest).is_err());
    }

    #[test]
    fn endless_repetition_is_refused_quickly() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, _) = project(dir.path(), &[("a", 4)]);
        manifest.descriptor.parts[0].repeat = RepeatCount::Finite(u32::MAX);
        manifest.descriptor.parts[0].pause_frames = u32::MAX;
        let err = plan_samsung_export(&manifest).unwrap_err().to_string();
        assert!(err.contains("bootsamsung.qmg"), "{err}");

        manifest.descriptor.parts[0].repeat = RepeatCount::Finite(200);
        manifest.descriptor.parts[0].pause_frames = 0;
        let plan = plan_samsung_export(&manifest).unwrap();
        assert!(plan.notes.iter().any(|n| n.contains("320 frames")));
    }

    #[test]
    fn animations_longer_than_samsungs_guidelines_are_pointed_out() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, _) = project(dir.path(), &[("a", 3), ("b", 3)]);
        manifest.descriptor.fps = 12;
        manifest.samsung.shutdown_part = Some("b".to_string());
        let mut notes = |a: u32, b: u32| {
            manifest.descriptor.parts[0].repeat = RepeatCount::Finite(a);
            manifest.descriptor.parts[1].repeat = RepeatCount::Finite(b);
            let mut notes = plan_samsung_export(&manifest).unwrap().notes;
            notes.retain(|note| note.contains("guidelines"));
            notes
        };
        assert!(notes(23, 10).is_empty(), "99 and 30 frames are fine");
        let longer = notes(23, 11);
        assert_eq!(longer.len(), 2, "{longer:?}");
        assert!(longer[0].starts_with("'bootsamsung.qmg' has 102 frames."));
        assert!(longer[0].contains("allow 99"));
        assert!(longer[1].starts_with("'shutdown.qmg' has 33 frames."));
        assert!(longer[1].contains("allow 30"));
    }

    #[test]
    fn a_frame_that_a_phone_would_refuse_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let (manifest, project_dir) = project(dir.path(), &[("a", 2), ("static", 3)]);
        let noisy = &manifest.part("static").unwrap().frames[1].relative_path;
        let mut value = 1u32;
        let noise = image::RgbImage::from_fn(20, 36, |_, _| {
            image::Rgb([0; 3].map(|_| {
                value = value.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (value >> 16) as u8
            }))
        });
        noise.save(project_dir.join(noisy)).unwrap();

        let folder = dir.path().join("files");
        let mut manifest = manifest.clone();
        manifest.descriptor.fps = 12;
        let err = export_samsung_files(&manifest, &project_dir, &folder).unwrap_err();
        assert!(err.to_string().contains("Frame 2 of 'static'"), "{err}");
        assert!(walk(&folder).is_empty(), "nothing is left behind");
    }

    #[test]
    fn a_module_contains_the_animation_and_how_to_install_it() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, project_dir) = project(dir.path(), &[("a", 6), ("b", 4)]);
        manifest.descriptor.fps = 12;
        manifest.descriptor.parts[1].repeat = RepeatCount::Infinite;
        manifest.samsung.shutdown_part = Some("a".to_string());
        manifest.samsung.smooth_gradients = false;
        manifest.magisk.target_path = "only matters for bootanimation.zip".to_string();

        let out = dir.path().join("module.zip");
        let report = export_samsung_module(&manifest, &project_dir, &out).unwrap();
        assert_eq!(
            report.module_zip_size_bytes,
            std::fs::metadata(&out).unwrap().len()
        );

        let mut zip = ZipArchive::new(File::open(&out).unwrap()).unwrap();
        let mut text = |name: &str| {
            let mut text = String::new();
            zip.by_name(name)
                .unwrap()
                .read_to_string(&mut text)
                .unwrap();
            assert!(!text.contains('\r'), "{name} needs LF line endings");
            text
        };
        assert!(text("module.prop").starts_with("id=bootanimix_custom\n"));
        assert_eq!(text("system.prop"), "boot.fps=12\nshutdown.fps=12\n");
        assert!(text("customize.sh").contains("SIZE=20x36\n"));
        assert!(text("post-fs-data.sh").contains("mount -o bind"));
        assert!(text("META-INF/com/google/android/update-binary").starts_with("#!/sbin/sh"));

        for (clip, levels) in report.plan.clips.iter().zip([
            vec![0, 1, 2, 3, 4, 5],
            vec![100, 101, 102, 103],
            vec![0, 1, 2, 3, 4, 5],
        ]) {
            let entry = zip
                .by_name(&format!("system/media/{}", clip.file_name))
                .unwrap();
            assert_eq!(clip.bytes, Some(entry.size()));
            let mut reader = QmgReader::new(entry).unwrap();
            assert_eq!(reader.info().frame_delay_ms, 83);
            for level in levels {
                let pixels = reader.next_frame().unwrap().unwrap();
                assert!(pixels.iter().all(|p| *p == to_rgb565([level; 3])));
            }
            assert!(reader.next_frame().unwrap().is_none());
        }
    }

    #[test]
    fn the_files_can_be_exported_without_a_module() {
        let dir = tempfile::tempdir().unwrap();
        let (manifest, project_dir) = project(dir.path(), &[("a", 6)]);
        let folder = dir.path().join("new folder");
        let plan = export_samsung_files(&manifest, &project_dir, &folder).unwrap();
        let mut names: Vec<_> = walk(&folder)
            .iter()
            .map(|file| file.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["bootsamsung.qmg", "bootsamsungloop.qmg"]);
        for clip in &plan.clips {
            let info = crate::inspect_qmg_file(&folder.join(&clip.file_name)).unwrap();
            assert_eq!(Some(info.file_size_bytes), clip.bytes);
            assert_eq!(info.info.frame_count, clip.frame_count);
        }

        let file = folder.join("bootsamsung.qmg");
        assert!(export_samsung_files(&manifest, &project_dir, &file).is_err());

        // A file that this export does not have stays, but not unnoticed.
        assert!(!plan.notes.iter().any(|note| note.contains("older")));
        let old = folder.join("shutdown.qmg");
        std::fs::write(&old, "from another export").unwrap();
        let plan = export_samsung_files(&manifest, &project_dir, &folder).unwrap();
        assert!(plan.notes.last().unwrap().contains("older shutdown.qmg"));
        assert_eq!(std::fs::read(&old).unwrap(), b"from another export");
    }

    #[test]
    fn the_animation_can_be_exported_for_another_screen() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, project_dir) = project(dir.path(), &[("a", 2)]);
        manifest.descriptor.parts[0].background_color = Some(RgbColor::new(255, 0, 0));
        manifest.transforms.resize = Some((50, 36, ResizeMode::Contain));
        let clips = clips(&manifest).unwrap();
        let picture = render(&manifest, &project_dir, clips[0].shots[0]).unwrap();
        assert_eq!(picture.len(), 50 * 36);
        assert_eq!(picture[0], to_rgb565([255, 0, 0]), "the bars at the side");
        assert_eq!(picture[25], 0, "the frame in the middle");
        let plan = plan_samsung_export(&manifest).unwrap();
        assert_eq!((plan.width, plan.height), (50, 36));
    }

    #[test]
    fn colours_that_the_format_lacks_are_mixed_unless_unwanted() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, project_dir) = project(dir.path(), &[("a", 4)]);
        let shot = clips(&manifest).unwrap()[0].shots[1];
        let mut colours_used = |smooth| {
            manifest.samsung.smooth_gradients = smooth;
            let picture = render(&manifest, &project_dir, shot).unwrap();
            picture
                .into_iter()
                .collect::<std::collections::HashSet<_>>()
        };
        assert_eq!(colours_used(false).len(), 1);
        assert!(colours_used(true).len() > 1);
    }

    #[test]
    fn a_failed_export_leaves_the_old_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (mut manifest, project_dir) = project(dir.path(), &[("a", 2)]);
        let out = dir.path().join("module.zip");
        std::fs::write(&out, "old").unwrap();

        manifest.transforms.resize = Some((5000, 5000, ResizeMode::Stretch));
        assert!(export_samsung_module(&manifest, &project_dir, &out).is_err());
        manifest.transforms.resize = None;
        manifest.samsung.fps = 0;
        assert!(export_samsung_module(&manifest, &project_dir, &out).is_err());
        manifest.samsung.fps = 12;
        manifest.magisk.module_id = "not valid".to_string();
        assert!(export_samsung_module(&manifest, &project_dir, &out).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"old");
    }

    /// What the installer did on a made-up phone.
    struct Installation {
        done: bool,
        output: String,
        /// Animations in the installed module.
        files: Vec<String>,
        /// Files of the phone that are replaced during the boot.
        mounts: Vec<String>,
    }

    /// Run the real installer on a phone that has these files. `environment` is
    /// what the root app and the phone provide.
    fn install(on_phone: &[&str], environment: &str) -> Installation {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| {
            let path = dir.path().join(name);
            path.display().to_string().replace('\\', "/")
        };
        let sh = |script: &str, name: &str| {
            let out = std::process::Command::new("sh")
                .args(["-c", script, name])
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stderr), "");
            let output = String::from_utf8_lossy(&out.stdout).into_owned();
            (out.status.success(), output)
        };

        for file in on_phone {
            let file = dir.path().join("phone").join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "samsung").unwrap();
        }
        let module = dir.path().join("module");
        std::fs::create_dir_all(module.join("system/media")).unwrap();
        for name in [SAMSUNG_INTRO_FILE, SAMSUNG_LOOP_FILE, SAMSUNG_SHUTDOWN_FILE] {
            std::fs::write(module.join("system/media").join(name), name).unwrap();
        }
        std::fs::write(module.join("post-fs-data.sh"), BOOT_SCRIPT).unwrap();
        let script = INSTALL_SCRIPT.replace("@SIZE@", "1080x2340");
        std::fs::write(dir.path().join("customize.sh"), script).unwrap();

        let (done, output) = sh(
            &format!(
                "ui_print() {{ echo \"$1\"; }}\n\
                 abort() {{ echo \"$1\"; exit 1; }}\n\
                 set_perm_recursive() {{ echo \"permissions $2 $3 $4 $5\"; }}\n\
                 wm() {{ return 1; }}\n\
                 getprop() {{ echo; }}\n\
                 {environment}\n\
                 MODPATH='{}'\n\
                 BOOTANIMIX_TEST_PHONE='{}'\n\
                 . '{}'\n",
                path("module"),
                path("phone"),
                path("customize.sh"),
            ),
            "installer",
        );

        let mut files: Vec<String> = Vec::new();
        for file in walk(&module) {
            let name = file.strip_prefix(&module).unwrap();
            let name = name.display().to_string().replace('\\', "/");
            if name.ends_with(".qmg") {
                let leaf = file.file_name().unwrap().to_string_lossy();
                assert_eq!(std::fs::read(&file).unwrap(), leaf.as_bytes());
                files.push(name);
            }
        }
        files.sort();

        let mut mounts = Vec::new();
        if done && module.join("post-fs-data.sh").exists() {
            let boot = "mount() { echo \"$*\"; }\n. \"$0\"\n";
            let (booted, output) = sh(boot, &path("module/post-fs-data.sh"));
            assert!(booted);
            for line in output.lines() {
                let mounted = line.strip_prefix("-o bind ").unwrap();
                let (ours, theirs) = mounted.split_once(' ').unwrap();
                assert!(Path::new(ours).is_file(), "{ours}");
                assert_eq!(ours.rsplit('/').next(), theirs.rsplit('/').next());
                mounts.push(theirs.to_string());
            }
            assert!(!mounts.is_empty(), "the script would do nothing");
        }
        Installation {
            done,
            output,
            files,
            mounts,
        }
    }

    /// The installer runs on phones, where nobody can debug it, so it is tried
    /// against made-up ones wherever a shell is available.
    #[test]
    fn the_installer_finds_the_animation_of_the_phone() {
        if std::process::Command::new("sh")
            .args(["-c", "true"])
            .output()
            .map_or(true, |out| !out.status.success())
        {
            eprintln!("skipped: there is no shell on this computer");
            return;
        }
        let usual = [
            "system/media/bootsamsung.qmg",
            "system/media/bootsamsungloop.qmg",
            "system/media/shutdown.qmg",
        ];
        let no_mounts: [&str; 0] = [];

        let magisk = install(&usual, "BOOTMODE=true");
        assert!(magisk.done, "{}", magisk.output);
        assert_eq!(magisk.files, usual);
        assert_eq!(magisk.mounts, no_mounts);
        assert!(magisk.output.contains("permissions 0 0 0755 0644"));
        assert!(!magisk.output.contains('!'), "{}", magisk.output);

        // Two places, a file in a subfolder, and another screen.
        let several = install(
            &[
                "vendor/media/bootsamsung.qmg",
                "product/media/bootsamsung.qmg",
                "product/media/video/shutdown/shutdown.qmg",
            ],
            "BOOTMODE=true; wm() { echo 'Physical size: 1440x3120'; }",
        );
        assert_eq!(
            several.files,
            [
                "system/product/media/bootsamsung.qmg",
                "system/product/media/bootsamsungloop.qmg",
                "system/product/media/video/shutdown/shutdown.qmg",
                "system/vendor/media/bootsamsung.qmg",
                "system/vendor/media/bootsamsungloop.qmg",
            ]
        );
        assert_eq!(several.mounts, no_mounts);
        assert!(several.output.contains("This screen is 1440x3120"));

        let stranger = install(&["system/media/bootanimation.zip"], "BOOTMODE=true");
        assert!(!stranger.done, "other phones are left alone");
        assert!(stranger.output.contains("Only Samsung phones"));

        let recovery = install(&[], "BOOTMODE=false");
        assert!(recovery.done, "{}", recovery.output);
        assert_eq!(recovery.files, usual);
        assert_eq!(recovery.mounts, no_mounts);

        // Without a metamodule, KernelSU would ignore the folder `system`.
        for root_app in ["KSU=true", "APATCH=true"] {
            let environment = format!("BOOTMODE=true; {root_app}");
            let alone = install(&usual, &environment);
            assert_eq!(alone.mounts, usual.map(|file| format!("/{file}")));
            assert!(alone.files.iter().all(|file| file.starts_with("qmg/")));

            let mut phone = usual.to_vec();
            phone.push("data/adb/metamodule/module.prop");
            let helped = install(&phone, &environment);
            assert_eq!(helped.files, usual);
            assert_eq!(helped.mounts, no_mounts);
        }

        // Folders of a carrier, as found on a Galaxy A71 and a Note 10. Files of
        // other carriers are none of our business.
        let galaxy_a71 = install(
            &[
                "system/media/bootsamsung.qmg",
                "system/media/bootsamsungloop.qmg",
                "prism/media/carriers/single/ATT/media/bootsamsung.qmg",
                "prism/media/carriers/single/ATT/media/bootsamsungloop.qmg",
                "prism/media/carriers/single/ATT/media/video/shutdown/shutdown.qmg",
                "prism/media/carriers/single/TMB/media/bootsamsung.qmg",
            ],
            "BOOTMODE=true
             getprop() {
               case $1 in
                 persist.sys.omc_respath) echo /prism/media/carriers/single/ATT ;;
                 persist.sys.omc_path) echo /optics/configs/carriers/single/ATT/conf ;;
               esac
             }",
        );
        assert!(galaxy_a71.done, "{}", galaxy_a71.output);
        assert_eq!(
            galaxy_a71.mounts,
            [
                "/prism/media/carriers/single/ATT/media/bootsamsung.qmg",
                "/prism/media/carriers/single/ATT/media/bootsamsungloop.qmg",
                "/prism/media/carriers/single/ATT/media/video/shutdown/shutdown.qmg",
            ]
        );
        assert!(galaxy_a71.files.contains(&usual[0].to_string()));

        let note_10 = install(
            &[
                "system/media/bootsamsung.qmg",
                "system/media/shutdown.qmg",
                "product/omc/TMB/res/media/bootsamsung.qmg",
            ],
            "BOOTMODE=true
             getprop() {
               case $1 in
                 persist.sys.omc_respath) echo /omr/res ;;
                 persist.sys.omc_path) echo /product/omc/TMB/conf ;;
               esac
             }",
        );
        assert_eq!(
            note_10.files,
            [
                "system/media/bootsamsung.qmg",
                "system/media/bootsamsungloop.qmg",
                "system/media/shutdown.qmg",
                "system/product/omc/TMB/res/media/bootsamsung.qmg",
                "system/product/omc/TMB/res/media/bootsamsungloop.qmg",
            ]
        );
        assert_eq!(note_10.mounts, no_mounts);
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .unwrap()
            .flat_map(|entry| {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path)
                } else {
                    vec![path]
                }
            })
            .collect()
    }
}
