// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use ams_compression::{
    Error,
    zstd::{self, Format, Workspace},
};
use ams_util::TinyMt;
use ruzstd::encoding::{CompressionLevel, compress_to_vec};

fn compress(data: &[u8]) -> Vec<u8> {
    compress_to_vec(data, CompressionLevel::Fastest)
}

fn decompress(output: &mut [u8], input: &[u8]) -> Result<usize, Error> {
    zstd::decompress(output, input, Format::Standard, &mut Workspace::new())
}

/// Two blocks of [`text`], made by the compressor of upstream with a window of 1 KiB at level 19.
/// The first block has four streams of literals and a table for every field of the sequences. The
/// second one uses the same tables again.
const BIC: &str = "\
    5a42494344007103e40d00869331190564065ce8028066ffbf6d6f12da444a99f8ffeb6fec4d2b142d00280028\
    0036234c41ee562595ced885e5d72a1e5728d0472283573a77ca463a41e11fd5b023e0b862c0eb001c0adb0818\
    4c7d512d864dae1d123d8799ea3cc6f232b7da7d5ef21cd8a3b5b484db58963424cd7a054a77a91c1467bc7f7a\
    6c9915630d41685f3da64af1eefa32156665ea4c9306cf280dd9ac408588a9a089c5650c1f570ce799c54aea84\
    709e24b9a74f7e108fc8975d56d7d5156441c1e58fa83983ff9a88b18a6824018084a809cd0af98f3205aec504\
    06684a8166be69056572074e032b21370b807906f316810c166c03b3467403f1dc82fcdadcb64d92b7b521a528\
    4e92b32f788c29e749b2abe27513551f088f6550c87ff113ae2ae77862e35b337482900caeb4173886ea5b232b\
    dba7613d51d3080f5ea45eaddb7dded186cc6e114dc1433d4cf03643c63665eaa62068ab8a77526012bb191724\
    932259bb39d6ac97a8d2ef6bc8660aa43ee9e57c7d1a7f23e36af0380639955b59367c71a045063003bb57f5fe\
    f71ea5a6b69008242674ff3a99eabf6033e04f49e0d0ae467444c30d3d2db762215997adcfeed0a8000505aa99\
    62f4f759aa9d0100330205b591ae18ecbd63078ba98295ca1883c56a4e69050dfcfc04fef27fdb75c1bf280411\
    5604196162d97cdff10bad45f814a15348d2";

fn bic() -> Vec<u8> {
    let digit = |digit| char::from(digit).to_digit(16).unwrap() as u8;
    let (pairs, _) = BIC.as_bytes().as_chunks();
    pairs
        .iter()
        .map(|&[high, low]| digit(high) << 4 | digit(low))
        .collect()
}

fn text() -> Vec<u8> {
    let mut state = 1_u32;
    let mut next = |count| {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (state >> 16) % count
    };
    let words = [
        "open ", "the ", "red ", "box, ", "then ", "close ", "it. ", "\n",
    ];
    let mut text = Vec::new();
    for _ in 0..180 {
        text.extend(words[next(8) as usize].as_bytes());
        for _ in 0..next(5) {
            text.push(b'a' + next(20).min(next(20)).min(next(20)) as u8);
        }
    }
    text
}

#[test]
fn decompresses_frames() {
    let mut random = TinyMt::from_seed(1);
    let mut workspace = Workspace::new();
    let mut all = (Vec::new(), Vec::new());
    for size in [0, 1, 5, 100, 1000, 20_000, 0x2_0000, 300_000] {
        let data = common::random_data(&mut random, size);
        let frame = compress(&data);
        let mut output = vec![0; size];
        let result = zstd::decompress(&mut output, &frame, Format::Standard, &mut workspace);
        assert_eq!(result, Ok(size));
        assert!(output == data);
        if size > 0 {
            assert_eq!(decompress(&mut output[1..], &frame), Err(Error::NoRoom));
        }

        // Other tools can add data that the decoder has to skip.
        all.0.extend(data);
        all.1.extend(frame);
        all.1.extend([0x5B, 0x2A, 0x4D, 0x18, 3, 0, 0, 0, 1, 2, 3]);
    }
    let (data, frames) = all;
    let mut output = vec![0; data.len()];
    assert_eq!(decompress(&mut output, &frames), Ok(data.len()));
    assert!(output == data);
}

#[test]
fn decompresses_in_place() {
    const MARGIN: usize = 0x2_0000 + 18 + 3 * 3;

    let mut random = TinyMt::from_seed(2);
    let mut workspace = Workspace::new();
    let data = common::random_data(&mut random, 300_000);
    let frame = compress(&data);
    let mut buffer = vec![0; data.len() + MARGIN];
    let start = buffer.len() - frame.len();
    buffer[start..].copy_from_slice(&frame);
    let result = zstd::decompress_in_place(&mut buffer, start, Format::Standard, &mut workspace);
    assert_eq!(result, Ok(data.len()));
    assert!(buffer[..data.len()] == data);

    let mut buffer = vec![0; data.len()];
    let start = buffer.len() - frame.len();
    buffer[start..].copy_from_slice(&frame);
    let result = zstd::decompress_in_place(&mut buffer, start, Format::Standard, &mut workspace);
    assert_eq!(result, Err(Error::NoRoom));
}

#[test]
fn decompresses_interpolative_tables() {
    let (text, frame) = (text(), bic());
    let mut workspace = Workspace::new();
    let mut output = vec![0; text.len()];
    let result = zstd::decompress(&mut output, &frame, Format::Bic, &mut workspace);
    assert_eq!(result, Ok(text.len()));
    assert_eq!(output, text);
    let result = zstd::decompress(&mut output, &frame, Format::Standard, &mut workspace);
    assert_eq!(result, Err(Error::UnknownFormat));
}

#[test]
fn finds_damage() {
    let mut random = TinyMt::from_seed(3);
    let mut workspace = Workspace::new();
    let data = common::random_data(&mut random, 2000);
    for (data, frame, format) in [
        (&data, compress(&data), Format::Standard),
        (&text(), bic(), Format::Bic),
    ] {
        let mut output = vec![0; data.len() + 100];
        for size in 1..frame.len() {
            let result = zstd::decompress(&mut output, &frame[..size], format, &mut workspace);
            assert!(result.is_err());
        }
        for bit in 0..frame.len() * 8 {
            let mut frame = frame.clone();
            frame[bit / 8] ^= 1 << (bit % 8);
            // Some bits of the header do not matter for the output.
            if let Ok(size) = zstd::decompress(&mut output, &frame, format, &mut workspace) {
                assert!(output[..size] == data[..] || !has_checksum(&frame));
            }
        }
    }
}

fn has_checksum(frame: &[u8]) -> bool {
    frame[4] & 1 << 2 != 0
}

#[test]
fn checks_the_header() {
    let mut output = [0; 8];
    // A frame with one raw block, of a single segment.
    let frame = |descriptor, fields: &[u8]| {
        let magic = [0x28, 0xB5, 0x2F, 0xFD, descriptor];
        [&magic, fields, &[0x11, 0, 0, b'o', b'k']].concat()
    };
    assert_eq!(decompress(&mut output, &frame(0x20, &[2])), Ok(2));
    assert_eq!(output[..2], *b"ok");
    assert_eq!(decompress(&mut output, &frame(0x00, &[0])), Ok(2));
    assert_eq!(decompress(&mut output, &frame(0x21, &[0, 2])), Ok(2));

    let wrong_size = decompress(&mut output, &frame(0x20, &[3]));
    assert_eq!(wrong_size, Err(Error::Corrupted));
    let dictionary = decompress(&mut output, &frame(0x21, &[1, 2]));
    assert_eq!(dictionary, Err(Error::Unsupported));
    let reserved = decompress(&mut output, &frame(0x28, &[2]));
    assert_eq!(reserved, Err(Error::Unsupported));
    let no_checksum = decompress(&mut output, &frame(0x24, &[2]));
    assert_eq!(no_checksum, Err(Error::Corrupted));
    assert_eq!(decompress(&mut output, b"text"), Err(Error::UnknownFormat));
    assert_eq!(decompress(&mut output, b""), Ok(0));
}
