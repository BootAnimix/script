# Changelog

## [4.1.0] - 2026-12-23

### Added
- **Samsung phones:** export a module with the `.qmg` files that they play instead of `bootanimation.zip`: the intro, the loop, and, if you like, a part for switching off. The export shows what the phone will play and lists everything that it cannot show. It is in the Studio's export dialog, `bootanimix export samsung`, and `:samsung` in the terminal workspace. We have not tried the result on a phone yet.
- **Samsung phones:** import and edit `.qmg` files, folders that hold them, and modules that contain them.
- The installer of a Samsung module finds the animation of the phone, also where a carrier has its own, and changes nothing on phones without one. It is written for Magisk, KernelSU, and APatch.
- The export keeps to [Samsung's guidelines](docs/qmg-format.md#samsungs-guidelines): 12 frames per second unless you choose otherwise, a note if an animation has more than 99 frames (30 for switching off), and a warning in the installer if the screen has another size.
- **CLI:** `export samsung --files-only` writes only the `.qmg` files, and `inspect`, `validate`, and `preview` accept them. `validate` finds damaged files (`BA-QMG-001`), frames that are too large for a phone (`BA-QMG-002`), and very long animations (`BA-QMG-003`).
- `docs/qmg-format.md` describes the format and how we checked it.

### Fixed
- **CLI:** `inspect` and `validate` look at the animation inside a Magisk module. Before, every module was reported as invalid because it has no `desc.txt` of its own.

## [4.0.1] - 2026-12-16

### Added
- **TUI:** Ctrl+Z, Ctrl+Y, and Ctrl+S for undo, redo, and save.

### Fixed
- **Studio:** Ctrl+Z and Ctrl+Y work while a setting has focus. They were ignored there, or changed the number on screen but not the project.
- **Studio:** keyboard shortcuts work with non-Latin keyboard layouts.
- The Linux downloads start on older systems again (glibc 2.35, such as Ubuntu 22.04 and Debian 12). The 4.0.0 files need glibc 2.43.

## [4.0.0] - 2026-12-16

The Studio was rebuilt around real previews and a guided tour, and the whole suite was checked against AOSP's `BootAnimation.cpp`.

### Added
- **Studio:** a guided tour for newcomers, a welcome screen with recent projects, and a generated sample animation.
- **Studio:** import folders, videos, GIFs, archives, and Magisk modules from the app or by dropping them onto the window.
- **Studio:** the preview shows the actual frames, at full speed for 1080×2400 at 60 fps, with trims, backgrounds, and fades. Choose when boot finishes and watch the hand-over.
- **Studio:** drag to reorder parts and frames, select several frames, duplicate, reverse, play there and back, rename parts, add a boot sound, and set the fade length and export options.
- **Studio:** problems can be fixed with one click, and closing or switching projects asks about unsaved changes.
- **Studio:** export a preview video, show exports in their folder, and use the keyboard for everything.
- **CLI:** `sample`, `import --start`, `--end`, and `--force`, `build --drop-unknown`, `preview --boot-exit-tick` and `--loop-limit`, module metadata options for `export magisk`, and exit code 2 for invalid animations.
- **TUI:** pixel preview, background jobs, confirmation before losing changes, undo and save shortcuts, and pasting paths.
- **Core:** import of one folder per part, unpacked animations, and Magisk modules, and checks for `desc.txt` lines that a device reads differently (`BA-DSC-008`), unusable part names (`BA-DSC-009`), and graphics memory (`BA-PRF-002`).
- Magisk modules can also be flashed from recovery.
- `AGENTS.md`, and a smoke test that drives the release build of the Studio.

### Changed
- Videos imported at a fixed size get black bars instead of being stretched.
- Missing clock and progress fonts are no longer warnings, because Android has built-in ones.
- The Studio no longer uses the Carbon component library. Its selects reported changes that nobody made.
- The core API changed: edits go through `EditableProjectSession::edit`, and importing has moved from `pipeline` to `import`.

### Fixed
- Boot progress never appeared on devices, because the header contained `p` where Android expects a number.
- A second edit in the Studio discarded the first one.
- Export messages in the Studio showed `undefined`.
- Settings could be applied to the wrong part when an animation had a `$SYSTEM` part or used a folder twice.
- JPEG frames were re-encoded during lossless optimization.
- Trimmed frames were resized and trimmed again as if they were full frames.
- Failed imports and builds no longer leave partial projects or damaged archives behind.
- The preview now follows Android when boot finishes during a fade, a hold, or an endless part.
- Numbered names such as `shot (1).png` are sorted correctly, and hidden macOS files are ignored.
- Piping CLI output into a program that closes early no longer causes a panic.

## [3.5.1] - 2026-10-21

### Changed
- Product branding and every declared version now report **3.5.1**: the README and docs, the Studio header and window title, the CLI about/doctor output, the TUI banner, and the Cargo/npm/Tauri package metadata.

### Fixed
- BootAnimix Studio no longer launches with a hard-coded three-part sample animation. The Tauri session and the browser fallback now start with an empty `untitled` project, and the parts browser, preview stage, timeline, diagnostics, and export controls show an explicit empty state until a real project folder is opened. Save is disabled until a project directory is loaded.

## [3.5.0] - 2026-10-21

### Changed
- Rebuilt BootAnimix Studio on IBM's **Carbon Design System** (`carbon-components-svelte`) with locally bundled IBM Plex type, replacing the previous ad-hoc dark dashboard styling. The shell now uses Carbon buttons, fields, selects, toggles, tabs, accordions, modal, notifications, and icons, pruned for production with `carbon-preprocess-svelte`. Carbon's CDN font declarations are stripped at build time so the desktop app makes no runtime font requests.
- Reworked the Studio layout for the 980×640 minimum window: the stage toolbar wraps, the preview scales to the available stage area, and the inspector no longer overlaps the toolbar.

### Added
- Added the new BootAnimix brand artwork under `apps/gui/brand/` and regenerated the complete Tauri desktop icon set (Windows `.ico`, macOS `.icns`, Linux PNGs, Microsoft Store logos) plus the studio favicon and header mark.

### Fixed
- Fixed the Studio's Save, Undo, and Open actions being inert after the Carbon migration (Carbon buttons do not forward native `on:click`), undo leaving the selection past the end of the project, and the scrubber collapsing to zero width.

## [3.0.0] - 2026-10-19

### Added
- **Shared Rust Core (`bootanimix-core`)**:
  - Typed `AnimationDescriptor` parser and deterministic serializer supporting `p`, `c`, `f` (fade-out), `$SYSTEM`, `dynamic_colors`, progress flag, `#RRGGBB` backgrounds, and `CLOCK1`/`CLOCK2` coordinates.
  - Natural numeric frame ordering (`order_frame_names`, `scan_directory_frames`) independent of filesystem iteration order.
  - Safe archive engine (`inspect_zip_file`, `write_stored_bootanimation_zip`, `safe_extract_zip`) that enforces `ZIP_STORED` (`compression == 0`), reopens generated archives to verify invariants, commits outputs transactionally, and blocks path traversal / zip bombs.
  - Structured validator (`validate_archive_file`, `validate_project`) with stable diagnostic codes (`BA-ARC-*`, `BA-DSC-*`, `BA-FRM-*`, `BA-TRM-*`, `BA-PRF-*`).
  - Frame-sequence import, optional FFmpeg video import (`import_video_with_ffmpeg`), pixel-verified lossless PNG optimization, and `trim.txt` bounding-box generation.
  - Accurate playback scheduler (`build_playback_schedule`) modeling repeats, infinite loops (`COUNT=0`), frame-based pauses, and fade-out parts.
  - First-class Magisk module exporter (`export_magisk_module`) with two-layer archive verification and configurable overlay paths (`system/media/bootanimation.zip`, `system/product/media/bootanimation.zip`, etc.).
- **CLI (`bootanimix`)**: Static-argument commands (`inspect`, `validate`, `import`, `build`, `preview`, `export magisk`, `info`, `doctor`) with `--json` output.
- **TUI (`bootanimix-tui`)**: Persistent Ratatui terminal workspace with 5 panes, command bar autocomplete, and background worker threads.
- **GUI (`apps/gui`)**: Tauri 2 + Svelte 5 + TypeScript visual editor featuring an asset browser, live preview canvas, filmstrip timeline, properties inspector, interactive diagnostics, undo/redo history, and reviewed export dialog. The desktop shell is a real Tauri app: the Rust core owns the session state and the export path, so "Verify & Write Package" now writes a real `ZIP_STORED` archive (or Magisk module) instead of only logging a result.
- **Release automation (`.github/workflows/release.yml`)**: Pushing a `v*` tag builds smoke-tested `bootanimix` and `bootanimix-tui` release binaries for Linux (x86_64), Windows (x86_64), and macOS (arm64 + x86_64) and publishes them to a GitHub Release with SHA-256 checksums, together with native **BootAnimix Studio** installers (NSIS/MSI, `.app`/`.dmg`, `.deb`/`.rpm`/`.AppImage`) built on per-OS runners. macOS bundles are ad-hoc signed so Gatekeeper does not flag them as damaged.

### Fixed
- `bootanimix-tui` now handles `--help`/`-h` and `--version`/`-V` instead of treating them as a project path and opening the interactive TUI.

### Removed
- Legacy 2.x Python tooling (`main.py`, `pyproject.toml`, `requirements.txt`). The Rust core and its three interfaces now cover every workflow the old script provided; the audit of that code lives on in `docs/audit-2x.md` and its history remains in Git.

### Fixed (from 2.x)
- Fixed destructive `shutil.rmtree` and unconditional `img_path.unlink()` in legacy `main.py` that could delete user source files.
- Fixed path-traversal vulnerability in ZIP extraction.
- Fixed `desc.txt` generator omitting the final trailing newline.

## [2.x / 3.1.0-python] - 2025-01-31
- Initial Python + Rich + MoviePy interactive script (`main.py`).
