// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! NSO0, the format of the code of a process that the loader starts.

use ams_crypto::sha256;

use crate::Result;
use crate::elf::Elf;
use crate::fields::{put_u32, u32_of};

const HEADER: usize = 0x100;

/// Packs a program like `elf2nso`, which gives no module name.
pub fn from_elf(elf: &[u8], module_name: Option<&str>) -> Result<Vec<u8>> {
    let elf = Elf::parse(elf)?;
    let program = elf.program()?;
    let mut out = vec![0; HEADER];
    out[..4].copy_from_slice(b"NSO0");
    // All segments are compressed and have hashes.
    put_u32(&mut out, 0x0C, 0x3F);

    // Offset and size of the module name. Without one, `elf2nso` writes ones.
    let (mut name_offset, mut name_size) = (1, 1);
    if let Some(name) = module_name {
        name_offset = u32_of(HEADER)?;
        name_size = u32_of(name.len() + 1)?;
        out.extend_from_slice(name.as_bytes());
        out.push(0);
    }
    put_u32(&mut out, 0x1C, name_offset);
    put_u32(&mut out, 0x2C, name_size);

    for (index, (address, data)) in program.segments.into_iter().enumerate() {
        let packed = lz4_flex::block::compress(data);
        let header = 0x10 + index * 0x10;
        let offset = u32_of(out.len())?;
        put_u32(&mut out, header, offset);
        put_u32(&mut out, header + 4, address);
        put_u32(&mut out, header + 8, u32_of(data.len())?);
        put_u32(&mut out, 0x60 + index * 4, u32_of(packed.len())?);
        out[0xA0 + index * 0x20..][..0x20].copy_from_slice(&sha256(data));
        out.extend_from_slice(&packed);
    }
    let (address, data) = program.segments[2];
    put_u32(
        &mut out,
        0x3C,
        program
            .memory_end
            .saturating_sub(address + u32_of(data.len())?),
    );
    if let Some(id) = elf.build_id() {
        let size = id.len().min(0x20);
        out[0x40..0x40 + size].copy_from_slice(&id[..size]);
    }
    Ok(out)
}
