use super::*;
use proptest::prelude::*;

const FORMAT: QmgFormat = QmgFormat {
    width: 0,
    height: 0,
    frame_delay_ms: 83,
    repeats: false,
};

/// Sizes that hit every kind of edge: none, sub-blocks, and single pixels.
const SIZES: [(u32, u32); 7] = [
    (32, 48),
    (40, 32),
    (36, 44),
    (38, 54),
    (33, 17),
    (5, 3),
    (1, 1),
];

fn encode(size: (u32, u32), pictures: &[Vec<u16>]) -> Vec<u8> {
    let format = QmgFormat {
        width: size.0,
        height: size.1,
        ..FORMAT
    };
    let order: Vec<usize> = (0..pictures.len()).collect();
    let mut file = Vec::new();
    let size = write_qmg(&mut file, format, &order, |i| Ok(pictures[i].clone())).unwrap();
    assert_eq!(size.bytes, file.len() as u64);
    file
}

fn decode_all(file: &[u8]) -> Result<Vec<Vec<u16>>, CoreError> {
    let mut reader = QmgReader::new(file)?;
    let mut pictures = Vec::new();
    while let Some(pixels) = reader.next_frame()? {
        pictures.push(pixels.to_vec());
    }
    Ok(pictures)
}

/// Repeatable pixels without a pattern.
fn noise(seed: u32, len: usize) -> Vec<u16> {
    let mut state = seed.wrapping_mul(2_654_435_769) | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u16
        })
        .collect()
}

/// A soft glow around a point, which uses small steps between neighbours.
fn glow((width, height): (u32, u32), (cx, cy): (i32, i32)) -> Vec<u16> {
    (0..height as i32)
        .flat_map(|y| (0..width as i32).map(move |x| (x, y)))
        .map(|(x, y)| {
            let far = ((x - cx).pow(2) + (y - cy).pow(2)) as u32;
            let level = 255u32.saturating_sub(far / 2) as u8;
            to_rgb565([level, level / 2, 255 - level])
        })
        .collect()
}

#[test]
fn pictures_of_any_size_come_back_exactly() {
    for size in SIZES {
        let len = (size.0 * size.1) as usize;
        let mut changed_corner = glow(size, (10, 10));
        changed_corner[0] ^= 1;
        *changed_corner.last_mut().unwrap() ^= 0x800;
        let pictures = vec![
            vec![0; len],
            vec![0xffff; len],
            glow(size, (4, 4)),
            glow(size, (10, 10)),
            changed_corner,
            noise(1, len),
            noise(1, len),
            noise(2, len),
            glow(size, (0, 9)),
        ];
        let file = encode(size, &pictures);
        assert_eq!(decode_all(&file).unwrap(), pictures, "{size:?}");
    }
}

#[test]
fn a_file_describes_itself() {
    let file = encode((40, 32), &[vec![7; 1280], vec![9; 1280]]);
    let reader = QmgReader::new(&file[..]).unwrap();
    assert_eq!(
        reader.info(),
        &QmgInfo {
            version: 11,
            width: 40,
            height: 32,
            frame_count: 2,
            frame_delay_ms: 83,
        }
    );
}

/// The files of Samsung Theme Designer and of phone firmware leave no choice in
/// how an unchanged frame is written: these are the sizes that they have.
#[test]
fn unchanged_frames_are_as_large_as_in_samsungs_own_files() {
    for (width, height, bytes) in [
        (1080, 2340, 2868),
        (1080, 2400, 2864),
        (1080, 2408, 3012),
        (1080, 1920, 2300),
        (1080, 840, 1164),
        (720, 1280, 932),
        (720, 1600, 1160),
        (1440, 2960, 4196),
        (1600, 2560, 4032),
        // Pixels outside of 4x4 blocks are stored as they are.
        (480, 854, 2388),
        (382, 854, 5468),
    ] {
        let black = vec![0u16; width * height];
        let streams = encode::later_frame(&black, &black, (width, height));
        assert_eq!(HEADER_LEN + streams.bytes.len(), bytes, "{width}x{height}");
    }
}

#[test]
fn small_changes_make_small_frames() {
    let size = (1080, 2400);
    let still = glow(size, (500, 900));
    let mut dot = still.clone();
    for y in 900..904 {
        dot[y * 1080 + 500..y * 1080 + 504].fill(0xf800);
    }
    let first = encode::first_frame(&still, (1080, 2400));
    let later = encode::later_frame(&still, &dot, (1080, 2400));
    assert!(first.bytes.len() < still.len(), "{}", first.bytes.len());
    assert!(later.bytes.len() < 3000, "{}", later.bytes.len());
}

/// Blocks that move are never written, so their records are put together here.
mod movement {
    use super::*;

    /// Lay out `(value, bits)` pairs, then 16-bit numbers, as a later frame.
    fn record(size: (u32, u32), codes: &[(u32, u32)], words: &[u16]) -> Vec<u8> {
        let text: String = codes
            .iter()
            .map(|(value, bits)| format!("{value:0width$b}", width = *bits as usize))
            .collect();
        let mut streams: Vec<u8> = text
            .as_bytes()
            .chunks(8)
            .map(|bits| {
                bits.iter().fold(0, |byte, bit| (byte << 1) | (bit - b'0')) << (8 - bits.len())
            })
            .collect();
        streams.resize(streams.len().next_multiple_of(4), 0);
        let second_stream = HEADER_LEN + streams.len();
        streams.extend(words.iter().flat_map(|word| word.to_le_bytes()));
        streams.resize(streams.len().next_multiple_of(4), 0);
        let mut record = Header {
            version: VERSION_11,
            custom_table: false,
            width: size.0 as usize,
            height: size.1 as usize,
            size: HEADER_LEN + streams.len(),
            frame_count: 2,
            frame_number: 2,
            frame_delay_ms: 0,
            repeats: false,
            second_stream,
            third_stream: 0,
        }
        .to_bytes()
        .to_vec();
        record.extend(streams);
        record
    }

    fn after(size: (u32, u32), first: &[u16], record: Vec<u8>) -> Result<Vec<u16>, CoreError> {
        let mut file = encode(size, &[first.to_vec(), first.to_vec()]);
        let first_size = u32::from_le_bytes(file[12..16].try_into().unwrap()) as usize;
        file.truncate(first_size);
        file.extend(record);
        decode_all(&file).map(|mut pictures| pictures.pop().unwrap())
    }

    /// The code for a vector: three bits, then both steps with an offset.
    fn vector(dx: i32, dy: i32, whole_block: bool) -> Vec<(u32, u32)> {
        vec![
            (0b100, 3),
            ((dx + 127) as u32, 8),
            ((dy + 63) as u32, 7),
            (whole_block.into(), 1),
        ]
    }

    #[test]
    fn a_block_can_be_copied_from_elsewhere() {
        let size = (32, 32);
        let first = noise(5, 32 * 32);
        let mut codes = vector(16, 3, true);
        codes.extend([(0b11, 2); 3]);
        let picture = after(size, &first, record(size, &codes, &[])).unwrap();
        for y in 0..32 {
            for x in 0..32 {
                let moved = x < 16 && y < 16;
                let from = if moved {
                    (y + 3) * 32 + x + 16
                } else {
                    y * 32 + x
                };
                assert_eq!(picture[y * 32 + x], first[from], "{x},{y}");
            }
        }
    }

    #[test]
    fn sub_blocks_can_be_moved_kept_and_corrected() {
        let size = (32, 16);
        let first = noise(6, 32 * 16);
        let mut codes = vector(16, 0, false);
        codes.push((7, 3)); // Moved as it is.
        codes.push((6, 3)); // Moved, with corrections:
        codes.push((1, 1)); // none for the first pixel,
        codes.extend([(0, 1), (0, 3), (1, 1)]); // entry 3 of the table (+32),
        codes.extend([(0, 1), (7, 3)]); // and a new colour.
        codes.extend([(1, 1); 13]);
        codes.push((4, 3)); // Compared with the same place.
        codes.extend([(1, 1); 16]);
        codes.push((3, 3)); // Repeats the pixel to its left.
        codes.extend([(5, 3); 12]); // Kept.
        codes.push((0b11, 2));
        let picture = after(size, &first, record(size, &codes, &[0x1234])).unwrap();
        assert_eq!(picture[0..4], first[16..20]);
        assert_eq!(picture[4], first[20]);
        assert_eq!(picture[5], first[21].wrapping_add(32));
        assert_eq!(picture[6], 0x1234);
        assert_eq!(picture[7], first[23]);
        assert_eq!(picture[8..12], first[8..12]);
        assert_eq!(picture[12..16], [first[11]; 4]);
        assert_eq!(picture[16..32], first[16..32]);
        assert_eq!(picture[4 * 32..], first[4 * 32..]);
    }

    #[test]
    fn copies_from_outside_of_the_picture_are_refused() {
        let size = (32, 32);
        let first = noise(7, 32 * 32);
        for (dx, dy) in [(-1, 0), (0, -1), (17, 0), (0, 17), (128, 64)] {
            let mut codes = vector(dx, dy, true);
            codes.extend([(0b11, 2); 3]);
            let err = after(size, &first, record(size, &codes, &[])).unwrap_err();
            assert!(err.to_string().contains("frame 2 of 2"), "{err}");
        }
    }
}

/// Phones bring files of version 15, where the first frame counts its size in
/// units of four bytes and may come with its own table.
#[test]
fn a_first_frame_can_bring_its_own_table() {
    let (width, height) = (4, 4);
    let mut table = vec![1u8; 512];
    table[1] = 0; // The first usable entry is stored second, and negated.
    let mut numbers = vec![0u8; 1024];
    numbers[2..4].copy_from_slice(&300u16.to_le_bytes());
    numbers[4..6].copy_from_slice(&500u16.to_le_bytes());

    // Mode "left": the first pixel is a plain number, the second uses entry 2,
    // the third entry 3, and the others repeat the pixel to their left. That
    // makes the first pixel of the other rows black, as nothing is left of it.
    let bits = [0b0001_0000, 0, 0, 0];
    let classes = [0b1110_0000, 0, 0, 0];
    let mut words = 0b1111_1111_1111_1000u16.to_le_bytes().to_vec();
    words.extend(1000u16.to_le_bytes());

    let mut file = vec![b'Q', b'M', 15, 0, 0x80, 0x10, width, 0, height, 0, 0, 0x20];
    let size = HEADER_LEN + 8 + 1536 + 4;
    file.extend((size as u32 / 4).to_le_bytes());
    file.extend([1, 0, 1, 0, 0, 0, 0, 0]);
    file.extend(36u32.to_le_bytes());
    file.extend(40u32.to_le_bytes());
    file.extend(bits);
    file.extend(classes);
    file.extend(table);
    file.extend(numbers);
    file.extend(words);
    assert_eq!(file.len(), size);

    let picture = decode_all(&file).unwrap().remove(0);
    assert_eq!(picture[..4], [1000, 700, 1200, 1200]);
    assert_eq!(picture[4..], [0; 12]);
}

#[test]
fn other_files_are_refused_with_a_reason() {
    let file = encode((16, 16), &[vec![1; 256]]);
    let refused = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut changed = file.clone();
        change(&mut changed);
        decode_all(&changed).unwrap_err().to_string()
    };
    for (change, reason) in [
        ((|f| f.clear()) as fn(&mut Vec<u8>), "too short"),
        (|f| f[0] = b'P', "not a Samsung animation"),
        (|f| f[2] = 12, "version 12"),
        (|f| f[3] = 3, "transparency"),
        (|f| f[4] = 0, "still picture"),
        (|f| f[4] = 0x85, "lossy"),
        (|f| f[16] = 0, "no frames"),
        (|f| f[6] = 0, "no size"),
        (|f| f[18] = 2, "frame 1 of 1"),
        (|f| f.truncate(40), "frame 1 of 1"),
        // Ends before the header says so, and before the picture is complete.
        (|f| f[12] += 4, "damaged"),
        (|f| f[24] = 32, "damaged"),
    ] {
        let message = refused(&change);
        assert!(message.contains(reason), "{reason}: {message}");
    }
}

#[test]
fn a_tiny_file_cannot_ask_for_a_huge_picture() {
    let mut file = encode((16, 16), &[vec![1; 256]]);
    file[6..10].copy_from_slice(&[0, 0x40, 0, 0x40]); // 16384 x 16384
    let mut reader = QmgReader::new(&file[..]).unwrap();
    assert!(reader.next_frame().is_err());
    assert!(reader.pixels.is_empty(), "refused before reserving memory");
}

#[test]
fn repeated_pictures_are_rendered_once() {
    let rendered = std::sync::Mutex::new(Vec::new());
    let order: Vec<usize> = [vec![4; 40], vec![9; 3], vec![4; 2]].concat();
    let mut file = Vec::new();
    let format = QmgFormat {
        width: 16,
        height: 16,
        ..FORMAT
    };
    write_qmg(&mut file, format, &order, |name| {
        rendered.lock().unwrap().push(name);
        Ok(vec![name as u16; 256])
    })
    .unwrap();
    let mut rendered = rendered.into_inner().unwrap();
    rendered.sort_unstable();
    assert_eq!(rendered, [4, 9]);
    let shown: Vec<usize> = decode_all(&file)
        .unwrap()
        .iter()
        .map(|picture| picture[0].into())
        .collect();
    assert_eq!(shown, order);
}

#[test]
fn unusable_sizes_and_lengths_are_refused() {
    let try_write = |width, height, frames| {
        let format = QmgFormat {
            width,
            height,
            ..FORMAT
        };
        write_qmg(&mut std::io::sink(), format, &vec![0; frames], |_| {
            Ok(vec![0; (width * height) as usize])
        })
    };
    assert!(try_write(16, 16, 0).is_err());
    assert!(try_write(16, 16, 65_536).is_err());
    assert!(try_write(0, 16, 1).is_err());
    assert!(try_write(16, 4097, 1).is_err());
    assert!(try_write(16, 16, 1).is_ok());
}

#[test]
fn colours_survive_the_trip_to_rgb565_and_back() {
    for pixel in 0..=u16::MAX {
        assert_eq!(to_rgb565(from_rgb565(pixel)), pixel);
    }
    assert_eq!(from_rgb565(to_rgb565([0, 0, 0])), [0, 0, 0]);
    assert_eq!(from_rgb565(to_rgb565([255, 255, 255])), [255, 255, 255]);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn damaged_files_never_panic(
        size in 0..SIZES.len(),
        cut in 0.0..1.5f64,
        changes in prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..12),
    ) {
        let size = SIZES[size];
        let len = (size.0 * size.1) as usize;
        let mut file = encode(size, &[glow(size, (3, 3)), noise(3, len), glow(size, (9, 9))]);
        file.truncate((file.len() as f64 * cut) as usize);
        for (at, value) in changes {
            if !file.is_empty() {
                let at = at.index(file.len());
                file[at] = value;
            }
        }
        if let Ok(pictures) = decode_all(&file) {
            prop_assert!(!pictures.is_empty());
        }
    }

    #[test]
    fn any_two_pictures_come_back_exactly(
        size in 0..SIZES.len(),
        // Few colours make repeated and nearly equal pixels likely.
        colours in prop::collection::vec(any::<u16>(), 1..6),
        seed in any::<u32>(),
    ) {
        let size = SIZES[size];
        let len = (size.0 * size.1) as usize;
        let picture = |seed| -> Vec<u16> {
            noise(seed, len).into_iter().map(|n| colours[n as usize % colours.len()]).collect()
        };
        let mut second = picture(seed);
        second[len / 2..].copy_from_slice(&picture(seed ^ 77)[len / 2..]);
        let pictures = vec![picture(seed), second];
        prop_assert_eq!(decode_all(&encode(size, &pictures)).unwrap(), pictures);
    }
}

#[test]
fn dithering_keeps_exact_colours_and_the_average_of_others() {
    let places = || (0..16).map(|i| (i % 4, i / 4));
    for pixel in (0..=u16::MAX).step_by(7) {
        let colour = from_rgb565(pixel);
        assert!(places().all(|(x, y)| to_rgb565_dithered(colour, x, y) == pixel));
    }
    for value in 0..=255u8 {
        let mixed = places().map(|(x, y)| from_rgb565(to_rgb565_dithered([value; 3], x, y)));
        let mut sums = [0u32; 3];
        for colour in mixed {
            for (sum, channel) in sums.iter_mut().zip(colour) {
                *sum += u32::from(channel);
            }
        }
        for sum in sums {
            let average = f64::from(sum) / 16.0;
            assert!(
                (average - f64::from(value)).abs() <= 0.5,
                "{value}: {average}"
            );
        }
    }
}
