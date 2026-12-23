//! Turns the records of a QMG file back into pictures.
//!
//! Files can come from anywhere, so nothing in here trusts them: every read is
//! checked, and a function returns `None` as soon as a record does not add up.

use super::tables::{ENTRY_COUNT, FIRST_INDEX, VERSION_11, VERSION_15};
use super::{Header, BLOCK, HEADER_LEN, SUB_BLOCK};

/// Class that says "the pixel follows as a plain 16-bit number".
pub(super) const RAW_CLASS: u32 = 7;
/// Sub-block mode that repeats the pixel left of the block along each row.
pub(super) const FILL_FROM_LEFT: u32 = 3;

/// Where modes 0, 1 and 2 predict a pixel from: left, above, and above left.
pub(super) const NEIGHBOURS: [(usize, usize); 3] = [(1, 0), (0, 1), (1, 1)];

/// A custom table is stored as this many signs followed by as many numbers.
const CUSTOM_TABLE_LEN: usize = 512;

/// What was left in a record after the picture was complete. A record that was
/// understood correctly ends with less than four bytes of padding per stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Leftover {
    pub bits: usize,
    pub class_bits: usize,
    pub words: usize,
}

impl Leftover {
    pub fn is_padding(self) -> bool {
        self.bits < 32 && self.class_bits < 32 && self.words < 2
    }
}

/// Reads a stream of bits, most significant first.
struct Bits<'a> {
    bytes: &'a [u8],
    next: usize,
    cache: u64,
    cached: u32,
}

impl<'a> Bits<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            next: 0,
            cache: 0,
            cached: 0,
        }
    }

    /// Read `count` bits (1 to 16).
    #[inline]
    fn take(&mut self, count: u32) -> Option<u32> {
        if self.cached < count {
            while self.cached <= 56 {
                let Some(byte) = self.bytes.get(self.next) else {
                    break;
                };
                self.cache |= (*byte as u64) << (56 - self.cached);
                self.cached += 8;
                self.next += 1;
            }
            if self.cached < count {
                return None;
            }
        }
        let value = (self.cache >> (64 - count)) as u32;
        self.cache <<= count;
        self.cached -= count;
        Some(value)
    }

    fn remaining(&self) -> usize {
        (self.bytes.len() - self.next) * 8 + self.cached as usize
    }
}

/// Reads a stream of 16-bit numbers.
struct Words<'a>(&'a [u8]);

impl Words<'_> {
    #[inline]
    fn take(&mut self) -> Option<u16> {
        let (value, rest) = self.0.split_first_chunk::<2>()?;
        self.0 = rest;
        Some(u16::from_le_bytes(*value))
    }

    fn remaining(&self) -> usize {
        self.0.len() / 2
    }
}

/// Differences by index. The first two entries cannot be referred to.
type Table = [u16; FIRST_INDEX + ENTRY_COUNT];

fn table_from(values: impl Iterator<Item = i16>) -> Table {
    let mut table = [0; FIRST_INDEX + ENTRY_COUNT];
    for (entry, value) in table[FIRST_INDEX..].iter_mut().zip(values) {
        *entry = value as u16;
    }
    table
}

fn built_in_table(version: u8) -> Table {
    let values = if version == super::VERSION_11 {
        VERSION_11
    } else {
        VERSION_15
    };
    table_from(values.into_iter())
}

/// Table that a first frame brings along: a sign byte for every entry, then the
/// numbers. Entry 0 is implied, so stored value `i` belongs to entry `i + 1`.
fn read_custom_table(words: &mut Words) -> Option<Table> {
    let (signs, rest) = words.0.split_at_checked(CUSTOM_TABLE_LEN)?;
    let (values, rest) = rest.split_at_checked(CUSTOM_TABLE_LEN * 2)?;
    words.0 = rest;
    let entry = |i: usize| {
        let value = i16::from_le_bytes([values[i * 2], values[i * 2 + 1]]);
        if signs[i] == 0 {
            value.wrapping_neg()
        } else {
            value
        }
    };
    Some(table_from((FIRST_INDEX - 1..CUSTOM_TABLE_LEN).map(entry)))
}

/// Pixels of the picture that is being rebuilt.
struct Canvas<'a> {
    pixels: &'a mut [u16],
    width: usize,
    height: usize,
}

impl Canvas<'_> {
    /// The already known pixel that `mode` predicts from. Readers agree that
    /// there is nothing outside the picture, which counts as black.
    #[inline]
    fn neighbour(&self, x: usize, y: usize, mode: u32) -> u16 {
        let (dx, dy) = NEIGHBOURS[mode as usize];
        if x < dx || y < dy {
            return 0;
        }
        self.pixels[(y - dy) * self.width + x - dx]
    }

    #[inline]
    fn set(&mut self, x: usize, y: usize, pixel: u16) {
        self.pixels[y * self.width + x] = pixel;
    }

    /// Repeat the pixel left of a block along each of its rows.
    fn fill_from_left(&mut self, (x, y): (usize, usize), (columns, rows): (usize, usize)) {
        for row in y..y + rows {
            let start = row * self.width + x;
            let pixel = if x > 0 { self.pixels[start - 1] } else { 0 };
            self.pixels[start..start + columns].fill(pixel);
        }
    }

    /// Copy a square block from the previous picture, moved by `vector`.
    fn copy_moved(
        &mut self,
        previous: &[u16],
        (x, y): (usize, usize),
        size: usize,
        vector: (isize, isize),
    ) -> Option<()> {
        let from_x = x.checked_add_signed(vector.0)?;
        let from_y = y.checked_add_signed(vector.1)?;
        if from_x + size > self.width || from_y + size > self.height {
            return None;
        }
        for row in 0..size {
            let from = (from_y + row) * self.width + from_x;
            let to = (y + row) * self.width + x;
            self.pixels[to..to + size].copy_from_slice(&previous[from..from + size]);
        }
        Some(())
    }
}

/// Decode a first frame, which holds a complete picture.
///
/// Its record has three streams: bits, 3-bit classes, and 16-bit numbers.
pub(super) fn first_frame(header: &Header, record: &[u8], pixels: &mut [u16]) -> Option<Leftover> {
    let (second, third) = (header.second_stream, header.third_stream);
    let mut bits = Bits::new(record.get(HEADER_LEN..second)?);
    let mut classes = Bits::new(record.get(second..third)?);
    let mut words = Words(record.get(third..)?);
    let table = if header.custom_table {
        read_custom_table(&mut words)?
    } else {
        built_in_table(header.version)
    };

    let mut canvas = Canvas {
        pixels,
        width: header.width,
        height: header.height,
    };
    for y in (0..header.height).step_by(SUB_BLOCK) {
        for x in (0..header.width).step_by(SUB_BLOCK) {
            let columns = SUB_BLOCK.min(header.width - x);
            let rows = SUB_BLOCK.min(header.height - y);
            let mode = bits.take(2)?;
            if mode == FILL_FROM_LEFT {
                canvas.fill_from_left((x, y), (columns, rows));
                continue;
            }
            let mut predicted_as_is = words.take()?;
            for py in y..y + rows {
                for px in x..x + columns {
                    let predicted = canvas.neighbour(px, py, mode);
                    let pixel = if predicted_as_is & 1 == 1 {
                        predicted
                    } else {
                        let class = classes.take(3)?;
                        coded_pixel(class, predicted, &table, &mut bits, &mut words)?
                    };
                    predicted_as_is >>= 1;
                    canvas.set(px, py, pixel);
                }
            }
        }
    }
    Some(Leftover {
        bits: bits.remaining(),
        class_bits: classes.remaining(),
        words: words.remaining(),
    })
}

/// A pixel that differs from its prediction.
#[inline]
fn coded_pixel(
    class: u32,
    predicted: u16,
    table: &Table,
    bits: &mut Bits,
    words: &mut Words,
) -> Option<u16> {
    if class == RAW_CLASS {
        return words.take();
    }
    let index = (FIRST_INDEX << class) + bits.take(class + 1)? as usize;
    Some(predicted.wrapping_add(table[index]))
}

/// Decodes a later frame, which only describes what changed.
///
/// Its record has two streams: bits, and the pixels stored as plain numbers.
struct LaterFrame<'a> {
    bits: Bits<'a>,
    words: Words<'a>,
    table: Table,
    previous: &'a [u16],
    canvas: Canvas<'a>,
}

pub(super) fn later_frame(
    header: &Header,
    record: &[u8],
    previous: &[u16],
    pixels: &mut [u16],
) -> Option<Leftover> {
    pixels.copy_from_slice(previous);
    let mut frame = LaterFrame {
        bits: Bits::new(record.get(HEADER_LEN..header.second_stream)?),
        words: Words(record.get(header.second_stream..)?),
        table: built_in_table(header.version),
        previous,
        canvas: Canvas {
            pixels,
            width: header.width,
            height: header.height,
        },
    };
    for y in (0..header.height).step_by(BLOCK) {
        for x in (0..header.width).step_by(BLOCK) {
            if x + BLOCK <= header.width && y + BLOCK <= header.height {
                frame.block(x, y)?;
            } else {
                frame.edge_block(x, y)?;
            }
        }
    }
    Some(Leftover {
        bits: frame.bits.remaining(),
        class_bits: 0,
        words: frame.words.remaining(),
    })
}

impl LaterFrame<'_> {
    fn block(&mut self, x: usize, y: usize) -> Option<()> {
        if self.bits.take(1)? == 0 {
            return for_each_sub_block(|dx, dy| self.predicted_sub_block(x + dx, y + dy));
        }
        if self.bits.take(1)? == 1 {
            return Some(()); // Unchanged.
        }
        let vector = if self.bits.take(1)? == 1 {
            (0, 0)
        } else {
            let vector = (
                self.bits.take(8)? as isize - 127,
                self.bits.take(7)? as isize - 63,
            );
            if self.bits.take(1)? == 1 {
                return self.canvas.copy_moved(self.previous, (x, y), BLOCK, vector);
            }
            vector
        };
        for_each_sub_block(|dx, dy| self.changed_sub_block(x + dx, y + dy, vector))
    }

    /// A block that does not fit into the picture. Pixels outside of complete
    /// sub-blocks are stored as plain numbers.
    fn edge_block(&mut self, x: usize, y: usize) -> Option<()> {
        if self.bits.take(1)? == 1 {
            return Some(()); // Unchanged.
        }
        let (width, height) = (self.canvas.width, self.canvas.height);
        for y in (y..height.min(y + BLOCK)).step_by(SUB_BLOCK) {
            for x in (x..width.min(x + BLOCK)).step_by(SUB_BLOCK) {
                if x + SUB_BLOCK <= width && y + SUB_BLOCK <= height {
                    self.predicted_sub_block(x, y)?;
                    continue;
                }
                for py in y..height.min(y + SUB_BLOCK) {
                    for px in x..width.min(x + SUB_BLOCK) {
                        let pixel = self.words.take()?;
                        self.canvas.set(px, py, pixel);
                    }
                }
            }
        }
        Some(())
    }

    /// A sub-block that is described without the previous picture.
    fn predicted_sub_block(&mut self, x: usize, y: usize) -> Option<()> {
        let mode = self.bits.take(2)?;
        self.predict_from_neighbours(x, y, mode)
    }

    fn predict_from_neighbours(&mut self, x: usize, y: usize, mode: u32) -> Option<()> {
        if mode == FILL_FROM_LEFT {
            self.canvas.fill_from_left((x, y), (SUB_BLOCK, SUB_BLOCK));
            return Some(());
        }
        for py in y..y + SUB_BLOCK {
            for px in x..x + SUB_BLOCK {
                let predicted = self.canvas.neighbour(px, py, mode);
                self.pixel(px, py, predicted)?;
            }
        }
        Some(())
    }

    /// A sub-block that may refer to the previous picture.
    fn changed_sub_block(&mut self, x: usize, y: usize, vector: (isize, isize)) -> Option<()> {
        match self.bits.take(3)? {
            4 => self.predict_from_previous(x, y, (0, 0)),
            5 => Some(()), // Unchanged.
            6 => self.predict_from_previous(x, y, vector),
            7 => self
                .canvas
                .copy_moved(self.previous, (x, y), SUB_BLOCK, vector),
            mode => self.predict_from_neighbours(x, y, mode),
        }
    }

    fn predict_from_previous(&mut self, x: usize, y: usize, vector: (isize, isize)) -> Option<()> {
        let (width, height) = (self.canvas.width, self.canvas.height);
        for py in y..y + SUB_BLOCK {
            for px in x..x + SUB_BLOCK {
                let from = px
                    .checked_add_signed(vector.0)
                    .zip(py.checked_add_signed(vector.1))
                    .filter(|&(fx, fy)| fx < width && fy < height);
                let predicted = from.map_or(0, |(fx, fy)| self.previous[fy * width + fx]);
                self.pixel(px, py, predicted)?;
            }
        }
        Some(())
    }

    #[inline]
    fn pixel(&mut self, x: usize, y: usize, predicted: u16) -> Option<()> {
        let pixel = if self.bits.take(1)? == 1 {
            predicted
        } else {
            let class = self.bits.take(3)?;
            coded_pixel(
                class,
                predicted,
                &self.table,
                &mut self.bits,
                &mut self.words,
            )?
        };
        self.canvas.set(x, y, pixel);
        Some(())
    }
}

/// Visit the sub-blocks of a complete block, row by row.
fn for_each_sub_block(mut visit: impl FnMut(usize, usize) -> Option<()>) -> Option<()> {
    for y in (0..BLOCK).step_by(SUB_BLOCK) {
        for x in (0..BLOCK).step_by(SUB_BLOCK) {
            visit(x, y)?;
        }
    }
    Some(())
}
