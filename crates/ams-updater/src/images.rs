// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The places of the boot images.

use alloc::boxed::Box;

use ams_crypto::Digest;
use ams_fs::{BisPartitionId, Storage};
use ams_results::{Result, updater};

use crate::package::Image;
use crate::{BCT_SIZE, BootModeType, EKS_SIZE, Platform, Sha256};

#[doc(alias = "SectorAlignment")]
pub(crate) const SECTOR_SIZE: usize = 0x200;

/// A range of a partition.
#[derive(Clone, Copy)]
#[doc(alias = "OffsetSizeEntry")]
pub(crate) struct Region {
    offset: usize,
    size: usize,
}

impl Region {
    const fn new(offset: usize, size: usize) -> Self {
        assert!(offset.is_multiple_of(SECTOR_SIZE) && size.is_multiple_of(SECTOR_SIZE));
        Self { offset, size }
    }

    const fn bct(index: usize) -> Self {
        Self::new(index * BCT_SIZE, BCT_SIZE)
    }

    const fn package1(offset: usize) -> Self {
        Self::new(offset, 0x40000)
    }
}

pub(crate) const BCT_NORMAL_MAIN: Region = Region::bct(0);
pub(crate) const BCT_SAFE_MAIN: Region = Region::bct(1);
const BCT_NORMAL_SUB: Region = Region::bct(2);
const BCT_SAFE_SUB: Region = Region::bct(3);

/// This place for another boot configuration has the flags of the updater.
pub(crate) const BCT_SAVE: Region = Region::bct(63);
pub(crate) const EKS: Region = Region::new(0x18_0000, EKS_SIZE);

/// Follows the boot configuration in a partition of its own.
pub(crate) const PACKAGE2: Region = Region::new(0x4000, 0x7F_C000);

/// A place for the main copy and one for the other.
#[derive(Clone, Copy)]
pub(crate) struct Copies<T> {
    pub(crate) main: T,
    pub(crate) sub: T,
}

/// Where the images of a mode are.
pub(crate) struct Layout {
    /// In BOOT0.
    pub(crate) bct: Copies<Region>,
    pub(crate) package1_partition: BisPartitionId,
    pub(crate) package1: Copies<Region>,
    pub(crate) package2_partitions: Copies<BisPartitionId>,
}

impl BootModeType {
    pub(crate) const fn layout(self) -> &'static Layout {
        const NORMAL: Layout = Layout {
            bct: Copies {
                main: BCT_NORMAL_MAIN,
                sub: BCT_NORMAL_SUB,
            },
            package1_partition: BisPartitionId::BOOT_PARTITION_1_ROOT,
            package1: Copies {
                main: Region::package1(0x10_0000),
                sub: Region::package1(0x14_0000),
            },
            package2_partitions: Copies {
                main: BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_1,
                sub: BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_2,
            },
        };
        const SAFE: Layout = Layout {
            bct: Copies {
                main: BCT_SAFE_MAIN,
                sub: BCT_SAFE_SUB,
            },
            package1_partition: BisPartitionId::BOOT_PARTITION_2_ROOT,
            package1: Copies {
                main: Region::package1(0),
                sub: Region::package1(0x4_0000),
            },
            package2_partitions: Copies {
                main: BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_3,
                sub: BisPartitionId::BOOT_CONFIG_AND_PACKAGE_2_PART_4,
            },
        };
        match self {
            Self::Normal => &NORMAL,
            Self::Safe => &SAFE,
        }
    }
}

/// A partition of the built-in storage.
#[doc(alias = "BisAccessor")]
#[doc(alias = "PartitionAccessor")]
pub(crate) struct Partition(Box<dyn Storage>);

impl Partition {
    pub(crate) fn open(platform: &impl Platform, id: BisPartitionId) -> Result<Self> {
        platform.open_bis_partition(id).map(Self)
    }

    /// Reads a whole region to the start of the buffer.
    pub(crate) fn read(&self, region: Region, buffer: &mut [u8]) -> Result {
        self.0
            .read(region.offset as i64, &mut buffer[..region.size])
    }

    /// Writes the bytes to the start of a region.
    pub(crate) fn write(&self, region: Region, bytes: &[u8]) -> Result {
        self.write_at(region, 0, bytes)
    }

    fn write_at(&self, region: Region, offset: usize, bytes: &[u8]) -> Result {
        assert!(bytes.len().is_multiple_of(SECTOR_SIZE));
        assert!(offset + bytes.len() <= region.size);
        self.0.write((region.offset + offset) as i64, bytes)
    }

    pub(crate) fn clear(&self, region: Region, work: &mut [u8]) -> Result {
        work.fill(0);
        for offset in (0..region.size).step_by(work.len()) {
            let size = work.len().min(region.size - offset);
            self.write_at(region, offset, &work[..size])?;
        }
        Ok(())
    }

    /// Writes an image to the start of a region.
    pub(crate) fn write_image(&self, region: Region, mut image: Image, work: &mut [u8]) -> Result {
        let mut offset = 0;
        loop {
            let size = image.read(work)?;
            if size > region.size - offset {
                return Err(updater::INVALID_BOOT_IMAGE_PACKAGE);
            }
            let end = size.next_multiple_of(SECTOR_SIZE);
            work[size..end].fill(0);
            self.write_at(region, offset, &work[..end])?;
            if size < work.len() {
                return Ok(());
            }
            offset += size;
        }
    }

    /// Returns the hash of the first bytes of a region.
    #[doc(alias = "GetHash")]
    pub(crate) fn hash(&self, region: Region, size: usize, work: &mut [u8]) -> Result<[u8; 32]> {
        if size > region.size {
            return Err(updater::INVALID_BOOT_IMAGE_PACKAGE);
        }
        let mut hash = Sha256::new();
        for offset in (0..size).step_by(work.len()) {
            let sectors = work.len().min(region.size - offset);
            let used = work.len().min(size - offset);
            self.0
                .read((region.offset + offset) as i64, &mut work[..sectors])?;
            hash.update(&work[..used]);
        }
        Ok(hash.finish())
    }
}
