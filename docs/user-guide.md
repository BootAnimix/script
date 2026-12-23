# User guide

## How a boot animation works

A `bootanimation.zip` holds folders of images, called parts, and a text file, `desc.txt`, that says how to play them. Most animations use three parts: an intro that plays once, a loop that repeats until the phone is ready, and a short outro.

What happens to a part when boot finishes depends on its mode:

| Mode | In the Studio | Use it for |
| :--- | :--- | :--- |
| `p` | Stop when boot finishes | intros and loops |
| `c` | Always play to the end | a short outro |
| `f` | Fade out when boot finishes | loops on recent Android versions |

Holds and fades are counted in frames. At 30 frames per second, a hold of 15 lasts half a second.

Samsung phones use other files, which BootAnimix makes from the same project. See [Samsung phones](#samsung-phones).

## Studio

### Start a project

Import a folder of images, a video or GIF, an existing boot animation, or a Samsung `.qmg` file, or drop it onto the window. If a folder contains subfolders, each becomes a part. Frames are copied into a new project folder, and the originals are not touched.

### Preview

Press <kbd>Space</kbd> to play. Loops are shown twice, then boot "finishes" at the flag. Drag the flag, or choose *Finish boot now* while playing, to check the hand-over to the outro at any moment.

### Edit

- Drag parts and frames to reorder them. Shift-click and Ctrl-click select several frames.
- *Play there and back*, in the menu above the frames, adds the frames in reverse so that a clip loops without a jump.
- The right side has settings for the selected part, the whole animation, and *Checks*, which lists problems and often fixes them with one click.
- Everything can be undone with <kbd>Ctrl</kbd>+<kbd>Z</kbd> and redone with <kbd>Ctrl</kbd>+<kbd>Y</kbd>. Press <kbd>?</kbd> for all shortcuts.

### Export

*Magisk module* suits most rooted phones, and *Samsung module* is the one for [Samsung phones](#samsung-phones). *bootanimation.zip* is the plain file for ROM builds. *Video* makes an MP4 to share. Under *Size and quality*:

- *Make PNG files smaller* never changes a pixel.
- *Crop empty borders* writes `trim.txt`, which saves a lot of graphics memory when only part of the screen moves.
- *Scale frames* adapts the animation to another screen.

## Samsung phones

Samsung phones ignore `bootanimation.zip`. They play three files of their own: one after switching on, one that repeats until Android has started, and one when they are switched off. As with other phones, replacing them needs root.

### Export

Choose *Samsung module* and look at *What the phone will show*:

- Everything before the endless part plays once. The endless part repeats until the phone has started. Parts after it are left out, because these phones stop right there.
- *Switching off* can show one of your parts, too. Otherwise the phone keeps its own animation.
- *Pictures per second* is 12 on these phones. The animation keeps its length, but fast movement looks less smooth than in the preview. You can ask for more. If the animation then plays too slowly, your phone insists on 12, so export it again with that.
- Samsung's guidelines allow 99 frames each for switching on and for the loop, and 30 for switching off. Longer animations are in use, but the export tells you if yours is one.
- The animation should have the size of the screen, for example 1080 × 2340. If it does not, use *Scale frames* under *Size and quality*.

Copy the file to the phone, install it in Magisk, KernelSU, or APatch, and restart. The installer finds the animation of the phone, also where a carrier has its own, and changes nothing on phones without one. Remove the module to go back.

We have not tried an exported file on a phone yet. What we know, and from where, is in [The QMG format](qmg-format.md).

### Import

Pick `bootsamsung.qmg`, and the files for the loop and for switching off come along from the same folder. Folders with these files and modules that contain them work as well. The format has fewer colours than PNG, so use the original images if you have them.

## Command line

```bash
bootanimix sample ./demo                              # create a sample project
bootanimix import ./frames -o ./project --fps 30      # frames, or a folder per part
bootanimix import ./clip.mp4 -o ./project --start 2 --end 6 --dimensions 1080x2400
bootanimix import ./module.zip -o ./project --force   # replace an existing project
bootanimix info ./project
bootanimix validate ./project                         # or an archive, module, or .qmg file
bootanimix preview ./project --loop-limit 2 -o preview.mp4
bootanimix build ./project -o bootanimation.zip --optimize-png --generate-trim
bootanimix build ./project -o small.zip --resize 720x1600 --resize-mode contain
bootanimix export magisk ./project -o module.zip \
  --id my_boot --name "My boot animation" \
  --target-path system/product/media/bootanimation.zip
bootanimix export samsung ./project -o samsung.zip --shutdown-part part2
bootanimix export samsung ./project -o ./files --files-only    # without a module
bootanimix import ./bootsamsung.qmg -o ./project               # brings the loop along
```

Add `--json` to any command for machine-readable output. The exit code is 0 on success, 1 on an error, and 2 when `validate` finds that the animation is invalid.

## Terminal workspace

Run `bootanimix-tui ./project`. Keys 1 to 5 switch panes, `:` opens the command line, and pane 5 lists every command and key.

## Troubleshooting

**The phone still shows the old animation.** Phones look in different places. Export the Magisk module again for the other location (*Where the phone looks for it*, or `--target-path`). Pixels and many newer phones use `system/product/media/bootanimation.zip`. Samsung phones ignore the file altogether and need a *Samsung module*. Install that one in the app, not in recovery, where the installer cannot see everything.

**The phone shows the plain Android logo.** Android rejected the file. Run `bootanimix validate` on it. Typical causes are compressed entries (`BA-ARC-001`) and a `desc.txt` that is not at the top level (`BA-ARC-004`). Importing the file and exporting it again fixes compression.

**The animation stutters.** Repeating parts are kept in graphics memory uncompressed. Use fewer frames in the loop, 30 frames per second, or *Crop empty borders*.

**A Samsung phone plays the animation too slowly.** It ignores the speed that the module asks for. Export again with 12 pictures per second.

**The phone never finishes booting.** A part that always plays to the end must not loop forever (`BA-DSC-004`). Disable the module in Magisk's safe mode, or delete its folder in `/data/adb/modules` from recovery.

**Frames look squashed.** Their size differs from the animation size, and Android stretches them (`BA-FRM-003`). Change the size under *Animation*, or choose *Scale to fit on export*.

**Export is blocked by unrecognised lines.** The imported `desc.txt` has lines that only a certain manufacturer understands (`BA-DSC-007`). Remove them under *Checks*, or pass `--drop-unknown`.

**Videos cannot be imported.** Install FFmpeg (`winget install Gyan.FFmpeg`, `brew install ffmpeg`, or `apt install ffmpeg`), restart the app, and confirm with `bootanimix doctor`.
