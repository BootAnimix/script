# AGENTS.md

Guidance for people and coding agents working on BootAnimix, a suite for making Android boot animations. Read `docs/architecture.md` for the design; this file covers how to work here without breaking things.

## Map

| Path | What it is |
| :--- | :--- |
| `crates/core` | All domain logic: `desc.txt`, archives, import, validation, playback, export, Samsung's `.qmg` files |
| `crates/cli` | `bootanimix`, argument parsing and output only |
| `crates/tui` | `bootanimix-tui`: `app.rs` holds state and commands, `ui.rs` draws |
| `crates/gui` | `Studio`, the desktop session without any Tauri types, so it is testable |
| `apps/gui/src-tauri` | Tauri shell: one thin command per `Studio` method. **Separate Cargo workspace** |
| `apps/gui/src` | Svelte 5 + TypeScript interface |
| `docs/` | User guide, format matrix, compatibility notes, architecture |

Business rules belong in `crates/core`. If the CLI, TUI, or Studio needs one, call core; never reimplement it, least of all in TypeScript.

## Commands

Run from the repository root unless noted. All of these must pass before a change is done:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

cd apps/gui
npm run check                 # svelte-check, must report 0 errors and 0 warnings
npm run build

cd src-tauri                  # not covered by the commands above
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
```

- `npm run tauri dev` in `apps/gui` starts the Studio with hot reload. A plain browser only shows a "desktop app" notice.
- `npm run tauri build -- --no-bundle && npm run smoke` (Windows) drives the release build through the tour, an edit, and both exports. Run it after touching the CSP, capabilities, IPC, or the tour. It is the only check that sees those.
- Tests that need FFmpeg skip themselves when it is missing.

## Rules that protect users

1. **Every entry in `bootanimation.zip` is `ZIP_STORED`.** Android ignores compressed entries. Write archives through `stage_bootanimation_zip`, which reopens and verifies them.
2. **Outputs are atomic.** Write to a temporary file beside the target, validate, then `persist_over`. A failed export must leave the old file intact.
3. **Source files are read-only.** Import copies. Nothing deletes or rewrites what the user pointed at, and replacing a project is always an explicit choice (`ExistingProject::Replace`, `--force`, a checkbox).
4. **No silent quality loss.** JPEG is never re-encoded unless a transform needs new pixels.
5. **Paths from archives and manifests are hostile.** Use `ensure_safe_relative_path`, `resolve_asset_path`, or `is_safe_archive_entry_path`.
6. **No panics on user input.** Return `CoreError` with a message that says what to do. Messages reach users directly, without a prefix in the Studio.

## Facts about Android that look like bugs

Checked against AOSP `BootAnimation.cpp`, which wins over its `FORMAT.md`:

- The last line of `desc.txt` must end with `\n` or it is dropped. A byte order mark breaks the header, and `\r` breaks `$SYSTEM`.
- The progress flag is a number. Older versions of BootAnimix wrote `p`, which turns progress off. We read both and write `1`.
- Frames play in byte order of their names, so `10.png` comes before `2.png`. Exports renumber them with zero padding.
- Frames without `trim.txt` are stretched to the full screen, whatever their size.
- `PAUSE` and `FADE` count frames, not seconds. `COUNT` 0 means until boot finishes.
- Only the first interrupted `f` part fades. Holds are cut short once boot is finished.
- Clock and progress fonts fall back to built-in ones, so a missing font is only worth an info message.

## Facts about Samsung phones

- They ignore `bootanimation.zip` and play `bootsamsung.qmg` once, `bootsamsungloop.qmg` until boot finishes, and `shutdown.qmg` at power-off. Nothing plays after the loop. `docs/qmg-format.md` has the format and the sources.
- The speed belongs to the phone, not to the file: 12 frames per second, or the property `boot.fps`. That is why the export picks frames anew.
- Samsung's guidelines (12 frames per second, at most 99 frames, 30 for switching off) are notes and not errors, because Samsung's own files exceed them. A frame larger than its bare pixels is an error, because Samsung's decoder is said to refuse it.
- Nobody has tried our files on a phone. Do not claim otherwise. The writer only uses what Samsung's own files use (version 11, edge blocks in full), so do not make it cleverer without a real file that does the same.
- `INSTALL_SCRIPT` and `BOOT_SCRIPT` in `samsung.rs` run as root on people's phones. Keep them POSIX, never change a file outside of `MODPATH`, write removals as `"${MODPATH:?}/…"`, and add a made-up phone to `the_installer_finds_the_animation_of_the_phone` for every new case.
- Never commit Samsung's files, not even as fixtures.

## Data model traps

- `descriptor.parts` and `manifest.parts` are **not index-aligned**. `$SYSTEM` has no assets, and two declarations may share a directory. Look assets up by name with `manifest.part(name)` or `studio.assetsOf(name)`.
- Part names are also stored in `dynamic_colors.part_path` and `samsung.shutdown_part`. Renaming a part has to change them, too.
- The manifest is versioned (`schema_version`). New fields need `#[serde(default)]` so that old projects still open. Deserialization must accept every project ever written.
- Diagnostic codes (`BA-…`) are public, because scripts match on them. Add new ones; never reuse or renumber.

## Studio conventions

- `src/lib/types.ts` mirrors the Rust serde types by hand. Change both sides together, then run the app. TypeScript cannot notice a mismatch.
- All state lives in `src/lib/studio.svelte.ts`. Change the project only through `studio.edit(label, change)`. It queues edits so that each one sees the previous result, and makes each a single undo step.
- The snapshot is `$state.raw`. Replace it, never mutate it.
- Every Tauri command is `#[tauri::command(async)]`. Plain commands run on the main thread and freeze the window.
- The session lock is held only to read or swap state, never while decoding, importing, or exporting.
- HTML drag and drop does not work inside the window, because the system uses it for dropped files. Use `trackDrag` from `src/lib/drag.ts`.
- Toasts are hidden behind modal dialogs. Show errors that belong to a dialog inside it.
- `src/lib/frames.svelte.ts` is tuned to preview 1080×2400 at 60 fps. Measure before adding work per frame.
- Tour steps are in `src/lib/tour.svelte.ts` and find their target by `data-tour`. If you move or remove a panel, update its step.
- Keep the interface neutral, so that frames keep their true colours. Colours and shared controls are in `src/app.css`. Use them instead of new ones.
- Everything works with the keyboard and has an accessible name. New shortcuts also go into `HelpDialog.svelte`.
- Ctrl+Z belongs to the project unless text is being typed that is not stored yet. `src/lib/typing.ts` decides. Never let the browser's own undo run otherwise: it changes fields without telling the project.

## Writing for users

Plain words, sentence case, no jargon where a description works: "Until boot finishes" rather than "COUNT=0". Interface text uses British spelling ("colour"). Say what happened and what to do next. Do not promise anything about phones that we have not checked.

## Tests

- Core changes need a unit test next to the code. Use `tempfile` and `encode_solid_png`; do not commit binary fixtures.
- Test behaviour a user could notice, with a name that states it: `an_edited_sample_is_never_replaced`.
- Parser and archive invariants have property tests in `crates/core/tests`.

## Releases

The version is in three files that must agree: `Cargo.toml`, `apps/gui/src-tauri/Cargo.toml`, and `apps/gui/package.json` (then refresh the lockfiles). Nothing else hard-codes it. Update `CHANGELOG.md`, then push a `v*` tag. The release workflow refuses a tag that does not match. Running it by hand on a branch (`gh workflow run release.yml --ref <branch>`, no slash in the name) builds everything without publishing.

Linux builds are pinned to an old Ubuntu, and `check-glibc.sh` fails the build if a binary needs a newer glibc than `MAX_GLIBC`. Do not switch them to `ubuntu-latest`.

Commits follow [Conventional Commits](https://www.conventionalcommits.org), for example `fix(core): keep the last frame of a trimmed part`.
