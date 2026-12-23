// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_exo_se::{AesBlock, Sha256Hash};
use bytemuck::{Pod, Zeroable};

use crate::key_generation;

#[doc(alias = "Package2SizeMax")]
pub const PACKAGE2_SIZE_MAX: usize = (8 << 20) - (16 << 10);
#[doc(alias = "PayloadAlignment")]
pub const PAYLOAD_ALIGNMENT: u32 = 4;
#[doc(alias = "PayloadCount")]
pub const PAYLOAD_COUNT: usize = 3;

#[doc(alias = "CurrentBootloaderVersion")]
pub const BOOTLOADER_VERSION: u8 = 0x19;

/// The part of the header with a signature.
///
/// It is encrypted. The first 16 bytes stay readable, as they are the counter
/// for the decryption. They also hide the size and the key generation.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct Package2Meta {
    size: u32,
    key_generation: u8,
    header_iv_remainder: [u8; 11],
    pub payload_ivs: [AesBlock; PAYLOAD_COUNT],
    pub padding_40: [u8; 0x10],
    pub magic: [u8; 4],
    pub entrypoint: u32,
    pub padding_58: [u8; 4],
    pub package2_version: u8,
    pub bootloader_version: u8,
    pub padding_5e: [u8; 2],
    pub payload_sizes: [u32; PAYLOAD_COUNT],
    pub padding_6c: [u8; 4],
    pub payload_offsets: [u32; PAYLOAD_COUNT],
    pub padding_7c: [u8; 4],
    pub payload_hashes: [Sha256Hash; PAYLOAD_COUNT],
    pub padding_e0: [u8; 0x20],
}

const _: () = {
    assert!(size_of::<Package2Meta>() == 0x100);
    assert!(core::mem::offset_of!(Package2Meta, magic) == 0x50);
    assert!(core::mem::offset_of!(Package2Meta, payload_offsets) == 0x70);
    assert!(core::mem::offset_of!(Package2Meta, payload_hashes) == 0x80);
};

impl Package2Meta {
    pub const MAGIC: [u8; 4] = *b"PK21";

    /// Returns the bytes that are both the counter for the decryption and the
    /// place of the size and the key generation.
    pub fn header_iv(&self) -> AesBlock {
        *bytemuck::bytes_of(self).first_chunk().unwrap()
    }

    /// Creates a header that has only this counter.
    pub fn with_header_iv(iv: AesBlock) -> Self {
        let mut meta = Self::zeroed();
        bytemuck::bytes_of_mut(&mut meta)[..iv.len()].copy_from_slice(&iv);
        meta
    }

    #[doc(alias = "GetKeyGeneration")]
    pub const fn key_generation(&self) -> u8 {
        let remainder = &self.header_iv_remainder;
        (self.key_generation ^ remainder[1] ^ remainder[2]).saturating_sub(1)
    }

    /// Returns the size with the header.
    #[doc(alias = "GetSize")]
    pub const fn size(&self) -> u32 {
        let [_, _, _, a, b, c, d, e, f, g, h] = self.header_iv_remainder;
        self.size ^ u32::from_le_bytes([a, b, c, d]) ^ u32::from_le_bytes([e, f, g, h])
    }

    /// Returns true if the program can use the parts and nothing in the header
    /// contradicts itself.
    #[doc(alias = "VerifyPackage2Meta")]
    pub fn is_valid(&self) -> bool {
        let size = self.size() as usize;
        let payloads = || self.payload_offsets.into_iter().zip(self.payload_sizes);
        let is_aligned = |value: u32| value.is_multiple_of(PAYLOAD_ALIGNMENT);

        let is_size_valid = size > size_of::<Package2Header>() && size <= PACKAGE2_SIZE_MAX;
        if !is_size_valid
            || !key_generation::is_valid(self.key_generation().into())
            || self.magic != Self::MAGIC
            || !is_aligned(self.entrypoint)
            || !self.payload_sizes.into_iter().all(is_aligned)
        {
            return false;
        }

        let payload_size: u64 = self.payload_sizes.into_iter().map(u64::from).sum();
        if size as u64 != size_of::<Package2Header>() as u64 + payload_size
            || payloads().any(|(offset, size)| offset.checked_add(size).is_none())
        {
            return false;
        }

        let has_overlap = payloads().enumerate().any(|(index, first)| {
            let mut others = payloads().skip(index + 1);
            others.any(|second| has_overlap(first, second))
        });
        !has_overlap
            && payloads()
                .any(|(offset, size)| offset <= self.entrypoint && self.entrypoint < offset + size)
    }

    /// Returns true if this boot loader is new enough for the package.
    ///
    /// The version of the package itself does not matter, as old system versions
    /// may run here. Nintendo's code refuses them.
    #[doc(alias = "VerifyPackage2Version")]
    pub const fn is_version_valid(&self) -> bool {
        self.bootloader_version <= BOOTLOADER_VERSION
    }
}

/// An empty payload overlaps with another one if it starts in it.
const fn has_overlap(first: (u32, u32), second: (u32, u32)) -> bool {
    if first.0 <= second.0 {
        second.0 < first.0 + first.1
    } else {
        first.0 < second.0 + second.1
    }
}

/// The start of a package 2, which has the kernel and the first processes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct Package2Header {
    pub signature: [u8; 0x100],
    pub meta: Package2Meta,
}

const _: () = assert!(size_of::<Package2Header>() == 0x200);

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> Package2Meta {
        let mut iv = *b"\0\0\0\0\0example iv.";
        iv[4] = 6 ^ iv[6] ^ iv[7];
        let size = 0x200 + 0x1000 + 0x2004;
        let word =
            |index| u32::from_le_bytes([iv[index], iv[index + 1], iv[index + 2], iv[index + 3]]);
        let hidden = size ^ word(8) ^ word(12);
        iv[..4].copy_from_slice(&hidden.to_le_bytes());
        Package2Meta {
            magic: Package2Meta::MAGIC,
            entrypoint: 0x6_0000,
            payload_sizes: [0x1000, 0x2004, 0],
            payload_offsets: [0x6_0000, 0x10_0000, 0],
            ..Package2Meta::with_header_iv(iv)
        }
    }

    #[test]
    fn reads_the_hidden_values() {
        assert_eq!(meta().size(), 0x3204);
        assert_eq!(meta().key_generation(), 5);
        let mut old = Package2Meta::zeroed();
        assert_eq!(old.key_generation(), 0);
        old.key_generation = 1;
        assert_eq!(old.key_generation(), 0);
    }

    #[test]
    fn checks_the_header() {
        assert!(meta().is_valid());
        let check = |change: fn(&mut Package2Meta)| {
            let mut meta = meta();
            change(&mut meta);
            meta.is_valid()
        };
        assert!(!check(|meta| meta.magic[3] = b'2'));
        assert!(!check(|meta| meta.size ^= 4));
        assert!(!check(|meta| meta.key_generation ^= 0x80));
        assert!(!check(|meta| meta.entrypoint += 2));
        assert!(!check(|meta| meta.entrypoint = 0x6_1000));
        assert!(check(|meta| meta.entrypoint = 0x6_0FFC));
        assert!(!check(|meta| meta.payload_sizes = [0x1002, 0x2002, 0]));
        assert!(!check(|meta| meta.payload_offsets[1] = 0x6_0FFC));
        assert!(!check(|meta| meta.payload_offsets[1] = 0x5_F000));
        assert!(!check(|meta| meta.payload_offsets[1] = 0xFFFF_F000));
        // An empty payload in another one.
        assert!(!check(|meta| meta.payload_offsets[2] = 0x6_0000));
        assert!(check(|meta| meta.payload_offsets[2] = 0x6_1000));
    }

    #[test]
    fn sizes_have_limits() {
        let with_size = |size: u32| {
            let mut meta = meta();
            meta.size ^= meta.size() ^ size;
            meta.payload_sizes = [size.wrapping_sub(0x200), 0, 0];
            meta.payload_offsets = [0x6_0000, 0, 0];
            meta.is_valid()
        };
        assert!(!with_size(0x1FC) && !with_size(0x200));
        assert!(with_size(0x204) && with_size(0x7F_C000));
        assert!(!with_size(0x7F_C004));
    }

    #[test]
    fn checks_versions() {
        let mut meta = meta();
        meta.bootloader_version = BOOTLOADER_VERSION;
        assert!(meta.is_version_valid());
        meta.bootloader_version += 1;
        assert!(!meta.is_version_valid());
    }
}
