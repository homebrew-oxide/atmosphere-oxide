// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Programs and files that the tests make up.

use ams_pack_mock::{Segment, elf, noise};

/// The parts of a `package3`, with the names that the command line takes.
pub fn package3_parts() -> Vec<(&'static str, Vec<u8>)> {
    let kip = |seed, size| {
        let mut data = noise(size, seed, 256);
        data[..4].copy_from_slice(b"KIP1");
        data
    };
    vec![
        ("emummc_unpacked.kip", kip(1, 0x8008)),
        ("loader.kip", kip(2, 0x1001)),
        ("ncm.kip", kip(3, 0x2000)),
        ("pm.kip", kip(4, 0x333)),
        ("sm.kip", kip(5, 0x4447)),
        ("boot.kip", kip(6, 0x555)),
        ("spl.kip", kip(7, 0x6660)),
        ("ams_mitm.kip", kip(8, 0x7777)),
        ("fusee-program.bin", noise(0x2B000 + 3 * 0x14000, 9, 256)),
        ("fusee.bin", noise(0x1FFF0, 10, 256)),
        ("exosphere.bin", noise(0xC001, 11, 256)),
        ("warmboot.bin", noise(0x1234, 12, 256)),
        ("mariko_fatal.bin", noise(0x1C000, 13, 256)),
        ("rebootstub.bin", noise(0x801, 14, 256)),
        ("mesosphere.bin", noise(0xA0000, 15, 256)),
        ("tsec_keygen.bin", noise(0x1F00, 16, 256)),
        ("splash.bin", noise(0x3C0000, 17, 256)),
    ]
}

/// A kernel binary whose memory ends `extra` bytes behind the file.
pub fn kernel(size: usize, extra: usize) -> Vec<u8> {
    const METADATA: usize = 0x200;
    let mut out = noise(size, 18, 256);
    out[4..8].copy_from_slice(b"MSS1");
    out[8..12].copy_from_slice(&(METADATA as u32).to_le_bytes());
    let end = size + extra - (METADATA + 0x14);
    for (index, value) in [end - 0x400, end, end].into_iter().enumerate() {
        let at = METADATA + 0x2C + index * 4;
        out[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
    }
    out
}

/// A program whose segments follow each other, as `elf2nro` expects them.
pub fn nro_program() -> Vec<u8> {
    let text = noise(0x345, 24, 256);
    let constants = noise(0x100, 25, 256);
    let variables = noise(0x1100, 26, 256);
    elf(&[
        Segment {
            address: 0,
            data: &text,
            memory_size: text.len() as u64,
        },
        Segment {
            address: 0x1000,
            data: &constants,
            memory_size: constants.len() as u64,
        },
        Segment {
            address: 0x2000,
            data: &variables,
            memory_size: 0x2F00,
        },
    ])
}
