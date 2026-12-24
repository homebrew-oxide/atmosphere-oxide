// SPDX-License-Identifier: IJG
// Copyright (C) 1991-2020, Thomas G. Lane, Guido Vollbeding.

//! Reads and writes files. All expected values are from libjpeg-turbo.

mod examples;

use ams_jpeg::{DecodeOptions, Decoder, Encoder, Error};
use examples::*;

const WIDTH: usize = 21;
const HEIGHT: usize = 18;

const SQUARES: DecodeOptions = DecodeOptions {
    fancy_upsampling: false,
    half_size: false,
};

fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    })
}

fn bytes(example: &Example) -> Vec<u8> {
    let (digits, _) = example.file.as_bytes().as_chunks::<2>();
    let byte = |digits| u8::from_str_radix(str::from_utf8(digits).unwrap(), 16).unwrap();
    digits.iter().map(|digits| byte(digits)).collect()
}

/// Reads a file in small pieces.
fn decode(mut file: &[u8], options: DecodeOptions) -> Result<Vec<u8>, Error> {
    let decoder = Decoder::new(|buffer: &mut [u8]| {
        let size = buffer.len().min(file.len()).min(9);
        let (piece, rest) = file.split_at(size);
        buffer[..size].copy_from_slice(piece);
        file = rest;
        size
    })?;
    let mut pixels = Vec::new();
    decoder.decode(options, |row| {
        pixels.extend(row);
        Ok(())
    })?;
    Ok(pixels)
}

fn encode(width: u16, height: u16, quality: i32, room: usize) -> Result<Vec<u8>, Error> {
    let mut file = Vec::new();
    let mut encoder = Encoder::new(width, height, quality, |bytes: &[u8]| {
        file.extend(bytes);
        match file.len() <= room {
            true => Ok(()),
            false => Err(Error::OutputFull),
        }
    })?;
    for y in 0..usize::from(height) {
        let pixel = |x| {
            let is_light = (x / 5 + y / 3) % 2 == 0;
            let blue = if is_light { 220 } else { 30 };
            [(x * 9 + y * 4) as u8, (x * y) as u8, blue]
        };
        let row: Vec<u8> = (0..width.into()).flat_map(pixel).collect();
        encoder.write_row(&row)?;
    }
    encoder.finish()?;
    Ok(file)
}

/// Returns where the first marker of a kind starts.
fn position(file: &[u8], marker: u8) -> usize {
    let mut pairs = file.windows(2);
    pairs.position(|pair| pair == [0xFF, marker]).unwrap()
}

#[test]
fn all_kinds_of_files_have_the_expected_pixels() {
    let examples = [
        FULL_COLOR,
        HALF_WIDTH_COLOR,
        QUARTER_COLOR,
        HALF_HEIGHT_COLOR,
        QUARTER_WIDTH_COLOR,
        RESTARTS,
        GRAY,
        RGB,
        LARGE_QUANTIZATION,
    ];
    for (index, example) in examples.iter().enumerate() {
        let file = bytes(example);
        let hashes = [(false, false), (true, false), (false, true), (true, true)].map(
            |(fancy_upsampling, half_size)| {
                let options = DecodeOptions {
                    fancy_upsampling,
                    half_size,
                };
                let pixels = decode(&file, options).unwrap();
                let shrink = |side: usize| if half_size { side.div_ceil(2) } else { side };
                assert_eq!(pixels.len(), 3 * shrink(WIDTH) * shrink(HEIGHT));
                hash(&pixels)
            },
        );
        assert_eq!(hashes, example.pixels, "example {index}");
    }
}

#[test]
fn written_files_have_the_expected_bytes() {
    for (width, height, quality, size, expected) in [
        (16, 1, 0, 631, 0xC02F_80E8_FBA9_FF22),
        (16, 1, 1, 631, 0xC02F_80E8_FBA9_FF22),
        (16, 1, 25, 639, 0xB55B_DC2D_7F13_8474),
        (16, 1, 50, 646, 0x3D93_FBC9_47E8_7ABD),
        (16, 1, 77, 660, 0x24A8_255C_D7D9_38E6),
        (16, 1, 98, 687, 0xD08C_2520_1509_6630),
        (16, 1, 100, 694, 0xC020_27CC_A3EA_0639),
        (48, 21, 0, 701, 0x5B57_BC04_BB3A_E9F0),
        (48, 21, 1, 701, 0x5B57_BC04_BB3A_E9F0),
        (48, 21, 25, 889, 0xC449_1090_13B4_F708),
        (48, 21, 50, 1069, 0x4A5B_BA67_5180_B2A2),
        (48, 21, 77, 1339, 0x48FC_411B_B473_84E7),
        (48, 21, 98, 2540, 0x68F2_A7A5_EF99_EDB5),
        (48, 21, 100, 3112, 0xB614_2F3C_C0C6_D706),
        (112, 40, 0, 1016, 0x5399_D7D2_9332_10A0),
        (112, 40, 1, 1016, 0x5399_D7D2_9332_10A0),
        (112, 40, 25, 1869, 0xD24E_B2E1_BD13_C7EE),
        (112, 40, 50, 2728, 0xB77B_8277_C485_C031),
        (112, 40, 77, 3945, 0xA94D_7AD9_34AD_4682),
        (112, 40, 98, 8978, 0x82A1_DFCE_B06C_8111),
        (112, 40, 100, 11400, 0xBA5F_15FE_3226_1808),
    ] {
        let file = encode(width, height, quality, usize::MAX).unwrap();
        assert_eq!(
            (file.len(), hash(&file)),
            (size, expected),
            "{width} * {height} with quality {quality}"
        );
    }
}

#[test]
fn written_files_can_be_read() {
    let gray = |x: usize, y: usize| (x * 4 + y * 2) as u8;
    let mut file = Vec::new();
    let mut encoder = Encoder::new(48, 21, 100, |bytes: &[u8]| {
        file.extend(bytes);
        Ok(())
    })
    .unwrap();
    for y in 0..21 {
        let row: Vec<u8> = (0..48).flat_map(|x| [gray(x, y); 3]).collect();
        encoder.write_row(&row).unwrap();
    }
    encoder.finish().unwrap();

    let pixels = decode(&file, SQUARES).unwrap();
    assert_eq!(pixels.len(), 3 * 48 * 21);
    for (index, pixel) in pixels.chunks(3).enumerate() {
        let expected = gray(index % 48, index / 48);
        assert!(pixel.iter().all(|value| value.abs_diff(expected) <= 2));
    }
}

#[test]
fn damaged_pixels_do_not_stop_the_decoder() {
    let file = bytes(&RESTARTS);
    let [first, second, third] = [0xD0, 0xD1, 0xD2].map(|marker| position(&file, marker));

    let end_missing = file[..third + 5].to_vec();
    let mut marker_missing = file.clone();
    marker_missing.drain(second..second + 2);
    let mut other_marker = file.clone();
    other_marker[second + 1] = 0xD2;
    let mut wrong_bits = file.clone();
    wrong_bits[third + 2] ^= 0xFF;
    let mut part_missing = file;
    part_missing.drain(first..second);

    for (file, expected) in [
        (end_missing, 0xC7B8_FEE4_74DD_099E),
        (marker_missing, 0xFED5_1993_13B5_E340),
        (other_marker, 0xF3CA_2075_F4D9_178E),
        (wrong_bits, 0x7EBA_C46A_644F_952E),
        (part_missing, 0x5764_2A9E_2F49_C9C8),
    ] {
        assert_eq!(hash(&decode(&file, SQUARES).unwrap()), expected);
    }
}

#[test]
fn damaged_markers_are_errors() {
    let file = bytes(&QUARTER_COLOR);
    let [quantization, frame, scan] = [0xDB, 0xC0, 0xDA].map(|marker| position(&file, marker));
    let change = |at: usize, value: u8| {
        let mut file = file.clone();
        file[at] = value;
        decode(&file, SQUARES).unwrap_err()
    };

    for end in [0, 1, 2, quantization, frame, scan] {
        assert_eq!(decode(&file[..end], SQUARES), Err(Error::Damaged), "{end}");
    }
    for (at, value) in [
        (1, 0xD9),
        // A size that does not fit.
        (quantization + 3, 0x42),
        // A table with the number 5.
        (quantization + 4, 5),
        (frame + 3, 0x12),
        // No width.
        (frame + 8, 0),
        // Five blocks next to each other, and none.
        (frame + 11, 0x51),
        (frame + 11, 0x20),
        // More than ten blocks in a unit.
        (frame + 11, 0x44),
        // Tables that do not exist.
        (frame + 12, 3),
        (scan + 6, 0x22),
        // Another component.
        (scan + 5, 9),
        // The kind of the frame is no marker of a frame anymore.
        (frame + 1, 0xFE),
    ] {
        assert_eq!(change(at, value), Error::Damaged, "{value:#x} at {at}");
    }
    for (at, value) in [
        // Progressive files and files with arithmetic coding.
        (frame + 1, 0xC2),
        (frame + 1, 0xC9),
        // Twelve bits.
        (frame + 4, 12),
    ] {
        assert_eq!(change(at, value), Error::Unsupported, "{value:#x} at {at}");
    }

    let mut twice = file[..file.len() - 2].to_vec();
    twice.extend(&file[scan..]);
    assert_eq!(decode(&twice, SQUARES), Err(Error::Damaged));
}

#[test]
fn errors_of_the_output_end_the_work() {
    let file = bytes(&GRAY);
    let mut rest = &file[..];
    let decoder = Decoder::new(|buffer: &mut [u8]| {
        let size = buffer.len().min(rest.len());
        buffer[..size].copy_from_slice(&rest[..size]);
        rest = &rest[size..];
        size
    })
    .unwrap();
    assert_eq!((decoder.width(), decoder.height()), (21, 18));
    let mut rows = 0;
    let result = decoder.decode(SQUARES, |_| {
        rows += 1;
        if rows == 3 {
            return Err(Error::OutputFull);
        }
        Ok(())
    });
    assert_eq!((result, rows), (Err(Error::OutputFull), 3));

    let size = encode(48, 21, 50, usize::MAX).unwrap().len();
    assert!(encode(48, 21, 50, size).is_ok());
    for room in [0, 600, size - 1] {
        assert_eq!(encode(48, 21, 50, room), Err(Error::OutputFull));
    }
}

#[test]
#[should_panic(expected = "multiple of 16")]
fn the_width_of_a_new_file_has_to_fit() {
    let _ = Encoder::new(24, 8, 50, |_: &[u8]| Ok(()));
}

#[test]
#[should_panic(expected = "does not have all rows")]
fn a_new_file_needs_all_rows() {
    let mut encoder = Encoder::new(16, 2, 50, |_: &[u8]| Ok(())).unwrap();
    encoder.write_row(&[0; 48]).unwrap();
    let _ = encoder.finish();
}
