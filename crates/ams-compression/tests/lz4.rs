// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

mod common;

use ams_compression::{
    Error,
    lz4::{self, Compressor, FRAME_BLOCK_SIZE},
};
use ams_util::TinyMt;
use lz4_flex::block::{compress, decompress};

#[test]
fn compresses_blocks() {
    let mut random = TinyMt::from_seed(4);
    let mut compressor = Box::new(Compressor::new());
    for round in 0..200 {
        let size = match round {
            0..40 => round,
            _ => random.next_u32() as usize % (1 << (round % 19)),
        };
        let data = common::random_data(&mut random, size);
        let mut block = vec![0; lz4::max_compressed_size(size)];
        let block_size = compressor.compress(&mut block, &data).unwrap();
        block.truncate(block_size);
        assert!(decompress(&block, size).unwrap() == data);
        let mut output = vec![0; size];
        assert_eq!(lz4::decompress(&mut output, &block), Ok(size));
        assert!(output == data);

        let mut exact = vec![0; block_size];
        assert_eq!(compressor.compress(&mut exact, &data), Ok(block_size));
        assert!(exact == block);
        let result = compressor.compress(&mut exact[1..], &data);
        assert_eq!(result, Err(Error::NoRoom));
    }

    let mut block = [0; 32];
    let size = compressor.compress(&mut block, &[7; 4000]).unwrap();
    assert!(size < 32);
    // Data that does not repeat gets the largest block.
    let data: Vec<u8> = (0..10_000).map(|_| random.next_u32() as u8).collect();
    let mut block = vec![0; lz4::max_compressed_size(data.len())];
    let size = compressor.compress(&mut block, &data).unwrap();
    assert!((data.len()..=block.len()).contains(&size));
}

#[test]
fn decompresses_blocks() {
    let mut random = TinyMt::from_seed(1);
    for size in [0, 1, 5, 12, 13, 100, 1000, 70_000, 200_000] {
        let data = common::random_data(&mut random, size);
        let block = compress(&data);
        let mut output = vec![0; size];
        assert_eq!(lz4::decompress(&mut output, &block), Ok(size));
        assert!(output == data);

        // The margin that the format needs in the worst case.
        let mut buffer = vec![0; size + block.len() / 255 + 32];
        let start = buffer.len() - block.len();
        buffer[start..].copy_from_slice(&block);
        let input = start..buffer.len();
        assert_eq!(lz4::decompress_in_place(&mut buffer, input), Ok(size));
        assert!(buffer[..size] == data);

        if size > 0 {
            let result = lz4::decompress(&mut output[1..], &block);
            assert_eq!(result, Err(Error::NoRoom));
            let cut = lz4::decompress(&mut output, &block[..block.len() - 1]);
            assert_ne!(cut, Ok(size));
        }
    }
}

#[test]
fn output_does_not_overwrite_the_input() {
    let block = compress(&[7; 1000]);
    let mut buffer = [0; 1000];
    let start = buffer.len() - block.len();
    buffer[start..].copy_from_slice(&block);
    let result = lz4::decompress_in_place(&mut buffer, start..1000);
    assert_eq!(result, Err(Error::NoRoom));
}

#[test]
fn rejects_bad_offsets() {
    let mut output = [0; 32];
    // One literal, and a match that begins two bytes before the end or at the end.
    for offset in [0, 2] {
        let block = [0x10, b'a', offset, 0, 0x00];
        assert_eq!(lz4::decompress(&mut output, &block), Err(Error::Corrupted));
    }
    assert_eq!(lz4::decompress(&mut output, &[]), Err(Error::Corrupted));
    let block = [0x10, b'a', 1, 0, 0x00];
    assert_eq!(lz4::decompress(&mut output, &block), Ok(5));
    assert_eq!(output[..5], *b"aaaaa");
}

#[test]
fn damage_is_no_problem() {
    let mut random = TinyMt::from_seed(2);
    let data = common::random_data(&mut random, 3000);
    let block = compress(&data);
    let mut output = vec![0; 4000];
    for _ in 0..5000 {
        let mut block = block.clone();
        for _ in 0..=random.next_u32() % 3 {
            let index = random.next_u32() as usize % block.len();
            block[index] = random.next_u32() as u8;
        }
        if let Ok(size) = lz4::decompress(&mut output, &block) {
            assert!(size <= output.len());
        }
        let size = block.len();
        let _ = lz4::decompress_in_place(&mut block, 0..size);
    }
}

fn frame(blocks: &[(&[u8], bool)]) -> Vec<u8> {
    let mut frame = vec![0x04, 0x22, 0x4D, 0x18, 0x60, 0x40, 0x82];
    for (block, is_raw) in blocks {
        let header = block.len() as u32 | u32::from(*is_raw) << 31;
        frame.extend(header.to_le_bytes());
        frame.extend(*block);
    }
    frame.extend([0; 4]);
    frame
}

#[test]
fn decompresses_frames() {
    let mut random = TinyMt::from_seed(3);
    let mut work = Box::new([0; FRAME_BLOCK_SIZE]);
    let data = common::random_data(&mut random, 2 * FRAME_BLOCK_SIZE + 5000);
    let (first, rest) = data.split_at(FRAME_BLOCK_SIZE);
    let (second, third) = rest.split_at(FRAME_BLOCK_SIZE);
    let frame = frame(&[
        (&compress(first), false),
        (second, true),
        (&compress(third), false),
    ]);

    let mut buffer = vec![0; data.len() + 32];
    let start = buffer.len() - frame.len();
    buffer[start..].copy_from_slice(&frame);
    let result = lz4::decompress_frame_in_place(&mut buffer, start, &mut work);
    assert_eq!(result, Ok(data.len()));
    assert!(buffer[..data.len()] == data);

    let mut check = |frame: &[u8], error| {
        let mut buffer = vec![0; data.len() + 32];
        let start = buffer.len() - frame.len();
        buffer[start..].copy_from_slice(frame);
        let result = lz4::decompress_frame_in_place(&mut buffer, start, &mut work);
        assert_eq!(result, Err(error));
        assert!(buffer.iter().all(|byte| *byte == 0));
    };
    check(&[&frame[..], &[0]].concat(), Error::Corrupted);
    check(&frame[..frame.len() - 4], Error::Corrupted);
    check(&frame[1..], Error::UnknownFormat);
}
