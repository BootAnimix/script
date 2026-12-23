# BootAnimix

Make Android boot animations on your computer: import frames, a video, or an existing `bootanimation.zip`, see exactly how a phone will play it, and export a file that has been checked before you flash it. Samsung phones, which use a format of their own, are covered as well.

![BootAnimix Studio with the sample project open: parts on the left, the phone preview in the middle, settings on the right](docs/images/studio.png)

Three tools share one Rust library, so they always agree:

| | For | Start it with |
| :--- | :--- | :--- |
| **BootAnimix Studio** | Visual editing on Windows, macOS, and Linux | the installed app |
| **`bootanimix`** | Scripts, CI, and quick checks; `--json` on every command | `bootanimix --help` |
| **`bootanimix-tui`** | Editing in a terminal, also over SSH | `bootanimix-tui [PROJECT]` |

Everything runs locally, and nothing is uploaded.

## Download

Pick your file from the [latest release](https://github.com/BootAnimix/script/releases/latest):

| | BootAnimix Studio | Command line and terminal editor |
| :--- | :--- | :--- |
| **Windows** | `…_x64-setup.exe` (or the `.msi`) | `bootanimix-…-x86_64-pc-windows-msvc.zip` |
| **macOS, Apple silicon** | `…_aarch64.dmg` | `bootanimix-…-aarch64-apple-darwin.tar.gz` |
| **macOS, Intel** | `…_x64.dmg` | `bootanimix-…-x86_64-apple-darwin.tar.gz` |
| **Linux, x86-64** | `…_amd64.AppImage`, `.deb`, or `.rpm` | `bootanimix-…-x86_64-unknown-linux-gnu.tar.gz` |

The apps are not signed with a paid developer certificate, so your system asks before it opens them the first time:

- **Windows:** if SmartScreen appears, choose *More info*, then *Run anyway*.
- **macOS:** try to open the app once, then go to *System Settings → Privacy & Security* and choose *Open Anyway*.

On **Linux**, the files need glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36). Make the AppImage executable before you start it.

## First steps

**In the Studio**, choose *Take the two-minute tour*. It opens a sample animation and walks through the preview, the timeline, editing, and exporting. You can also drop a folder of images, a video, or a ZIP onto the window.

**On the command line:**

```bash
bootanimix sample ./my-first-animation                      # something to play with
bootanimix import ./frames --output ./my_project --fps 30   # or a video, a zip, a Magisk module
bootanimix validate ./my_project
bootanimix build ./my_project --output bootanimation.zip
bootanimix export magisk ./my_project --output module.zip
bootanimix export samsung ./my_project --output samsung.zip # for Samsung phones
```

The [user guide](docs/user-guide.md) covers the rest, including what to do when an animation does not show up on the phone.

## What you can rely on

- **Archives that Android can read.** Android only plays uncompressed (`ZIP_STORED`) entries. Every archive is written to a temporary file, reopened, and validated. Only then does it replace an earlier one.
- **Your files stay yours.** Frames are copied into the project and never modified. Resizing, format conversion, and cropping happen during export, and only if you ask.
- **A faithful preview.** Loops, holds, fades, trimmed frames, and the moment boot finishes follow the logic of AOSP's `BootAnimation.cpp`. What the preview cannot show is listed under *Checks*.
- **The documented format.** Part types `p`, `c`, and `f`, `$SYSTEM`, backgrounds, clocks, `dynamic_colors`, progress, `trim.txt`, and `audio.wav`. See the [support matrix](docs/format-support.md).
- **Samsung phones.** They ignore `bootanimation.zip`, so the same project can also become a module with their `.qmg` files. Existing `.qmg` files can be imported and edited.

## Limits

- Installing a boot animation needs a rooted phone or a custom ROM.
- Samsung has never documented its `.qmg` format. We checked our understanding against [Samsung's own files](docs/qmg-format.md), but have not tried an exported one on a phone.
- Manufacturers change Android's boot animation player. A validated file follows the documented format, but only the phone itself proves that it plays. See [compatibility notes](docs/compatibility.md).
- Importing videos and exporting previews as video need [FFmpeg](https://ffmpeg.org) on your `PATH`. Nothing else does.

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

[MIT](LICENSE). Data from another project has its own [notice](THIRD-PARTY.md).
