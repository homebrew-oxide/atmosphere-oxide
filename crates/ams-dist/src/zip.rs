// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! ZIP archives like `zip -r` makes them: folders have entries of their own.

use ams_pack::fields::u32_of;
use ams_pack::{Error, Result};
use miniz_oxide::deflate::compress_to_vec;

const LOCAL_HEADER: u32 = 0x0403_4B50;
const CENTRAL_HEADER: u32 = 0x0201_4B50;
const END: u32 = 0x0605_4B50;
const DEFLATE: u16 = 8;
const STORE: u16 = 0;
/// The first day that the format can write, so that archives of the same files
/// are the same.
const DATE: u16 = 1 << 5 | 1;
/// Made on Unix, which gives the permissions below.
const MADE_BY: u16 = 3 << 8 | 20;

fn crc32(data: &[u8]) -> u32 {
    let table: [u32; 256] = std::array::from_fn(|byte| {
        (0..8).fold(byte as u32, |value, _| {
            (value >> 1) ^ (0xEDB8_8320 * (value & 1))
        })
    });
    !data.iter().fold(!0, |crc, &byte| {
        (crc >> 8) ^ table[usize::from(crc as u8 ^ byte)]
    })
}

/// Packs files, as (path, content). The path of a folder ends with `/` and has
/// no content. `level` is that of `zip`, from 1 to 9.
pub fn build(entries: &[(String, Vec<u8>)], level: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (path, data) in entries {
        let offset = u32_of(out.len())?;
        let packed = compress_to_vec(data, level);
        let (method, packed) = if packed.len() < data.len() {
            (DEFLATE, packed.as_slice())
        } else {
            (STORE, data.as_slice())
        };
        let mut fields = Vec::new();
        // Version to extract, flags (names are UTF-8), method, time and date.
        for value in [20, 1 << 11, method, 0, DATE] {
            fields.extend(value.to_le_bytes());
        }
        for value in [crc32(data), u32_of(packed.len())?, u32_of(data.len())?] {
            fields.extend(value.to_le_bytes());
        }
        let name_size = u16::try_from(path.len()).map_err(|_| Error::new("a long path"))?;
        fields.extend(name_size.to_le_bytes());
        fields.extend(0u16.to_le_bytes());

        out.extend(LOCAL_HEADER.to_le_bytes());
        out.extend_from_slice(&fields);
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(packed);

        central.extend(CENTRAL_HEADER.to_le_bytes());
        central.extend(MADE_BY.to_le_bytes());
        central.extend_from_slice(&fields);
        // No comment, the first disk, no internal attributes.
        central.extend([0; 6]);
        let mode: u32 = if path.ends_with('/') {
            0o40755 << 16 | 0x10
        } else {
            0o100644 << 16
        };
        central.extend(mode.to_le_bytes());
        central.extend(offset.to_le_bytes());
        central.extend_from_slice(path.as_bytes());
    }
    let count = u16::try_from(entries.len()).map_err(|_| Error::new("too many files"))?;
    let central_offset = u32_of(out.len())?;
    out.extend_from_slice(&central);
    out.extend(END.to_le_bytes());
    out.extend([0; 4]);
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(u32_of(central.len())?.to_le_bytes());
    out.extend(central_offset.to_le_bytes());
    out.extend([0; 2]);
    Ok(out)
}
