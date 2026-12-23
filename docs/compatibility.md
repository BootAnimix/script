# Compatibility & Device Notes

Android's `bootanimation` binary (`frameworks/base/cmds/bootanimation`) has a deceptively simple format, but OEM customizations and subtle rules in `BootAnimation.cpp` cause real-world failures when tools cut corners.

## 1. Archive & Storage Rules

- **`ZIP_STORED` (Method `0`) is mandatory for `bootanimation.zip`:**
  - `BootAnimation.cpp` maps the archive into memory (`FileMap`) and reads frame entries directly. Any entry compressed with `DEFLATE` (method `8`) is skipped or causes the animation to abort back to the stock Android shine logo.
  - Note: When packaging a **Magisk module**, the outer `module.zip` can be standard DEFLATE or Stored, because Magisk extracts `module.zip` into `/data/adb/modules/<id>/` during installation. However, the inner `system/media/bootanimation.zip` placed inside the module **must** remain uncompressed (`compression_method == 0` for every entry).

- **Entry Ordering & Paths:**
  - `desc.txt` should be at the root of `bootanimation.zip` (no top-level wrapper folder like `my_anim/desc.txt`).
  - Frames play in byte order of their file names, so `10.png` comes before `2.png`. BootAnimix writes zero-padded names (`00000.png`, `00001.png`, ...).
  - Archive paths must always use forward slashes (`/`) even when built on Windows.

## 2. Image Formats (PNG vs JPEG)

- **PNG (Recommended Default):**
  - Official AOSP `FORMAT.md` specifies PNG frames.
  - 8-bit RGB or RGBA PNGs work reliably across stock AOSP, LineageOS, Pixel, and custom ROMs.
  - 16-bit per channel PNGs or unusual interlaced PNGs can fail or render improperly on some older Skia/OpenGL ES decoders; warn when encountered.
- **JPEG:**
  - Supported by AOSP's decoder in practice and used by many older animations (`main.py` in 2.x only output `.jpg`), but introduces lossy compression artifacts on flat logos/text and does not support transparency.
  - BootAnimix keeps source frames in their original format by default and uses PNG as the default when generating new frames.

## 3. Part Types & Timing (`p`, `c`, `f`, `$SYSTEM`)

- `p` (play unless interrupted): Loops `COUNT` times (`0` = infinite until `service.bootanim.exit` is set), then pauses `PAUSE` frames. If boot completes mid-part, playback stops immediately (or moves to remaining `c` parts).
- `c` (play to completion): Plays all frames and repeats even after the system signals boot completion. Caution: setting `c 0 ...` (infinite loop on a `c` part) can soft-hang the boot screen on some builds because the animation refuses to exit! The validator flags `c` parts with `COUNT == 0` as a high-severity warning.
- `f` (fade out when interrupted): Syntax is `f COUNT PAUSE PATH FADE [#RGBHEX [CLOCK1 [CLOCK2]]]`. Notice `FADE` is an extra integer field right after `PATH` that does **not** exist on `p` or `c` lines.

## 4. System Overlay Paths (Magisk)

AOSP looks in the boot animation APEX first, then in `/product/media`, `/oem/media`, and `/system/media`, and plays the first `bootanimation.zip` it finds. Real devices vary:
- **AOSP / LineageOS / most custom ROMs:** `/system/media/bootanimation.zip`
- **Google Pixel / modern Treble devices:** Often `/system/product/media/bootanimation.zip` (mounted at `/product/media/bootanimation.zip`)
- **Some OEMs (OnePlus / Xiaomi / Nothing):** May use `/system/product/media/bootanimation.zip` or `/system/system_ext/media/bootanimation.zip`.
- **Samsung (One UI):** Plays its own `.qmg` files and does **not** play `bootanimation.zip` without a custom bootanimation binary. See below.

Because of this, the Magisk module exporter defaults to `system/media/bootanimation.zip` (or `system/product/media/bootanimation.zip` when selected) and allows overriding the target path inside the module.

## 5. Samsung Phones (`.qmg`)

The format and where our knowledge comes from are described in [The QMG format](qmg-format.md). Nothing in this section has been tried on a phone by us.

- **Three files, no `desc.txt`:** `bootsamsung.qmg` plays once, `bootsamsungloop.qmg` repeats until boot completes, and `shutdown.qmg` plays at power-off. There is no outro, fade, clock, progress, or sound, and no way to wait for the end of a part. The export lists everything it has to leave out.
- **Speed:** 12 pictures per second unless the property `boot.fps` says otherwise. The module sets it in `system.prop`. The export picks evenly spaced frames, so the animation keeps its length at any speed.
- **Colours:** RGB565. Colours in between are mixed with a fixed 4×4 pattern unless that is switched off.
- **Places:** `customize.sh` looks into the folder `media` of `/system`, `/product`, `/system_ext`, and `/vendor`, and into the folder of the carrier, which the properties `persist.sys.omc_respath` and `persist.sys.omc_path` name. It replaces the files wherever it finds `bootsamsung.qmg`, and stops if there is none.
- **Root apps:** Magisk mounts the files itself. KernelSU and APatch need a metamodule for that, and neither can replace files on partitions such as `/prism` or `/omr`. For those cases the module keeps a small `post-fs-data.sh`, which puts the files in place with bind mounts.
- **Recovery:** Properties and partitions are often missing there, so the installer falls back to `/system/media`. Installing in the app is more reliable.
