// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! NRO, the format of the homebrew applications.

use ams_pack::fields::{put_u32, put_u64, u32_of};
use ams_pack::{Error, Result, elf::Elf};

const PAGE: u32 = 0x1000;
const NACP_SIZE: usize = 0x4000;
const ASSET_HEADER: usize = 0x38;

/// What the menu of homebrew shows.
#[derive(Clone, Copy, Debug)]
pub struct Control<'a> {
    pub title: &'a str,
    pub author: &'a str,
    pub version: &'a str,
}

/// What comes behind the program. Empty parts are not there.
#[derive(Clone, Copy, Debug, Default)]
pub struct Assets<'a> {
    /// A JPEG image with 256 x 256 pixels.
    pub icon: &'a [u8],
    pub control: Option<Control<'a>>,
    /// A RomFS image.
    pub romfs: &'a [u8],
}

/// The `control.nacp` of `nacptool --create`.
fn nacp(control: &Control<'_>) -> Vec<u8> {
    let mut out = vec![0; NACP_SIZE];
    let mut put = |offset: usize, size: usize, text: &str| {
        let length = text.len().min(size - 1);
        out[offset..offset + length].copy_from_slice(&text.as_bytes()[..length]);
    };
    // The same name in the twelve languages that the tool knows.
    for language in 0..12 {
        put(language * 0x300, 0x200, control.title);
        put(language * 0x300 + 0x200, 0x100, control.author);
    }
    put(0x3060, 0x10, control.version);
    // The other values that the tool sets.
    out[0x3025] = 1;
    put_u32(&mut out, 0x302C, 0x0BFF);
    out[0x3036] = 1;
    // Age ratings.
    out[0x3040..0x3060].fill(0xFF);
    for (index, age) in [
        (0, 12),
        (3, 10),
        (5, 12),
        (6, 12),
        (7, 12),
        (8, 12),
        (9, 12),
        (10, 13),
        (11, 13),
    ] {
        out[0x3040 + index] = age;
    }
    put_u32(&mut out, 0x3080, 0x03E0_0000);
    put_u32(&mut out, 0x3088, 0x0018_0000);
    put_u32(&mut out, 0x30F0, 0x0102);
    out
}

/// Packs a program like `elf2nro`.
pub fn from_elf(elf: &[u8], assets: &Assets<'_>) -> Result<Vec<u8>> {
    let elf = Elf::parse(elf)?;
    let program = elf.program()?;
    let mut out = Vec::new();
    let mut segments = [(0, 0); 3];
    for ((address, data), segment) in program.segments.into_iter().zip(&mut segments) {
        if address as usize != out.len() {
            return Err(Error::new("the segments do not follow each other"));
        }
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(PAGE as usize), 0);
        *segment = (address, u32_of(out.len())? - address);
    }
    if segments[0].1 < 0x80 {
        return Err(Error::new("the code is too short for the header"));
    }
    out[0x10..0x80].fill(0);
    out[0x10..0x14].copy_from_slice(b"NRO0");
    let size = u32_of(out.len())?;
    put_u32(&mut out, 0x18, size);
    for (index, (offset, size)) in segments.into_iter().enumerate() {
        put_u32(&mut out, 0x20 + index * 8, offset);
        put_u32(&mut out, 0x24 + index * 8, size);
    }
    let bss = program
        .memory_end
        .next_multiple_of(PAGE)
        .saturating_sub(size);
    put_u32(&mut out, 0x38, bss);
    if let Some(id) = elf.build_id() {
        let size = id.len().min(0x20);
        out[0x40..0x40 + size].copy_from_slice(&id[..size]);
    }

    let nacp = assets.control.as_ref().map(nacp).unwrap_or_default();
    let parts = [
        (0x08, assets.icon),
        (0x18, nacp.as_slice()),
        (0x28, assets.romfs),
    ];
    if parts.iter().any(|(_, part)| !part.is_empty()) {
        let mut header = [0; ASSET_HEADER];
        header[..4].copy_from_slice(b"ASET");
        let mut offset = ASSET_HEADER as u64;
        for (at, part) in parts {
            if !part.is_empty() {
                put_u64(&mut header, at, offset);
                put_u64(&mut header, at + 8, part.len() as u64);
                offset += part.len() as u64;
            }
        }
        out.extend_from_slice(&header);
        for (_, part) in parts {
            out.extend_from_slice(part);
        }
    }
    Ok(out)
}
