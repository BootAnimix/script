//! Samsung's QMG animations, such as `bootsamsung.qmg`.
//!
//! A file is a chain of records, one per frame, each with its own header. The
//! first record holds a complete picture. Every other one describes what changed
//! since the frame before it. Pixels are RGB565.
//!
//! This module only knows the file format, which `docs/qmg-format.md` describes.
//! Which parts of an animation go into which file is decided in
//! [`crate::samsung`].

mod decode;
mod encode;
mod tables;

use crate::error::CoreError;
use crate::util::parallel_map;
use crate::validator::MAX_DIMENSION;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;

/// Written by Samsung Theme Designer, and by us. Modules with such files are
/// reported to work on phones up to the Galaxy S26.
const VERSION_11: u8 = 11;
/// Found in the firmware of current phones.
const VERSION_15: u8 = 15;

const HEADER_LEN: usize = 32;
/// Side of the blocks that later frames are divided into.
const BLOCK: usize = 16;
/// Side of the blocks that pixels are coded in.
const SUB_BLOCK: usize = 4;

/// Largest width and height that can be exported. No phone screen is larger.
pub const MAX_QMG_SIDE: u32 = 4096;
/// Frames are numbered with 16 bits.
const MAX_FRAMES: usize = u16::MAX as usize;
/// Frames that are rendered and encoded at the same time.
const BATCH: usize = 16;

/// Whether a file or archive entry is an animation, going by its name. Hidden
/// ones are left behind by macOS and hold no animation.
pub fn is_qmg_file_name(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    !name.starts_with('.') && name.to_ascii_lowercase().ends_with(".qmg")
}

/// Largest record that a phone accepts. Its decoder gives up on a frame that
/// takes more space than its bare pixels, which only happens with strong noise.
pub(crate) fn frame_limit_bytes(width: u32, height: u32) -> u64 {
    u64::from(width) * u64::from(height) * 2
}

/// What a QMG file says about itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QmgInfo {
    pub version: u8,
    pub width: u32,
    pub height: u32,
    pub frame_count: usize,
    /// Time per frame that the file asks for. Phones go by their own setting.
    pub frame_delay_ms: u32,
}

/// Result of reading a QMG file from start to end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QmgInspection {
    pub path: String,
    pub file_size_bytes: u64,
    #[serde(flatten)]
    pub info: QmgInfo,
    pub largest_frame_bytes: u64,
}

/// The header in front of every frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Header {
    version: u8,
    custom_table: bool,
    width: usize,
    height: usize,
    /// Size of the record, header included.
    size: usize,
    frame_count: u16,
    /// Counts from 1.
    frame_number: u16,
    frame_delay_ms: u16,
    /// Set by Samsung Theme Designer for the file that plays until boot is done.
    repeats: bool,
    /// Where the second and third stream start. Later frames have only two.
    second_stream: usize,
    third_stream: usize,
}

/// Flag that marks an animation, as opposed to a single picture.
const ANIMATION: u8 = 0x80;
/// Flag of a first frame that brings its own table of differences.
const CUSTOM_TABLE: u8 = 0x10;
/// Flag that says there is no transparency. Set in version 15.
const OPAQUE: u8 = 0x20;

impl Header {
    fn parse(bytes: &[u8; HEADER_LEN]) -> Result<Self, CoreError> {
        let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        let u32_at = |at: usize| u32::from(u16_at(at)) | (u32::from(u16_at(at + 2)) << 16);

        if &bytes[..2] != b"QM" {
            return Err(CoreError::Qmg(
                "This is not a Samsung animation. A QMG file starts with the letters 'QM'."
                    .to_string(),
            ));
        }
        let version = bytes[2];
        if ![VERSION_11, VERSION_15].contains(&version) {
            return Err(CoreError::Qmg(format!(
                "This file uses version {version} of the QMG format. Only versions 11 and 15 can be read."
            )));
        }
        let custom_table = bytes[5] == CUSTOM_TABLE;
        let known_kind = bytes[3] == 0
            && bytes[4] == ANIMATION
            && (bytes[5] == 0 || custom_table)
            && bytes[10] == 0
            && bytes[11] & !OPAQUE == 0;
        if !known_kind {
            return Err(CoreError::Qmg(
                "This QMG file stores its pictures in a way that cannot be read yet. \
                 It may be a still picture, or have transparency or lossy compression."
                    .to_string(),
            ));
        }

        let frame_number = u16_at(18);
        let size = u32_at(12) as usize;
        Ok(Self {
            version,
            custom_table,
            width: u16_at(6).into(),
            height: u16_at(8).into(),
            // Version 15 counts the first frame in units of four bytes.
            size: if version > VERSION_11 && frame_number <= 1 {
                size.saturating_mul(4)
            } else {
                size
            },
            frame_count: u16_at(16),
            frame_number,
            frame_delay_ms: u16_at(20),
            repeats: bytes[22] != 0,
            second_stream: u32_at(24) as usize,
            third_stream: u32_at(28) as usize,
        })
    }

    /// Header of a version 11 record.
    fn to_bytes(self) -> [u8; HEADER_LEN] {
        debug_assert_eq!(self.version, VERSION_11);
        let mut bytes = [0; HEADER_LEN];
        bytes[..5].copy_from_slice(&[b'Q', b'M', self.version, 0, ANIMATION]);
        bytes[6..8].copy_from_slice(&(self.width as u16).to_le_bytes());
        bytes[8..10].copy_from_slice(&(self.height as u16).to_le_bytes());
        bytes[12..16].copy_from_slice(&(self.size as u32).to_le_bytes());
        bytes[16..18].copy_from_slice(&self.frame_count.to_le_bytes());
        bytes[18..20].copy_from_slice(&self.frame_number.to_le_bytes());
        bytes[20..22].copy_from_slice(&self.frame_delay_ms.to_le_bytes());
        bytes[22] = self.repeats.into();
        bytes[24..28].copy_from_slice(&(self.second_stream as u32).to_le_bytes());
        bytes[28..32].copy_from_slice(&(self.third_stream as u32).to_le_bytes());
        bytes
    }

    /// Fewest bytes that a record can have: at least a bit for every block.
    fn smallest_size(&self) -> usize {
        let side = if self.frame_number <= 1 {
            SUB_BLOCK
        } else {
            BLOCK
        };
        let blocks = self.width.div_ceil(side) * self.height.div_ceil(side);
        HEADER_LEN + blocks / 8
    }

    /// Rebuild the picture that a record describes. `None` if it is damaged.
    fn decode(
        &self,
        record: &[u8],
        previous: &[u16],
        pixels: &mut [u16],
    ) -> Option<decode::Leftover> {
        if self.frame_number <= 1 {
            decode::first_frame(self, record, pixels)
        } else {
            decode::later_frame(self, record, previous, pixels)
        }
    }
}

/// Reads a QMG file frame by frame.
pub struct QmgReader<R> {
    source: R,
    info: QmgInfo,
    /// Header that was read ahead of its record.
    next: Header,
    record: Vec<u8>,
    pixels: Vec<u16>,
    previous: Vec<u16>,
    frames_read: usize,
    largest_frame_bytes: usize,
}

impl<R: Read> QmgReader<R> {
    pub fn new(mut source: R) -> Result<Self, CoreError> {
        let next = read_header(&mut source)?.ok_or_else(|| {
            CoreError::Qmg("This is not a Samsung animation. The file is too short.".to_string())
        })?;
        let sides = 1..=MAX_DIMENSION as usize;
        if next.frame_count == 0 || !sides.contains(&next.width) || !sides.contains(&next.height) {
            return Err(CoreError::Qmg(
                "This QMG file is damaged: it has no frames or no size.".to_string(),
            ));
        }
        Ok(Self {
            source,
            info: QmgInfo {
                version: next.version,
                width: next.width as u32,
                height: next.height as u32,
                frame_count: next.frame_count.into(),
                frame_delay_ms: next.frame_delay_ms.into(),
            },
            next,
            record: Vec::new(),
            pixels: Vec::new(),
            previous: Vec::new(),
            frames_read: 0,
            largest_frame_bytes: 0,
        })
    }

    pub fn info(&self) -> &QmgInfo {
        &self.info
    }

    /// Size of the largest frame so far, as stored in the file.
    pub fn largest_frame_bytes(&self) -> usize {
        self.largest_frame_bytes
    }

    /// Decode the next frame into RGB565 pixels, row by row. `None` at the end.
    pub fn next_frame(&mut self) -> Result<Option<&[u16]>, CoreError> {
        if self.frames_read == self.info.frame_count {
            return Ok(None);
        }
        let number = self.frames_read + 1;
        let damaged = || {
            CoreError::Qmg(format!(
                "This QMG file is damaged or cut off at frame {number} of {}.",
                self.info.frame_count
            ))
        };
        if self.frames_read > 0 {
            self.next = read_header(&mut self.source)?.ok_or_else(damaged)?;
        }
        let header = self.next;
        let belongs_here = usize::from(header.frame_number) == number
            && header.version == self.info.version
            && header.width == self.info.width as usize
            && header.height == self.info.height as usize;
        if !belongs_here || header.size < header.smallest_size() {
            return Err(damaged());
        }

        // Headers can lie about the size, so memory grows with the real data.
        self.record.clear();
        self.record.extend_from_slice(&[0; HEADER_LEN]);
        self.source
            .by_ref()
            .take((header.size - HEADER_LEN) as u64)
            .read_to_end(&mut self.record)?;
        if self.record.len() != header.size {
            return Err(damaged());
        }

        std::mem::swap(&mut self.pixels, &mut self.previous);
        self.pixels.resize(header.width * header.height, 0);
        header
            .decode(&self.record, &self.previous, &mut self.pixels)
            .ok_or_else(damaged)?;
        self.frames_read = number;
        self.largest_frame_bytes = self.largest_frame_bytes.max(header.size);
        Ok(Some(&self.pixels))
    }
}

/// Read a header, or `None` if the file ends before it is complete.
fn read_header(source: &mut impl Read) -> Result<Option<Header>, CoreError> {
    let mut bytes = Vec::with_capacity(HEADER_LEN);
    source.take(HEADER_LEN as u64).read_to_end(&mut bytes)?;
    match bytes.first_chunk::<HEADER_LEN>() {
        Some(bytes) => Header::parse(bytes).map(Some),
        None => Ok(None),
    }
}

/// Open a QMG file from disk.
pub fn open_qmg(path: &Path) -> Result<QmgReader<impl Read>, CoreError> {
    QmgReader::new(std::io::BufReader::new(std::fs::File::open(path)?))
}

/// Read a QMG file from start to end and report what is in it.
pub fn inspect_qmg_file(path: &Path) -> Result<QmgInspection, CoreError> {
    let mut reader = open_qmg(path)?;
    while reader.next_frame()?.is_some() {}
    Ok(QmgInspection {
        path: path.display().to_string(),
        file_size_bytes: std::fs::metadata(path)?.len(),
        info: reader.info.clone(),
        largest_frame_bytes: reader.largest_frame_bytes as u64,
    })
}

/// What a new file looks like, apart from its pictures.
#[derive(Debug, Clone, Copy)]
pub(crate) struct QmgFormat {
    pub width: u32,
    pub height: u32,
    pub frame_delay_ms: u16,
    pub repeats: bool,
}

/// What was written into a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct QmgFileSize {
    pub frame_count: usize,
    pub bytes: u64,
    /// Which frame is the largest, counted from 0.
    pub largest_frame: usize,
    pub largest_frame_bytes: u64,
}

/// Write an animation. `order` names the picture that each frame shows, and
/// `render` produces the RGB565 pixels of a picture, row by row.
///
/// Every record is decoded again and compared before it is written.
pub(crate) fn write_qmg<F>(
    out: &mut impl Write,
    format: QmgFormat,
    order: &[usize],
    render: F,
) -> Result<QmgFileSize, CoreError>
where
    F: Fn(usize) -> Result<Vec<u16>, CoreError> + Sync,
{
    let sides = 1..=MAX_QMG_SIDE;
    if !sides.contains(&format.width) || !sides.contains(&format.height) {
        return Err(CoreError::Qmg(format!(
            "Samsung animations can be up to {MAX_QMG_SIDE} pixels wide and high. This one is {}x{}. Choose the size of the phone's screen.",
            format.width, format.height
        )));
    }
    if order.is_empty() || order.len() > MAX_FRAMES {
        return Err(CoreError::Qmg(format!(
            "A Samsung animation can have 1 to {MAX_FRAMES} frames. This one would have {}. Shorten the animation or play fewer frames per second.",
            order.len()
        )));
    }

    let mut written = QmgFileSize {
        frame_count: order.len(),
        bytes: 0,
        largest_frame: 0,
        largest_frame_bytes: 0,
    };
    // Pictures by name, kept from one batch to the next only if still needed.
    let mut pictures: HashMap<usize, Vec<u16>> = HashMap::new();
    for (n, batch) in order.chunks(BATCH).enumerate() {
        let start = n * BATCH;
        let before = start.checked_sub(1).map(|i| order[i]);
        pictures.retain(|name, _| before == Some(*name) || batch.contains(name));
        let mut missing: Vec<usize> = batch
            .iter()
            .copied()
            .filter(|name| !pictures.contains_key(name))
            .collect();
        missing.sort_unstable();
        missing.dedup();
        for (name, pixels) in missing
            .iter()
            .zip(parallel_map(&missing, |_, name| render(*name)))
        {
            pictures.insert(*name, pixels?);
        }

        let records = parallel_map(batch, |i, name| {
            let previous = (start + i).checked_sub(1).map(|i| &pictures[&order[i]]);
            encode_record(
                format,
                (start + i + 1, order.len()),
                previous.map(Vec::as_slice),
                &pictures[name],
            )
        });
        for (i, record) in records.into_iter().enumerate() {
            let record = record?;
            out.write_all(&record)?;
            let size = record.len() as u64;
            written.bytes += size;
            if size > written.largest_frame_bytes {
                written.largest_frame = start + i;
                written.largest_frame_bytes = size;
            }
        }
    }
    Ok(written)
}

/// Encode one frame, and prove that it decodes to the same picture again.
fn encode_record(
    format: QmgFormat,
    (number, count): (usize, usize),
    previous: Option<&[u16]>,
    pixels: &[u16],
) -> Result<Vec<u8>, CoreError> {
    let size = (format.width as usize, format.height as usize);
    if pixels.len() != size.0 * size.1 {
        return Err(CoreError::Qmg(format!(
            "Frame {number} does not have the size of the animation."
        )));
    }
    let streams = match previous {
        None => encode::first_frame(pixels, size),
        Some(previous) => encode::later_frame(previous, pixels, size),
    };
    let header = Header {
        version: VERSION_11,
        custom_table: false,
        width: size.0,
        height: size.1,
        size: HEADER_LEN + streams.bytes.len(),
        frame_count: count as u16,
        frame_number: number as u16,
        frame_delay_ms: format.frame_delay_ms,
        repeats: format.repeats,
        second_stream: streams.second_stream,
        third_stream: streams.third_stream,
    };
    let mut record = header.to_bytes().to_vec();
    record.extend(streams.bytes);

    let mut decoded = vec![0; pixels.len()];
    let leftover = header.decode(&record, previous.unwrap_or_default(), &mut decoded);
    if !leftover.is_some_and(decode::Leftover::is_padding) || decoded != pixels {
        return Err(CoreError::Qmg(format!(
            "Frame {number} could not be stored correctly. Nothing was written. Please report this as a bug."
        )));
    }
    Ok(record)
}

/// Highest red, green and blue level of an RGB565 pixel.
const LEVELS: [u16; 3] = [31, 63, 31];

/// Brightness, from 0 to 255, that a screen shows for a level.
fn brightness(level: u16, highest: u16) -> u16 {
    (level * 255 + highest / 2) / highest
}

/// Colour that a screen shows for an RGB565 pixel.
pub(crate) fn from_rgb565(pixel: u16) -> [u8; 3] {
    let levels = [pixel >> 11, (pixel >> 5) & 63, pixel & 31];
    std::array::from_fn(|c| brightness(levels[c], LEVELS[c]) as u8)
}

/// Nearest RGB565 pixel.
pub(crate) fn to_rgb565(colour: [u8; 3]) -> u16 {
    pack(colour, |value, highest| (value * highest + 127) / 255)
}

/// RGB565 pixel for a place in the picture. Colours that RGB565 does not have
/// are mixed from the two next to them. That hides the steps in soft gradients.
/// The pattern never moves, so areas that stand still cost nothing.
pub(crate) fn to_rgb565_dithered(colour: [u8; 3], x: u32, y: u32) -> u16 {
    const PATTERN: [[u16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let threshold = PATTERN[(y % 4) as usize][(x % 4) as usize] * 2 + 1;
    pack(colour, |value, highest| {
        let mut level = value * highest / 255;
        // Brightness is rounded, so the next level may already fit exactly.
        if level < highest && brightness(level + 1, highest) <= value {
            level += 1;
        }
        if level == highest {
            return level;
        }
        let (below, above) = (brightness(level, highest), brightness(level + 1, highest));
        level + u16::from((value - below) * 32 > threshold * (above - below))
    })
}

fn pack(colour: [u8; 3], level: impl Fn(u16, u16) -> u16) -> u16 {
    let [r, g, b] = std::array::from_fn(|c| level(colour[c].into(), LEVELS[c]));
    (r << 11) | (g << 5) | b
}

#[cfg(test)]
mod tests;
