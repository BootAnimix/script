# Architecture

One Rust library, `bootanimix-core`, holds every rule about boot animations. The three applications are thin layers over it.

```text
                        bootanimix-core
        ┌───────────────┬──────┴────────────┐
  bootanimix-cli   bootanimix-tui     bootanimix-gui      (session, no Tauri)
                                            │
                                  apps/gui/src-tauri      (window and IPC)
                                            │
                                     apps/gui/src         (Svelte interface)
```

## Project folder

```text
my_project/
├── project.bootanimix.json     the manifest: descriptor, frame lists, export settings
├── assets/<part>/…             copies of the imported frames and sounds
├── clock_font.png              optional, as is progress_font.png
└── dist/                       default place for exports from the Studio
```

The manifest refers to assets by relative path, so a project can be moved. Editing only changes the manifest: frames are reordered, duplicated, and removed by changing references, which keeps undo cheap and the files on disk untouched.

## `crates/core`

| Module | Responsibility |
| :--- | :--- |
| `model`, `descriptor` | Typed `desc.txt`, parser, deterministic writer, and lints for lines that a device would read differently than a person |
| `frames` | Natural ordering (`f2` before `f10`), and zero-padded output names |
| `archive` | Safe ZIP reading, telling animations and modules apart, and writing of verified `ZIP_STORED` archives. Rejects traversal, oversized entries, and names that differ only in case |
| `manifest` | The project file: versioning, atomic saving, path checks |
| `import` | Folders, part folders, unpacked animations, archives, modules, videos, Samsung files. Everything is staged and swapped in at the end, so a failed import changes nothing |
| `transform` | Per-frame work during export: resize, trim, flatten, convert, lossless PNG |
| `pipeline`, `magisk` | Build `bootanimation.zip`, wrap it in a module, verify both layers |
| `qmg` | Samsung's file format, frame by frame: a reader that trusts nothing, and a writer that decodes and compares every frame. Described in [The QMG format](qmg-format.md) |
| `samsung` | Which frames go into which of the three files that Samsung phones play, and the module with its installer |
| `validator` | Diagnostics with stable codes, for projects, archives, modules, and `.qmg` files. `ValidationCache` remembers decoded headers by file size and time, so checking after every edit stays fast |
| `playback` | The frame-by-frame schedule, a port of the logic in `BootAnimation.cpp`, and video export |
| `editor` | Undo and redo over manifest snapshots, with labels and a saved marker |
| `sample` | Generates the sample project |

CPU-heavy loops over frames use `util::parallel_map`, which keeps results in order.

## The Studio

**Session (`crates/gui`).** `Studio` owns the open project behind a mutex that is held only to read or swap state. Slow work runs on a copy. Each operation returns a complete `WorkspaceSnapshot` with the manifest, diagnostics, playback schedule, undo labels, and saved state. The interface never patches its own copy.

**Shell (`apps/gui/src-tauri`).** One async command per session method. Frames travel as raw bytes. A panic becomes an error message, so the interface is never left waiting. The shell is a separate Cargo workspace, which keeps webview libraries out of CLI and TUI builds.

**Interface (`apps/gui/src`).**

| File | Responsibility |
| :--- | :--- |
| `lib/studio.svelte.ts` | All state and actions. Edits are queued, so quick changes cannot overwrite each other |
| `lib/player.svelte.ts` | The playhead. Follows the clock, not the decoder |
| `lib/frames.svelte.ts` | Decodes frames at display size off the main thread, ahead of the playhead, within a memory budget |
| `lib/tour.svelte.ts` | Steps of the guided tour |
| `components/` | One file per panel or dialog |

The interface uses no component library. Shared controls and design tokens are in `app.css`, icons come from `carbon-icons-svelte`, and IBM Plex is bundled. The content security policy allows no remote requests.

**Icons.** The artwork is in `apps/gui/brand/`. Regenerate the platform icons in `apps/gui` with `npx tauri icon brand/bootanimix-square-1024.png --output src-tauri/icons`, then delete the generated `android/` and `ios/` folders.

## Preview model

The schedule is computed for a limited window, 3600 ticks in the Studio. Since a real boot has no fixed length, endless parts play twice and then boot "finishes". From there, `p` parts stop, `c` parts play out, and the first `f` part fades. Users can move that moment themselves. `is_infinite`, `window_capped`, and `fidelity_warnings` record where the schedule differs from a device.
