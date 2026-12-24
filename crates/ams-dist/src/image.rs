// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The boot images, which upstream makes with Python scripts.

use ams_crypto::sha256;
use ams_pack::fields::{get_u32, put_u32, put_u64, u32_of};
use ams_pack::{Error, Result};

/// Where the overlays of the fusee program start, and their size.
const OVERLAYS: usize = 0x2B000;
const OVERLAY_SIZE: usize = 0x14000;
/// A fusee program with room for its three overlays.
pub const FUSEE_PROGRAM_SIZE: usize = OVERLAYS + 3 * OVERLAY_SIZE;
/// The part of the first overlay that is loaded from `fusee.bin`.
const FIRST_OVERLAY_SIZE: usize = 0x11000;
const PAGE: usize = 0x1000;

fn overlay(program: &[u8], index: usize) -> Result<&[u8]> {
    let start = OVERLAYS + OVERLAY_SIZE * index;
    program
        .get(start..start + OVERLAY_SIZE)
        .ok_or_else(|| Error::new("the fusee program is too short for its overlays"))
}

/// The two memory training overlays of the fusee program, with the last word of
/// each replaced by the start of the hash of the rest.
pub(crate) fn training_overlays(program: &[u8]) -> Result<[Vec<u8>; 2]> {
    let checked = |index| {
        let mut data = overlay(program, index)?.to_vec();
        let end = data.len() - 4;
        let hash = sha256(&data[..end]);
        data[end..].copy_from_slice(&hash[..4]);
        Ok::<_, Error>(data)
    };
    Ok([checked(1)?, checked(2)?])
}

/// What the fusee loader stub carries, like `lz4_compress.py` before packing:
/// the program, the hashes of the training overlays and the first overlay.
pub fn fusee_payload(program: &[u8]) -> Result<Vec<u8>> {
    let first = &overlay(program, 0)?[..FIRST_OVERLAY_SIZE];
    let [erista, mariko] = training_overlays(program)?;
    let mut out = program[..OVERLAYS - 8].to_vec();
    out.extend_from_slice(&erista[erista.len() - 4..]);
    out.extend_from_slice(&mariko[mariko.len() - 4..]);
    out.extend_from_slice(first);
    Ok(out)
}

/// `program.lz4` of fusee.
pub fn fusee_lz4(program: &[u8]) -> Result<Vec<u8>> {
    Ok(lz4_flex::block::compress(&fusee_payload(program)?))
}

/// The boot code and the program of the secure monitor, which its linker script
/// describes in the first 0x40 bytes.
pub fn exosphere_parts(binary: &[u8]) -> Result<(&[u8], &[u8])> {
    let bad = || Error::new("not an exosphere program binary");
    let header = binary.get(..0x40).ok_or_else(bad)?;
    let words: Vec<u64> = header
        .as_chunks()
        .0
        .iter()
        .map(|&word| u64::from_le_bytes(word))
        .collect();
    let magic = [words[0], words[1], words[6], words[7]];
    if magic != [0xAAAA, 0xBBBB, 0xCCCC, 0xDDDD].map(|word| word * 0x0001_0001_0001_0001) {
        return Err(bad());
    }
    let data = &binary[0x40..];
    let [start, boot_start, boot_end, program] = [words[2], words[3], words[4], words[5]];
    let relative = |address: u64| {
        address
            .checked_sub(start)
            .map(|offset| usize::try_from(offset).map_or(data.len(), |o| o.min(data.len())))
            .ok_or_else(bad)
    };
    // The end of the boot code is its size, as in `split_program.py`. Both are
    // the same because the boot code is at the start.
    let size = boot_end.checked_sub(boot_start).ok_or_else(bad)?;
    let size = usize::try_from(size).map_or(data.len(), |s| s.min(data.len()));
    let from = relative(boot_start)?;
    Ok((&data[from..size.max(from)], &data[relative(program)?..]))
}

/// `boot_code.lz4` and `program.lz4` of exosphere.
pub fn split_exosphere(binary: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    let (boot_code, program) = exosphere_parts(binary)?;
    Ok((
        lz4_flex::block::compress(boot_code),
        lz4_flex::block::compress(program),
    ))
}

/// `exosphere.bin`: the loader stub with its end marker.
pub fn exosphere(loader_stub: &[u8]) -> Vec<u8> {
    [loader_stub, b"LENY"].concat()
}

/// `mesosphere.bin`, like `build_mesosphere.py`: the kernel with its zeroed
/// memory, the initial processes and the kernel loader, each on its own pages.
pub fn mesosphere(kernel_loader: &[u8], kernel: &[u8], kips: &[&[u8]]) -> Result<Vec<u8>> {
    // The system version that the kernel is told to be on.
    const TARGET_FIRMWARE: u32 = 17 << 24;
    let bad = || Error::new("not a mesosphere kernel binary");
    if kernel.get(4..8) != Some(b"MSS1") {
        return Err(bad());
    }
    let metadata = get_u32(kernel, 8)? as usize;
    if metadata
        .checked_add(0x40)
        .is_none_or(|end| end > kernel.len())
    {
        return Err(bad());
    }
    // These count from the fourth word of the metadata.
    let absolute =
        |offset| Ok::<_, Error>(get_u32(kernel, metadata + offset)? as usize + metadata + 0x14);
    let (bss_start, bss_end, end) = (absolute(0x2C)?, absolute(0x30)?, absolute(0x34)?);
    if bss_end < bss_start || bss_end != end || kernel.len() > end || end > 0x1000_0000 {
        return Err(bad());
    }
    let mut out = kernel.to_vec();
    out.resize(end, 0);

    let mut initial = Vec::new();
    if !kips.is_empty() {
        let size: usize = kips.iter().map(|kip| kip.len()).sum();
        initial.extend_from_slice(b"INI1");
        for value in [size + 0x10, kips.len(), 0] {
            initial.extend(u32_of(value)?.to_le_bytes());
        }
        for kip in kips {
            if !kip.starts_with(b"KIP1") {
                return Err(Error::new("an initial process is not a KIP1 file"));
            }
            initial.extend_from_slice(kip);
        }
    }
    let initial_offset = end.next_multiple_of(PAGE);
    let gap = if initial.is_empty() { PAGE } else { 0 };
    let loader_offset = (initial_offset + initial.len()).next_multiple_of(PAGE) + gap;
    put_u64(&mut out, metadata, (initial_offset - metadata) as u64);
    put_u64(
        &mut out,
        metadata + 8,
        (loader_offset - (metadata + 8)) as u64,
    );
    put_u32(&mut out, metadata + 0x10, TARGET_FIRMWARE);

    out.resize(initial_offset, 0);
    out.extend_from_slice(&initial);
    out.resize(loader_offset, 0);
    out.extend_from_slice(kernel_loader);
    out.resize(out.len().next_multiple_of(PAGE) + PAGE, 0);
    Ok(out)
}
