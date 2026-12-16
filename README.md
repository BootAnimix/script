# BootAnimix

Make Android boot animations on your computer: import frames, a video, or an existing `bootanimation.zip`, see exactly how a phone will play it, and export a file that has been checked before you flash it.

![BootAnimix Studio with the sample project open: parts on the left, the phone preview in the middle, settings on the right](docs/images/studio.png)

Three tools share one Rust library, so they always agree:

| | For | Start it with |
| :--- | :--- | :--- |
| **BootAnimix Studio** | Visual editing on Windows, macOS, and Linux | the installed app |
| **`bootanimix`** | Scripts, CI, and quick checks; `--json` on every command | `bootanimix --help` |
| **`bootanimix-tui`** | Editing in a terminal, also over SSH | `bootanimix-tui [PROJECT]` |

Download them from the [releases page](https://github.com/BootAnimix/script/releases). Everything runs locally, and nothing is uploaded.

## First steps

**In the Studio**, choose *Take the two-minute tour*. It opens a sample animation and walks through the preview, the timeline, editing, and exporting. You can also drop a folder of images, a video, or a ZIP onto the window.

**On the command line:**

```bash
bootanimix sample ./my-first-animation                      # something to play with
bootanimix import ./frames --output ./my_project --fps 30   # or a video, a zip, a Magisk module
bootanimix validate ./my_project
bootanimix build ./my_project --output bootanimation.zip
bootanimix export magisk ./my_project --output module.zip
```

The [user guide](docs/user-guide.md) covers the rest, including what to do when an animation does not show up on the phone.

## What you can rely on

- **Archives that Android can read.** Android only plays uncompressed (`ZIP_STORED`) entries. Every archive is written to a temporary file, reopened, and validated. Only then does it replace an earlier one.
- **Your files stay yours.** Frames are copied into the project and never modified. Resizing, format conversion, and cropping happen during export, and only if you ask.
- **A faithful preview.** Loops, holds, fades, trimmed frames, and the moment boot finishes follow the logic of AOSP's `BootAnimation.cpp`. What the preview cannot show is listed under *Checks*.
- **The documented format.** Part types `p`, `c`, and `f`, `$SYSTEM`, backgrounds, clocks, `dynamic_colors`, progress, `trim.txt`, and `audio.wav`. See the [support matrix](docs/format-support.md).

## Limits

- Installing a boot animation needs a rooted phone or a custom ROM.
- Samsung phones use a different format (`.qmg`) and ignore `bootanimation.zip`.
- Manufacturers change Android's boot animation player. A validated file follows the documented format, but only the phone itself proves that it plays. See [compatibility notes](docs/compatibility.md).
- Importing videos and exporting previews as video need [FFmpeg](https://ffmpeg.org) on your `PATH`. Nothing else does.
- The macOS app is not notarized (right-click it, then choose *Open*), and the Windows installers are unsigned (SmartScreen will ask).

## Building from source

You need a current stable Rust toolchain. The Studio also needs Node.js 20 or newer and, on Linux, the [Tauri system packages](https://tauri.app/start/prerequisites/).

```bash
cargo test --workspace                 # library, CLI, TUI, and Studio backend
cargo run -p bootanimix-cli -- doctor
cargo run -p bootanimix-tui

cd apps/gui
npm install
npm run tauri dev                      # run the Studio
npm run tauri build                    # build installers
```

Contributors, human or not, should read [AGENTS.md](AGENTS.md) first. The [architecture overview](docs/architecture.md) explains how the pieces fit together, and the [changelog](CHANGELOG.md) lists what changed.

## License

[MIT](LICENSE)
