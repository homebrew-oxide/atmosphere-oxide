// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The checks of modules.

use alloc::boxed::Box;
use alloc::vec;

use ams_compression::lz4;
use ams_crypto::Digest;
use ams_os::{MEMORY_PAGE_SIZE, target_firmware};
use ams_results::{Error, Result, ro};
use ams_ro::{AdditionalNroHeader, ModuleId, NroFlags, NroHeader};
use ams_sf::TargetFirmware;

use crate::Sha256;

/// Decompressed data goes to this offset first, so that it cannot overtake the compressed data.
const DECOMPRESSION_OFFSET: usize = 0xC00;

fn ensure(condition: bool, error: Error) -> Result {
    condition.then_some(()).ok_or(error)
}

fn check_header(header: &NroHeader, file_size: usize, bss_size: usize) -> Result {
    ensure(header.magic == NroHeader::MAGIC, ro::INVALID_NRO)?;
    for size in [
        header.text_size,
        header.ro_size,
        header.rw_size,
        header.bss_size,
    ] {
        let is_aligned = (size as usize).is_multiple_of(MEMORY_PAGE_SIZE);
        ensure(is_aligned, ro::INVALID_NRO)?;
    }
    ensure(header.size as usize == file_size, ro::INVALID_NRO)?;

    let rw_end = u64::from(header.rw_offset) + u64::from(header.rw_size);
    if header.flags.contains(NroFlags::COMPRESS) {
        let size = rw_end + u64::from(header.bss_size);
        ensure(size == (file_size + bss_size) as u64, ro::INVALID_BSS_SIZE)?;
    } else {
        let error = match target_firmware() >= TargetFirmware::V23_0_0 {
            true => ro::INVALID_BSS_SIZE,
            false => ro::INVALID_NRO,
        };
        ensure(header.bss_size as usize == bss_size, error)?;
    }

    let ends_at =
        |offset: u32, size: u32, end: u32| u64::from(offset) + u64::from(size) == u64::from(end);
    let is_contiguous = header.text_offset == 0
        && ends_at(header.text_offset, header.text_size, header.ro_offset)
        && ends_at(header.ro_offset, header.ro_size, header.rw_offset);
    ensure(is_contiguous, ro::INVALID_NRO)?;
    ensure(
        header.flags.contains(NroFlags::COMPRESS) || rw_end == file_size as u64,
        ro::INVALID_NRO,
    )
}

fn check_additional_header(header: &NroHeader, additional: &AdditionalNroHeader) -> Result {
    const OFFSET: u32 = size_of::<NroHeader>() as u32;

    let compressed_size = additional.compressed_size as usize;
    let is_valid = header.flags.contains(NroFlags::ALIGNED_HEADER)
        && header.additional_header_offset == OFFSET
        && additional.magic == AdditionalNroHeader::MAGIC
        && additional.hash_size as usize == size_of_val(&additional.hash)
        && additional.hash_offset == 0xE0
        && u64::from(header.rw_offset) + u64::from(header.rw_size) > u64::from(header.size)
        && compressed_size >= MEMORY_PAGE_SIZE
        && compressed_size.next_multiple_of(MEMORY_PAGE_SIZE) == header.size as usize;
    ensure(is_valid, ro::INVALID_NRO)
}

/// Decompresses everything after the first page of a module, whose header is valid.
#[doc(alias = "DecompressNro")]
fn decompress(module: &mut [u8], header: &NroHeader, additional: &AdditionalNroHeader) -> Result {
    let work = vec![0; lz4::FRAME_BLOCK_SIZE].into_boxed_slice();
    let mut work: Box<[u8; _]> = work.try_into().expect("the size is the same");

    let input = MEMORY_PAGE_SIZE..additional.compressed_size as usize;
    let input_start = module.len() - input.len();
    module.copy_within(input, input_start);
    let buffer = &mut module[DECOMPRESSION_OFFSET..];
    let size =
        lz4::decompress_frame_in_place(buffer, input_start - DECOMPRESSION_OFFSET, &mut work)
            .map_err(|_| ro::INVALID_NRO)?;

    let rw_end = header.rw_offset as usize + header.rw_size as usize;
    if size != rw_end - MEMORY_PAGE_SIZE {
        buffer.fill(0);
        return Err(ro::INVALID_NRO);
    }
    buffer.copy_within(..size, MEMORY_PAGE_SIZE - DECOMPRESSION_OFFSET);
    module[DECOMPRESSION_OFFSET..MEMORY_PAGE_SIZE].fill(0);
    module[rw_end..].fill(0);

    if Sha256::digest(&module[MEMORY_PAGE_SIZE..rw_end]) != additional.hash {
        module[MEMORY_PAGE_SIZE..].fill(0);
        return Err(ro::INVALID_NRO);
    }
    Ok(())
}

/// Checks a module of a file with this size, which the memory for its variables follows, and
/// decompresses it if necessary.
#[doc(alias = "ValidateNro")]
pub fn prepare(
    module: &mut [u8],
    file_size: usize,
    is_allowed: impl FnOnce(&[u8; 0x20]) -> bool,
    is_loaded: impl FnOnce(&ModuleId) -> bool,
) -> Result<NroHeader> {
    let header: NroHeader = bytemuck::pod_read_unaligned(&module[..size_of::<NroHeader>()]);
    check_header(&header, file_size, module.len() - file_size)?;
    let hash = Sha256::digest(&module[..file_size]);
    ensure(is_allowed(&hash), ro::NOT_AUTHORIZED)?;
    ensure(!is_loaded(&header.module_id), ro::ALREADY_LOADED)?;

    if header.flags.contains(NroFlags::COMPRESS) {
        let additional = &module[size_of::<NroHeader>()..][..size_of::<AdditionalNroHeader>()];
        let additional: AdditionalNroHeader = bytemuck::pod_read_unaligned(additional);
        check_additional_header(&header, &additional)?;
        decompress(module, &header, &additional)?;
    }
    Ok(header)
}
