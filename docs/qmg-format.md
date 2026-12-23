# The QMG format

Samsung phones do not play `bootanimation.zip`. Their boot animations are QMG files, a format that Samsung has not published. This page describes the part of it that boot animations use, as implemented in `crates/core/src/qmg`.

## Where this comes from

Open-source projects have worked the format out from Samsung's software: [openQMG](https://github.com/minhmc2007/openQMG), [Qmg-studio](https://github.com/xBooM-SL/Qmg-studio), and [qmage-encoder](https://github.com/mertsan2007/qmage-encoder). The code here was written from their descriptions. The two difference tables are copied from openQMG, see [THIRD-PARTY.md](../THIRD-PARTY.md).

The reader was then checked against real files: 904 frames from the beginning of 20 public files, from Samsung firmware and from modules that people use on their phones, in versions 11 and 15 and in sizes from 352×590 to 1080×2408. Every stream was used up exactly, which would not happen if a rule were wrong.

**Exported files have not been tried on a phone by us.** What this page says about playback comes from Samsung's documentation and from other people's reports.

## What a phone plays

| File | When |
| :--- | :--- |
| `bootsamsung.qmg` | Once, after switching on |
| `bootsamsungloop.qmg` | Repeated until Android has started |
| `shutdown.qmg` | When the phone is switched off |

- Most phones keep the files in `/system/media`, some in `/product/media` or `/vendor/media`. Older ones have the last file in the subfolder `video/shutdown`.
- Phones of some carriers show another animation instead, from the folder of the carrier. It has been reported in `/product/omc/<carrier>/res/media` ([Note 10](https://xdaforums.com/t/finally-found-the-note-10-boot-animation-file.4219593/), [S20 FE](https://xdaforums.com/t/remove-carrier-branding-boot-animation-g781b.4222577/)) and `/prism/media/carriers/single/<carrier>/media` ([A71](https://xdaforums.com/t/custom-boot-animations-for-rooted-a71-on-android-10.4225367/)). The property `persist.sys.omc_respath` names the folder above `media`, and `persist.sys.omc_path` one beside it.
- The speed does not come from the file. Samsung [documents](https://docs.samsungknox.com/admin/knox-manage/kbas/kba-360051042874/) 12 frames per second. The properties `boot.fps` and `shutdown.fps` change it, and some firmware sets them.

## Samsung's guidelines

Samsung makes QMG files for companies that use Knox. What it accepts is in the documentation of the [Knox SDK](https://docs.samsungknox.com/dev/knox-sdk/features/system-integrators/customization/prokiosk/custom-boot-and-shutdown-animations/), of [Knox Configure](https://docs.samsungknox.com/admin/knox-configure/how-to-guides/library/manage-animations/), and of its [Chinese edition](https://docs.samsungknox.com/admin/knox-configure/kbas/kba-430-kc-china-how-to-create-a-device-animation-request/). We know of no other public rules.

| Guideline | In BootAnimix |
| :--- | :--- |
| The size of the screen | The export shows the size, and the installer warns if the screen has another one |
| 12 frames per second | Used unless you choose another speed |
| 2 to 99 frames for the intro and the loop, up to 30 for switching off | Never fewer than 2. More are allowed, but the export points them out. Samsung's own phones play 62 when they are switched off, and modules that people use have up to 256 |
| PNG files of up to 2 MB, and 30 MB for one animation | Only concerns pictures that are sent to Samsung |
| "Powered by Android" at the start | Samsung asks companies for it. BootAnimix neither adds nor checks it |

## File structure

A file is a chain of records, one per frame. All numbers are little-endian. Each record starts with a header of 32 bytes:

| Offset | Size | Meaning |
| ---: | ---: | :--- |
| 0 | 2 | The letters `QM` |
| 2 | 1 | Version, 11 or 15. Samsung Theme Designer writes 11, recent firmware contains 15 |
| 3 | 1 | Pixel type. 0 is RGB565, the only one we read |
| 4 | 1 | `0x80` marks an animation. The low bits mean lossy compression, which we do not read |
| 5 | 1 | `0x10` if the first frame of version 15 brings its own difference table |
| 6 | 2 | Width |
| 8 | 2 | Height |
| 10 | 1 | 0 |
| 11 | 1 | `0x20` in version 15, 0 in version 11 |
| 12 | 4 | Size of the record in bytes, header included. For the first record of version 15, in units of 4 bytes |
| 16 | 2 | Number of frames |
| 18 | 2 | Number of this frame, starting at 1 |
| 20 | 2 | Milliseconds per frame. Phones do not use it, and real files hold anything from 0 to 50 |
| 22 | 2 | 1 in the loop files of Theme Designer |
| 24 | 4 | Offset of the second stream |
| 28 | 4 | Offset of the third stream, 0 in later frames |

The streams follow the header. Bits are read from the highest to the lowest in each byte, and every stream is filled up with zeros to a multiple of 4 bytes. Pixels are stored row by row.

### Difference tables

Most pixels are stored as the difference from a pixel nearby, which is added to the 16-bit value as a whole and wraps around. A table of 254 common differences, numbered from 2, keeps this short. An entry is written as a class `n` from 0 to 6 in 3 bits, followed by `n + 1` more bits:

```text
entry = table[(2 << n) + bits]
```

Class 7 means that the difference is not in the table. The pixel then follows as a plain 16-bit number.

Versions 11 and 15 have different tables. With flag `0x10`, the third stream of a first frame starts with another one: 512 bytes of signs, then 512 numbers of 16 bits. Entry `i` is number `i − 1`, and negative if its sign byte is 0.

### First frame

It has three streams: **A** with bits, **B** with 3-bit classes, and **C** with 16-bit numbers. The picture is divided into blocks of 4×4 pixels, which may stick out at the right and bottom.

Each block starts with 2 bits in A:

| Bits | Every pixel is close to |
| ---: | :--- |
| 0 | the one on its left |
| 1 | the one above |
| 2 | the one above and to the left |
| 3 | nothing else: each row repeats the pixel left of the block |

For 0 to 2, a number in C has one bit per pixel, starting with the lowest. A set bit means that the pixel is equal to its neighbour. For every other pixel, B has the class, and A the bits of the entry or C the plain number. Neighbours outside of the picture count as 0, and only pixels inside of it are stored.

### Later frames

They have two streams: **S** with bits, and **L** with plain 16-bit numbers. The picture is divided into blocks of 16×16 pixels.

| Bits in S | Meaning |
| :--- | :--- |
| `11` | The block has not changed |
| `0` | 16 sub-blocks of 4×4 pixels follow, each with a 2-bit code from 0 to 3 |
| `101` | 16 sub-blocks follow, each with a 3-bit code |
| `100` | The block has moved: 8 bits with `dx + 127` and 7 bits with `dy + 63` follow, then `1` to copy it as a whole, or `0` for 16 sub-blocks with 3-bit codes |

| Code | Sub-block |
| ---: | :--- |
| 0, 1, 2 | Differences from the pixel to the left, above, or above and to the left |
| 3 | Each row repeats the pixel left of the sub-block |
| 4 | Differences from the same place in the previous frame |
| 5 | Same as in the previous frame |
| 6 | Differences from the place in the previous frame that the vector points to |
| 7 | Copy of that place |

Where pixels have differences, each starts with one bit: `1` for equal, or `0` followed by a class and an entry as above.

Blocks at the right and bottom edges that are not complete work differently. They start with one bit, `1` for unchanged or `0`. After a `0`, each complete 4×4 block inside the picture has a 2-bit code, and all other pixels are plain numbers.

### Limits

According to [openQMG](https://github.com/minhmc2007/openQMG/blob/main/docs/encoding.md), Samsung's decoder refuses a frame that takes more space than its bare pixels, which are width × height × 2 bytes. When we measured it, clean gradients needed 3 to 25% of that and visible film grain up to 80%. Only strong, colourful noise needed more. The export stops at such a frame and names it.

The sides need not be multiples of 16, even though some tools ask for it. Version 11 files in modules that people use measure 480×854 or 382×854, for example.

## What BootAnimix writes

- Version 11, because that is in the modules that people report to work on current phones. Nothing is lost beyond RGB565. Moved blocks are not used.
- Edge blocks are always written in full. Other projects describe the shortcut for unchanged ones differently, and none of the 83,000 edge blocks that we looked at uses it.
- Every record is decoded and compared with the original pixels before it is written, and the finished file is read again from start to end.

RGB565 has 32 levels of red and blue and 64 of green. Unless told otherwise, the export hides the steps in soft gradients with a fixed 4×4 pattern. The pattern never moves, so areas that stand still cost nothing.

## Not supported

Still pictures, transparency, lossy compression, other pixel types, and other versions are refused with a message. They occur in themes, not in the boot animations we have seen.
