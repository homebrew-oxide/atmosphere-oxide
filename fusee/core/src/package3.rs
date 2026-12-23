// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The file with all parts of the custom firmware.

use core::ops::Range;

use ams_exo_se::Sha256Hash;
use bytemuck::{Pod, Zeroable};

use crate::{Error, Result};

#[doc(alias = "ExternalPackageSize")]
pub const SIZE: usize = 8 << 20;

const KIP_COUNT: usize = 8;

/// Says what is at an offset. Only other tools use it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[doc(alias = "ExternalPackageContentMeta")]
pub struct Content {
    pub offset: u32,
    pub size: u32,
    pub kind: u8,
    pub flags: [u8; 3],
    pub padding: u32,
    pub name: [u8; 0x10],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[doc(alias = "ExternalPackageKipMeta")]
pub struct KipEntry {
    pub program_id: u64,
    /// The place in [`Package3::KIPS`].
    pub offset: u32,
    pub size: u32,
    pub hash: Sha256Hash,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
#[doc(alias = "ExternalPackageHeader")]
pub struct Header {
    pub magic: [u8; 4],
    pub metadata_offset: u32,
    pub flags: u32,
    pub mesosphere_size: u32,
    pub kip_count: u32,
    pub reserved_14: [u32; 3],
    pub legacy_magic: [u8; 4],
    pub total_size: u32,
    pub reserved_28: u32,
    pub content_offset: u32,
    pub content_count: u32,
    pub supported_hos_version: u32,
    pub release_version: u32,
    pub git_revision: u32,
    pub contents: [Content; 30],
    pub emummc: KipEntry,
    pub kips: [KipEntry; KIP_COUNT],
    pub reserved_5b0: [u32; 0x94],
}

const _: () = {
    assert!(size_of::<Content>() == 0x20);
    assert!(size_of::<KipEntry>() == 0x30);
    assert!(size_of::<Header>() == 0x800);
    assert!(core::mem::offset_of!(Header, contents) == 0x40);
    assert!(core::mem::offset_of!(Header, emummc) == 0x400);
};

impl Header {
    pub const MAGIC: [u8; 4] = *b"PK31";
    pub const LEGACY_MAGIC: [u8; 4] = *b"FSS0";
}

/// A package in memory.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "ExternalPackage")]
pub struct Package3<'a> {
    data: &'a [u8; SIZE],
}

impl<'a> Package3<'a> {
    #[doc(alias = "warmboot")]
    pub const WARMBOOT: Range<usize> = 0x800..0x2000;
    #[doc(alias = "tsec_keygen")]
    pub const TSEC_KEYGEN: Range<usize> = 0x2000..0x4000;
    #[doc(alias = "mariko_fatal")]
    pub const MARIKO_FATAL: Range<usize> = 0x4000..0x2_0000;
    #[doc(alias = "ovl_mtc_erista")]
    pub const TRAINING_ERISTA: Range<usize> = 0x2_0000..0x3_4000;
    #[doc(alias = "ovl_mtc_mariko")]
    pub const TRAINING_MARIKO: Range<usize> = 0x3_4000..0x4_8000;
    #[doc(alias = "exosphere")]
    pub const EXOSPHERE: Range<usize> = 0x4_8000..0x5_6000;
    #[doc(alias = "mesosphere")]
    pub const MESOSPHERE: Range<usize> = 0x5_6000..0x10_0000;
    #[doc(alias = "kips")]
    pub const KIPS: Range<usize> = 0x10_0000..0x40_0000;
    #[doc(alias = "splash_screen_fb")]
    pub const SPLASH_SCREEN: Range<usize> = 0x40_0000..0x7C_0000;
    #[doc(alias = "fusee")]
    pub const FUSEE: Range<usize> = 0x7C_0000..0x7E_0000;
    #[doc(alias = "reboot_stub")]
    pub const REBOOT_STUB: Range<usize> = 0x7E_0000..0x7E_1000;

    pub const fn new(data: &'a [u8; SIZE]) -> Self {
        Self { data }
    }

    /// # Panics
    ///
    /// Panics if the package is not aligned like a [`Header`].
    pub fn header(&self) -> &'a Header {
        bytemuck::from_bytes(&self.data[..size_of::<Header>()])
    }

    pub fn part(&self, range: Range<usize>) -> &'a [u8] {
        &self.data[range]
    }

    /// Returns true if this is a package that can also start again from memory.
    pub fn is_valid(&self) -> bool {
        self.header().magic == Header::MAGIC
    }

    pub fn mesosphere(&self) -> Result<&'a [u8]> {
        let size = self.header().mesosphere_size as usize;
        self.part(Self::MESOSPHERE)
            .get(..size)
            .ok_or(Error::DamagedPackage3)
    }

    pub fn emummc(&self) -> Result<&'a [u8]> {
        self.kip(&self.header().emummc)
    }

    /// Returns the initial processes.
    pub fn kips(&self) -> Result<impl Iterator<Item = Result<&'a [u8]>> + use<'a>> {
        let package = *self;
        let header = self.header();
        let kips = header.kips.get(..header.kip_count as usize);
        let kips = kips.ok_or(Error::DamagedPackage3)?;
        Ok(kips.iter().map(move |kip| package.kip(kip)))
    }

    fn kip(&self, entry: &KipEntry) -> Result<&'a [u8]> {
        let kips = self.part(Self::KIPS);
        kips.get(entry.offset as usize..)
            .and_then(|kips| kips.get(..entry.size as usize))
            .ok_or(Error::DamagedPackage3)
    }
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;
    use std::vec;

    use super::*;

    fn package(change: impl FnOnce(&mut Header)) -> Box<[u8; SIZE]> {
        let mut data: Box<[u8; SIZE]> = vec![0; SIZE].try_into().unwrap();
        let mut header = Header {
            magic: Header::MAGIC,
            ..Header::zeroed()
        };
        change(&mut header);
        data[..size_of::<Header>()].copy_from_slice(bytemuck::bytes_of(&header));
        for (index, byte) in data[Package3::KIPS].iter_mut().enumerate() {
            *byte = index as u8;
        }
        data
    }

    fn entry(offset: u32, size: u32) -> KipEntry {
        KipEntry {
            offset,
            size,
            ..KipEntry::zeroed()
        }
    }

    #[test]
    fn finds_the_parts() {
        let data = package(|header| {
            header.mesosphere_size = 0xAA000;
            header.emummc = entry(3, 2);
            header.kip_count = 2;
            header.kips[0] = entry(0x10, 3);
            header.kips[1] = entry(0x2F_FFFF, 1);
            header.kips[2] = entry(0, 1);
        });
        let package = Package3::new(&data);
        assert!(package.is_valid());
        assert_eq!(package.mesosphere().unwrap().len(), 0xAA000);
        assert_eq!(package.emummc(), Ok(&[3, 4][..]));
        let kips: vec::Vec<_> = package.kips().unwrap().map(Result::unwrap).collect();
        assert_eq!(kips, [&[0x10, 0x11, 0x12][..], &[0xFF]]);
    }

    #[test]
    fn checks_sizes_and_offsets() {
        let damaged = Some(Error::DamagedPackage3);
        let data = package(|header| {
            header.magic = [0; 4];
            header.mesosphere_size = 0xAA001;
            header.kip_count = 9;
            header.emummc = entry(0xFFFF_FFFF, 0xFFFF_FFFF);
        });
        let package3 = Package3::new(&data);
        assert!(!package3.is_valid());
        assert_eq!(package3.mesosphere().err(), damaged);
        assert_eq!(package3.kips().err(), damaged);
        assert_eq!(package3.emummc().err(), damaged);
        let data = package(|header| header.emummc = entry(0x2F_FFFF, 2));
        assert_eq!(Package3::new(&data).emummc().err(), damaged);
    }
}
