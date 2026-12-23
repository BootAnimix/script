//! Turns pictures into the records of a QMG file.
//!
//! Phones read these files early in the boot, with a decoder that is known to
//! trust its input. The writer therefore keeps to the parts of the format that
//! Samsung's own files use and that every known reader agrees on:
//!
//! * Pixels are stored exactly, so a record only depends on the picture and the
//!   one before it, never on rounding that adds up.
//! * Nothing refers to a pixel outside of the picture.
//! * Blocks at the right and bottom edge are always written out in full.

use super::decode::{FILL_FROM_LEFT, NEIGHBOURS, RAW_CLASS};
use super::tables::{FIRST_INDEX, VERSION_11};
use super::{BLOCK, HEADER_LEN, SUB_BLOCK};
use std::sync::OnceLock;

/// The streams of a finished record, with the offsets that its header needs.
#[derive(Debug)]
pub(super) struct Streams {
    pub bytes: Vec<u8>,
    pub second_stream: usize,
    pub third_stream: usize,
}

/// Writes bits, most significant first.
#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    cache: u64,
    cached: u32,
}

impl BitWriter {
    /// Append the lowest `count` bits of `value` (1 to 16).
    #[inline]
    fn put(&mut self, value: u32, count: u32) {
        self.cache = (self.cache << count) | value as u64;
        self.cached += count;
        while self.cached >= 8 {
            self.cached -= 8;
            self.bytes.push((self.cache >> self.cached) as u8);
        }
    }

    /// Fill up to a multiple of four bytes, which is how the streams are aligned.
    fn finish(mut self) -> Vec<u8> {
        if self.cached > 0 {
            self.put(0, 8 - self.cached);
        }
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        self.bytes
    }
}

/// Writes 16-bit numbers.
#[derive(Default)]
struct WordWriter(Vec<u8>);

impl WordWriter {
    #[inline]
    fn put(&mut self, value: u16) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn finish(mut self) -> Vec<u8> {
        self.0.resize(self.0.len().next_multiple_of(4), 0);
        self.0
    }
}

/// Table index for every difference between two pixels, 0 where there is none.
fn index_by_difference() -> &'static [u8] {
    static INDEX: OnceLock<Vec<u8>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut index = vec![0; 1 << 16];
        // Backwards, so that the shortest code wins if a value is listed twice.
        for (i, difference) in VERSION_11.iter().enumerate().rev() {
            index[*difference as u16 as usize] = (i + FIRST_INDEX) as u8;
        }
        index
    })
}

/// How one pixel is written, given what it is predicted from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    AsPredicted,
    /// The prediction plus an entry of the table.
    Near(u8),
    Raw,
}

impl Step {
    /// Class and value of a table index: `index = (2 << class) + value`, where
    /// the value has `class + 1` bits.
    fn split(index: u8) -> (u32, u32) {
        let class = index.ilog2() - 1;
        (class, index as u32 - (2 << class))
    }

    /// Bits this takes in a later frame. A first frame needs one less for each.
    fn cost(self) -> u32 {
        match self {
            Step::AsPredicted => 1,
            Step::Near(index) => 1 + 3 + Self::split(index).0 + 1,
            Step::Raw => 1 + 3 + 16,
        }
    }
}

/// What the pixels of a sub-block are predicted from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    /// Mode 0, 1 or 2: a neighbouring pixel.
    Neighbour(u32),
    /// The same pixel of the previous picture.
    Previous,
}

struct Picture<'a> {
    pixels: &'a [u16],
    /// Empty for a first frame.
    previous: &'a [u16],
    width: usize,
    height: usize,
    index: &'static [u8],
}

impl Picture<'_> {
    #[inline]
    fn step(&self, x: usize, y: usize, source: Source) -> Step {
        let at = y * self.width + x;
        let predicted = match source {
            Source::Previous => self.previous[at],
            Source::Neighbour(mode) => {
                let (dx, dy) = NEIGHBOURS[mode as usize];
                if x < dx || y < dy {
                    return Step::Raw; // Never refer to a pixel outside.
                }
                self.pixels[at - dy * self.width - dx]
            }
        };
        let difference = self.pixels[at].wrapping_sub(predicted);
        if difference == 0 {
            return Step::AsPredicted;
        }
        match self.index[difference as usize] {
            0 => Step::Raw,
            index => Step::Near(index),
        }
    }

    fn cost(&self, area: Area, source: Source) -> u32 {
        area.pixels()
            .map(|(x, y)| self.step(x, y, source).cost())
            .sum()
    }

    /// The neighbour that describes a sub-block best, with its cost in bits.
    fn best_neighbour(&self, area: Area) -> (u32, u32) {
        (0..NEIGHBOURS.len() as u32)
            .map(|mode| (mode, self.cost(area, Source::Neighbour(mode))))
            .min_by_key(|(_, cost)| *cost)
            .expect("there are three modes")
    }

    /// Whether every row only repeats the pixel left of the sub-block.
    fn repeats_left(&self, area: Area) -> bool {
        area.x > 0
            && (area.y..area.y + area.rows).all(|y| {
                let start = y * self.width + area.x;
                let left = self.pixels[start - 1];
                self.pixels[start..start + area.columns]
                    .iter()
                    .all(|pixel| *pixel == left)
            })
    }

    fn is_unchanged(&self, area: Area) -> bool {
        (area.y..area.y + area.rows).all(|y| {
            let row = y * self.width + area.x..y * self.width + area.x + area.columns;
            self.pixels[row.clone()] == self.previous[row]
        })
    }
}

/// A rectangle of the picture.
#[derive(Clone, Copy)]
struct Area {
    x: usize,
    y: usize,
    columns: usize,
    rows: usize,
}

impl Area {
    fn square(x: usize, y: usize, size: usize) -> Self {
        Self {
            x,
            y,
            columns: size,
            rows: size,
        }
    }

    fn pixels(self) -> impl Iterator<Item = (usize, usize)> {
        (self.y..self.y + self.rows)
            .flat_map(move |y| (self.x..self.x + self.columns).map(move |x| (x, y)))
    }
}

/// Write a complete picture.
pub(super) fn first_frame(pixels: &[u16], (width, height): (usize, usize)) -> Streams {
    let picture = Picture {
        pixels,
        previous: &[],
        width,
        height,
        index: index_by_difference(),
    };
    let mut bits = BitWriter::default();
    let mut classes = BitWriter::default();
    let mut words = WordWriter::default();
    for y in (0..height).step_by(SUB_BLOCK) {
        for x in (0..width).step_by(SUB_BLOCK) {
            let area = Area {
                x,
                y,
                columns: SUB_BLOCK.min(width - x),
                rows: SUB_BLOCK.min(height - y),
            };
            if picture.repeats_left(area) {
                bits.put(FILL_FROM_LEFT, 2);
                continue;
            }
            let (mode, _) = picture.best_neighbour(area);
            let source = Source::Neighbour(mode);
            bits.put(mode, 2);
            let mask = area
                .pixels()
                .enumerate()
                .filter(|(_, (px, py))| picture.step(*px, *py, source) == Step::AsPredicted)
                .fold(0u16, |mask, (i, _)| mask | (1 << i));
            words.put(mask);
            for (px, py) in area.pixels() {
                match picture.step(px, py, source) {
                    Step::AsPredicted => {}
                    Step::Near(index) => {
                        let (class, value) = Step::split(index);
                        classes.put(class, 3);
                        bits.put(value, class + 1);
                    }
                    Step::Raw => {
                        classes.put(RAW_CLASS, 3);
                        words.put(pixels[py * width + px]);
                    }
                }
            }
        }
    }

    let mut bytes = bits.finish();
    let second_stream = HEADER_LEN + bytes.len();
    bytes.extend(classes.finish());
    let third_stream = HEADER_LEN + bytes.len();
    bytes.extend(words.finish());
    Streams {
        bytes,
        second_stream,
        third_stream,
    }
}

/// Write what changed between two pictures of the same size.
pub(super) fn later_frame(
    previous: &[u16],
    pixels: &[u16],
    (width, height): (usize, usize),
) -> Streams {
    let mut writer = LaterFrame {
        picture: Picture {
            pixels,
            previous,
            width,
            height,
            index: index_by_difference(),
        },
        bits: BitWriter::default(),
        words: WordWriter::default(),
    };
    for y in (0..height).step_by(BLOCK) {
        for x in (0..width).step_by(BLOCK) {
            if x + BLOCK <= width && y + BLOCK <= height {
                writer.block(x, y);
            } else {
                writer.edge_block(x, y);
            }
        }
    }

    let mut bytes = writer.bits.finish();
    let second_stream = HEADER_LEN + bytes.len();
    bytes.extend(writer.words.finish());
    Streams {
        bytes,
        second_stream,
        third_stream: 0,
    }
}

/// The ways to write a sub-block of a changed block.
#[derive(Clone, Copy)]
enum SubBlock {
    Unchanged,
    RepeatsLeft,
    Coded(Source),
}

struct LaterFrame<'a> {
    picture: Picture<'a>,
    bits: BitWriter,
    words: WordWriter,
}

impl LaterFrame<'_> {
    fn block(&mut self, x: usize, y: usize) {
        if self.picture.is_unchanged(Area::square(x, y, BLOCK)) {
            self.bits.put(0b11, 2);
            return;
        }

        // Describe the block with or without the previous picture, whichever is
        // shorter. Modes take one bit less without it.
        let mut alone = [SubBlock::Unchanged; 16];
        let mut compared = [SubBlock::Unchanged; 16];
        let (mut alone_cost, mut compared_cost) = (1, 3);
        for (i, (sub_x, sub_y)) in sub_blocks(x, y).enumerate() {
            let area = Area::square(sub_x, sub_y, SUB_BLOCK);
            let (without, cost) = self.without_previous(area);
            alone[i] = without;
            alone_cost += 2 + cost;
            let from_previous = if self.picture.is_unchanged(area) {
                (SubBlock::Unchanged, 0)
            } else {
                (
                    SubBlock::Coded(Source::Previous),
                    self.picture.cost(area, Source::Previous),
                )
            };
            let (with, cost) = if from_previous.1 <= cost {
                from_previous
            } else {
                (without, cost)
            };
            compared[i] = with;
            compared_cost += 3 + cost;
        }

        if alone_cost < compared_cost {
            self.bits.put(0, 1);
            for (sub_block, (sub_x, sub_y)) in alone.into_iter().zip(sub_blocks(x, y)) {
                self.sub_block(sub_block, sub_x, sub_y, 2);
            }
        } else {
            self.bits.put(0b101, 3);
            for (sub_block, (sub_x, sub_y)) in compared.into_iter().zip(sub_blocks(x, y)) {
                self.sub_block(sub_block, sub_x, sub_y, 3);
            }
        }
    }

    /// A block that does not fit into the picture. The format could mark it as
    /// unchanged, but readers disagree on how, and Samsung never does.
    fn edge_block(&mut self, x: usize, y: usize) {
        let (width, height) = (self.picture.width, self.picture.height);
        self.bits.put(0, 1);
        for y in (y..height.min(y + BLOCK)).step_by(SUB_BLOCK) {
            for x in (x..width.min(x + BLOCK)).step_by(SUB_BLOCK) {
                if x + SUB_BLOCK <= width && y + SUB_BLOCK <= height {
                    let area = Area::square(x, y, SUB_BLOCK);
                    let (sub_block, _) = self.without_previous(area);
                    self.sub_block(sub_block, x, y, 2);
                    continue;
                }
                for py in y..height.min(y + SUB_BLOCK) {
                    for px in x..width.min(x + SUB_BLOCK) {
                        self.words.put(self.picture.pixels[py * width + px]);
                    }
                }
            }
        }
    }

    /// The shortest description that does not need the previous picture.
    fn without_previous(&self, area: Area) -> (SubBlock, u32) {
        if self.picture.repeats_left(area) {
            return (SubBlock::RepeatsLeft, 0);
        }
        let (mode, cost) = self.picture.best_neighbour(area);
        (SubBlock::Coded(Source::Neighbour(mode)), cost)
    }

    fn sub_block(&mut self, sub_block: SubBlock, x: usize, y: usize, mode_bits: u32) {
        let source = match sub_block {
            SubBlock::Unchanged => {
                self.bits.put(5, mode_bits);
                return;
            }
            SubBlock::RepeatsLeft => {
                self.bits.put(FILL_FROM_LEFT, mode_bits);
                return;
            }
            SubBlock::Coded(source) => source,
        };
        self.bits.put(
            match source {
                Source::Neighbour(mode) => mode,
                Source::Previous => 4,
            },
            mode_bits,
        );
        for (px, py) in Area::square(x, y, SUB_BLOCK).pixels() {
            match self.picture.step(px, py, source) {
                Step::AsPredicted => self.bits.put(1, 1),
                Step::Near(index) => {
                    let (class, value) = Step::split(index);
                    self.bits.put(class, 1 + 3);
                    self.bits.put(value, class + 1);
                }
                Step::Raw => {
                    self.bits.put(RAW_CLASS, 1 + 3);
                    let pixel = self.picture.pixels[py * self.picture.width + px];
                    self.words.put(pixel);
                }
            }
        }
    }
}

/// Corners of the sub-blocks of a complete block, row by row.
fn sub_blocks(x: usize, y: usize) -> impl Iterator<Item = (usize, usize)> {
    (0..BLOCK).step_by(SUB_BLOCK).flat_map(move |dy| {
        (0..BLOCK)
            .step_by(SUB_BLOCK)
            .map(move |dx| (x + dx, y + dy))
    })
}
