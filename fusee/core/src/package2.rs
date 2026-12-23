// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Package 2 of the installed system.

use ams_exo_boot::{PACKAGE2_SIZE_MAX, Package2Header, Package2Meta, key_generation, key_slots};
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_se::{AesBlock, KeySize, Output, SecurityEngine};
use ams_exo_soc::DmaMemory;
use ams_reg::Registers;

use crate::keys::{KeySources, Keys};
use crate::{Error, Result};

/// The place of the header in the partition. The settings for the boot come
/// before it.
#[doc(alias = "StorageLayout")]
pub const OFFSET: u32 = 0x4000;
pub const BOOT_CONFIG_SIZE: usize = 0x4000;
/// Reads are in units of this size.
pub const PAGE_SIZE: usize = 0x4000;

/// Returns the size from a header that is still encrypted.
pub fn encrypted_size(header: &Package2Header) -> Result<usize> {
    let size = header.meta.size() as usize;
    if !(size_of::<Package2Header>()..=PACKAGE2_SIZE_MAX).contains(&size) {
        return Err(Error::InvalidPackage2);
    }
    Ok(size)
}

/// Decrypts a package in place and returns its header and the payloads.
#[doc(alias = "DecryptPackage2")]
pub fn decrypt<'a, R: Registers<SecurityEngineBlock>, M: DmaMemory>(
    package: &'a mut [u8],
    engine: &mut SecurityEngine<R, M>,
    keys: &Keys,
    sources: &KeySources,
) -> Result<(Package2Header, &'a [u8])> {
    let (header_bytes, payloads) = package
        .split_at_mut_checked(size_of::<Package2Header>())
        .ok_or(Error::InvalidPackage2)?;
    let header: Package2Header = bytemuck::pod_read_unaligned(header_bytes);
    let generation = header.meta.key_generation().into();
    if !key_generation::is_valid(generation) {
        return Err(Error::InvalidPackage2);
    }
    let mut decrypt = |data: &mut [u8], counter: &AesBlock| {
        let slot = key_slots::TEMPORARY;
        let master = keys.load_master_key(engine, generation)?;
        engine.set_encrypted_aes_key(slot, master, KeySize::Bits128, &sources.package2_key);
        engine.aes128_ctr(slot, Output::InPlace(data), counter);
        engine.clear_aes_key_slot(slot);
        Ok(())
    };

    // The first bytes are the counter, which stays readable.
    let counter = header.meta.header_iv();
    let meta = &mut header_bytes[size_of_val(&header.signature)..];
    decrypt(meta, &counter)?;
    meta[..counter.len()].copy_from_slice(&counter);
    let header: Package2Header = bytemuck::pod_read_unaligned(header_bytes);
    if !header.meta.is_valid() {
        return Err(Error::InvalidPackage2);
    }

    let mut rest = &mut *payloads;
    let Package2Meta {
        payload_sizes,
        payload_ivs,
        ..
    } = &header.meta;
    for (size, counter) in payload_sizes.iter().zip(payload_ivs) {
        let payload = rest
            .split_off_mut(..*size as usize)
            .ok_or(Error::InvalidPackage2)?;
        if !payload.is_empty() {
            decrypt(payload, counter)?;
        }
    }
    Ok((header, payloads))
}

#[cfg(test)]
mod tests {
    use std::vec;
    use std::vec::Vec;

    use ams_crypto::{Aes128, Ctr};
    use bytemuck::Zeroable;

    use super::*;
    use crate::testing::{TestConsole, decrypt as decrypt_block};

    const PAYLOADS: [&[u8]; 3] = [&[0x11; 0x1234], b"some more bytes.", b""];

    /// Encrypts a package with the master key of a generation.
    fn package(console: &TestConsole, generation: usize, meta: Package2Meta) -> Vec<u8> {
        let master_key = &console.master_keys[generation];
        let key = decrypt_block(master_key, &console.sources.package2_key);
        let crypt = |counter: &AesBlock, data: &mut [u8]| {
            Ctr::new(Aes128::new(&key), counter).apply(data);
        };
        let counter = meta.header_iv();
        let mut package = vec![0x99; 0x100];
        let start = package.len();
        package.extend(bytemuck::bytes_of(&meta));
        crypt(&counter, &mut package[start..]);
        package[start..][..16].copy_from_slice(&counter);
        for (payload, counter) in PAYLOADS.iter().zip(&meta.payload_ivs) {
            let start = package.len();
            package.extend_from_slice(payload);
            crypt(counter, &mut package[start..]);
        }
        package
    }

    fn meta(generation: usize) -> Package2Meta {
        let sizes = PAYLOADS.map(|payload| payload.len() as u32);
        let mut counter = [0; 16];
        counter[..4].copy_from_slice(&(0x200 + sizes.iter().sum::<u32>()).to_le_bytes());
        counter[4] = generation as u8 + 1;
        let mut meta = Package2Meta::with_header_iv(counter);
        meta.magic = Package2Meta::MAGIC;
        meta.entrypoint = 0x6_0000;
        meta.payload_sizes = sizes;
        meta.payload_offsets = [0x6_0000, 0x8_0000, 0];
        meta.payload_ivs = [[1; 16], [2; 16], [3; 16]];
        meta
    }

    #[test]
    fn decrypts_packages_of_all_generations() {
        for generation in [0, 7, key_generation::CURRENT] {
            let mut console = TestConsole::erista();
            let keys = console.derive().unwrap();
            let mut package = package(&console, generation, meta(generation));
            let header = bytemuck::pod_read_unaligned(&package[..0x200]);
            assert_eq!(encrypted_size(&header), Ok(package.len()));
            // The storage has more bytes after the package.
            package.resize(PAGE_SIZE, 0xEE);
            let sources = console.sources;
            let result = decrypt(&mut package, &mut console.engine, &keys, &sources);
            let (header, payloads) = result.unwrap();
            assert_eq!(header.meta, meta(generation));
            assert!(payloads.starts_with(&PAYLOADS.concat()));
            let slot = console.model.aes_slot(key_slots::TEMPORARY.index());
            assert_eq!(slot.key, [0; 32]);
        }
    }

    #[test]
    fn refuses_damaged_packages() {
        let mut console = TestConsole::erista();
        let keys = console.derive().unwrap();
        let sources = console.sources;
        let good = package(&console, 3, meta(3));
        let mut check = |package: &[u8]| {
            let mut package = package.to_vec();
            let result = decrypt(&mut package, &mut console.engine, &keys, &sources);
            result.map(|_| ())
        };
        assert_eq!(check(&good), Ok(()));
        let error = Err(Error::InvalidPackage2);
        assert_eq!(check(&good[..0x1FF]), error);
        assert_eq!(check(&good[..good.len() - 1]), error);
        // The size, the key generation, the magic number and a payload size.
        for offset in [0x100, 0x104, 0x150, 0x164] {
            let mut damaged = good.clone();
            damaged[offset] ^= 0x80;
            assert_eq!(check(&damaged), error, "{offset:#x}");
        }
    }

    #[test]
    fn checks_the_size_before_the_rest() {
        let header = |size: u32| {
            let mut counter = [0; 16];
            counter[..4].copy_from_slice(&size.to_le_bytes());
            Package2Header {
                signature: [0; 0x100],
                meta: Package2Meta::with_header_iv(counter),
            }
        };
        let error = Err(Error::InvalidPackage2);
        assert_eq!(encrypted_size(&header(0x1FF)), error);
        assert_eq!(encrypted_size(&header(0x7F_C000)), Ok(0x7F_C000));
        assert_eq!(encrypted_size(&header(0x7F_C001)), error);
        assert_eq!(encrypted_size(&Package2Header::zeroed()), error);
    }
}
