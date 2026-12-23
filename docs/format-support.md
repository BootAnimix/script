# Boot Animation Format Support (`FORMAT.md` Reference)

Reference consulted: AOSP `platform/frameworks/base/+/master/cmds/bootanimation/FORMAT.md` and Magisk module specification (`https://topjohnwu.github.io/Magisk/guides.html`).

## Format feature matrix

| Feature | AOSP Reference | Status | Parser / Serializer | Preview Engine | Validator / Tests | Notes & Compatibility |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| `bootanimation.zip` `ZIP_STORED` (`0`) | Mandatory (`zip -0qry`) | **1. Supported & Tested** | Enforced on write; reopened & verified | N/A | `BA-ARC-001`, unit + proptest | Any compressed entry fails build verification and never overwrites previous output. |
| Header `WIDTH HEIGHT FPS` | Mandatory 1st line | **1. Supported & Tested** | Parsed & serialized with trailing `\n` | Sets canvas aspect & tick rate | `BA-DSC-001`, `BA-DSC-002` | Rejects `0` or >`16384` dimensions. |
| Header `[PROGRESS]` (integer) | Optional 4th token | **1. Supported & Tested** | Parsed & serialized | Listed as not shown | `BA-DSC-008` (flags `p`) | AOSP reads a number here. The letter `p` turns progress off, so it is read for old files and written as `1`. `progress_font.png` is optional. |
| `dynamic_colors PATH #RGB1..4 [START END]` | Optional 2nd line | **1. Supported & Tested** | Parsed, validated & round-tripped | Discloses runtime property limitation | `BA-DSC-006`, `descriptors.rs` | End colors come from `persist.bootanim.color1..4` on device. |
| Part modes `p` & `c` | Mandatory per part | **1. Supported & Tested** | Parsed & serialized | Models interruptible vs completion | `BA-DSC-004` (warns on `c 0` infinite loop) | `c 0` soft-hangs boot on many ROMs. |
| Part mode `f` (fade out) | `f COUNT PAUSE PATH FADE ...` | **1. Supported & Tested** | Parsed & serialized (`FADE` after `PATH`) | Models opacity decay on first interrupted `f` part | `descriptor::tests`, `playback::tests` | `FADE=0` behaves like `p`. |
| Special part `$SYSTEM` | `/system/media/bootanimation.zip` | **2. Parsed & Preserved** | Parsed & round-tripped | Emits desktop fidelity warning | `descriptors.rs` | Device-only fallback path. |
| Repeat `COUNT` (`0` = infinite) | Mandatory per part | **1. Supported & Tested** | Typed `RepeatCount::{Infinite, Finite(u32)}` | Never invents fake finite duration | `playback::tests` | Preview uses configurable tick window. |
| `PAUSE` duration in frames | Mandatory per part (in frames) | **1. Supported & Tested** | `pause_frames: u32` | Holds final frame of part for `PAUSE` ticks | `playback::tests` | Explicitly labeled in frames in CLI/TUI/GUI. |
| Part `#RGBHEX` background | Optional `#RRGGBB` | **1. Supported & Tested** | Typed `RgbColor` | Renders part background color | `descriptors.rs` | Used for `trim.txt` bounding-box calculation. |
| `CLOCK1` / `CLOCK2` coords | Optional (`c`, `n`, `-n`) | **1. Supported & Tested** | Typed `ClockPosition` / `ClockCoord` | Listed as not shown | `BA-DSC-006`, `descriptors.rs` | `clock_font.png` is optional; the device has a built-in font. |
| PNG & JPEG frames | PNG primary; JPEG common | **1. Supported & Tested** | Preserves source bytes unless transform requested | Decoded on demand | `BA-FRM-001`..`005` | Lossless PNG optimization verifies decoded RGBA pixels match. |
| `trim.txt` (`WxH+X+Y`) | Optional per-part file | **1. Supported & Tested** | Parsed, validated, and optionally generated | Frames drawn at their rectangle | `BA-TRM-001`, `pipeline::tests` | Checks line count == frame count and `X+W <= WIDTH`, `Y+H <= HEIGHT`. |
| `audio.wav` per part | Optional per-part WAV | **2. Parsed & Preserved** | Copied into part during import/build | Discloses OEM boot audio note | `pipeline.rs` | Many OEMs disable boot audio in SurfaceFlinger. |
| Samsung `.qmg` files | None, see [The QMG format](qmg-format.md) | **1. Supported & Tested**, but not on a phone | Reads versions 11 and 15, writes version 11 without loss beyond RGB565 | Shown like any other project after import | `BA-QMG-001`..`003`, `qmg::tests`, `samsung::tests`, checked against 904 frames of real files | Exports the intro, the loop, and one part for switching off. The export names whatever it leaves out. |
| Unknown vendor directives | Non-AOSP custom lines | **3. Parsed / Refused for Rewrite** | Captured in `parse_descriptor_lenient` | N/A | `BA-DSC-007` | Export stops until they are removed (`--drop-unknown`, or one click under *Checks*). |
