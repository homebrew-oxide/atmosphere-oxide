// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2019 m4xw <m4x@m4xw.net>
// Copyright (c) 2019 Atmosphere-NX

use core::fmt;
use core::iter::FusedIterator;

use ams_fat::{BlockDevice, ExtentMap, SECTOR_SIZE};

/// The size of each boot partition.
#[doc(alias = "BOOT_PARTITION_SIZE")]
pub const BOOT_PARTITION_SECTORS: u32 = 0x2000;

/// The most files that the user data can be split into.
#[doc(alias = "EMUMMC_FILE_MAX_PARTS")]
pub const MAX_PARTS: usize = 32;

/// The hardware partitions of an eMMC, in the order in which a raw image has
/// them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Partition {
    Boot0,
    Boot1,
    #[doc(alias = "FS_EMMC_PARTITION_GPP")]
    UserData,
}

impl Partition {
    /// Converts the number that the file system process uses.
    #[doc(alias = "sdmmc_nand_get_active_partition_index")]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::UserData),
            1 => Some(Self::Boot0),
            2 => Some(Self::Boot1),
            _ => None,
        }
    }
}

/// A request goes past the end of the partition or the image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutOfRange;

impl fmt::Display for OutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the request goes past the end")
    }
}

impl core::error::Error for OutOfRange {}

/// The reason why a request failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferError<E> {
    OutOfRange,
    /// The SD card failed.
    Device(E),
}

impl<E> From<OutOfRange> for TransferError<E> {
    fn from(_: OutOfRange) -> Self {
        Self::OutOfRange
    }
}

/// Sectors of the SD card that follow each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub sector: u32,
    pub count: u32,
}

/// The place of an image on the SD card.
#[expect(
    clippy::large_enum_variant,
    reason = "there is one image and no allocator"
)]
#[derive(Clone, Copy, Debug)]
pub enum Image<'a> {
    None,
    Partition {
        start_sector: u32,
        /// The size of the whole card. Where the partition ends is not known.
        card_sectors: u32,
    },
    Files(FileImage<'a>),
}

/// An image that consists of files.
///
/// The files of the user data have the same size, only the last one can be
/// smaller.
#[derive(Clone, Copy, Debug)]
#[doc(alias = "file_based_ctxt")]
pub struct FileImage<'a> {
    pub(crate) boot0: ExtentMap<'a>,
    pub(crate) boot1: ExtentMap<'a>,
    pub(crate) parts: [ExtentMap<'a>; MAX_PARTS],
    pub(crate) part_count: usize,
}

impl<'a> FileImage<'a> {
    /// Returns the number of sectors of the user data.
    #[doc(alias = "total_sect")]
    pub fn sector_count(&self) -> u64 {
        self.parts()
            .iter()
            .map(|part| u64::from(part.sector_count()))
            .sum()
    }

    fn parts(&self) -> &[ExtentMap<'a>] {
        &self.parts[..self.part_count]
    }

    /// Returns the files with a partition and the size of each.
    fn files(&self, partition: Partition) -> (&[ExtentMap<'a>], u32) {
        let files = match partition {
            Partition::Boot0 => core::slice::from_ref(&self.boot0),
            Partition::Boot1 => core::slice::from_ref(&self.boot1),
            Partition::UserData => self.parts(),
        };
        (files, files.first().map_or(0, ExtentMap::sector_count))
    }
}

impl Image<'_> {
    /// Finds the sectors on the card for a request.
    ///
    /// The result covers the whole request. If any part of it is not in the
    /// image, there is only an error.
    #[doc(alias = "emummc_read_write_inner")]
    pub fn map(
        &self,
        partition: Partition,
        sector: u32,
        count: u32,
    ) -> Result<Runs<'_>, OutOfRange> {
        let runs = match self {
            Self::None => return Err(OutOfRange),
            Self::Partition {
                start_sector,
                card_sectors,
            } => {
                let end = u64::from(sector) + u64::from(count);
                let index = partition as u32;
                if partition != Partition::UserData && end > BOOT_PARTITION_SECTORS.into() {
                    return Err(OutOfRange);
                }
                let start = u64::from(*start_sector) + u64::from(index * BOOT_PARTITION_SECTORS);
                if start + end > u64::from(*card_sectors) {
                    return Err(OutOfRange);
                }
                // The end fits into 32 bits, so the start does too.
                let run = Run {
                    sector: start as u32 + sector,
                    count,
                };
                RunsInner::Single((count != 0).then_some(run))
            }
            Self::Files(image) => {
                let (files, file_sectors) = image.files(partition);
                let runs = FileRuns {
                    files,
                    file_sectors,
                    sector,
                    remaining: count,
                };
                runs.check()?;
                RunsInner::Files(runs)
            }
        };
        Ok(Runs(runs))
    }

    /// Reads whole sectors.
    ///
    /// # Panics
    ///
    /// Panics if the size of the buffer is not a multiple of the size of a
    /// sector.
    pub fn read<D: BlockDevice>(
        &self,
        card: &mut D,
        partition: Partition,
        sector: u32,
        mut buffer: &mut [u8],
    ) -> Result<(), TransferError<D::Error>> {
        for run in self.map(partition, sector, sectors(buffer))? {
            let part = buffer
                .split_off_mut(..run.count as usize * SECTOR_SIZE)
                .expect("the runs have the size of the request");
            card.read(run.sector, part).map_err(TransferError::Device)?;
        }
        Ok(())
    }

    /// Writes whole sectors.
    ///
    /// # Panics
    ///
    /// Panics if the size of the data is not a multiple of the size of a sector.
    pub fn write<D: BlockDevice>(
        &self,
        card: &mut D,
        partition: Partition,
        sector: u32,
        mut data: &[u8],
    ) -> Result<(), TransferError<D::Error>> {
        for run in self.map(partition, sector, sectors(data))? {
            let part = data
                .split_off(..run.count as usize * SECTOR_SIZE)
                .expect("the runs have the size of the request");
            card.write(run.sector, part)
                .map_err(TransferError::Device)?;
        }
        Ok(())
    }
}

/// Returns the number of sectors. If it is too large, the request fails later.
fn sectors(buffer: &[u8]) -> u32 {
    assert!(buffer.len().is_multiple_of(SECTOR_SIZE));
    u32::try_from(buffer.len() / SECTOR_SIZE).unwrap_or(u32::MAX)
}

/// The sectors on the card for a request, in order.
#[derive(Clone, Debug)]
pub struct Runs<'a>(RunsInner<'a>);

#[derive(Clone, Debug)]
enum RunsInner<'a> {
    Single(Option<Run>),
    Files(FileRuns<'a>),
}

impl Iterator for Runs<'_> {
    type Item = Run;

    fn next(&mut self) -> Option<Run> {
        match &mut self.0 {
            RunsInner::Single(run) => run.take(),
            RunsInner::Files(runs) => runs.next(),
        }
    }
}

impl FusedIterator for Runs<'_> {}

#[derive(Clone, Debug)]
struct FileRuns<'a> {
    files: &'a [ExtentMap<'a>],
    /// The size of each file except the last one.
    file_sectors: u32,
    sector: u32,
    remaining: u32,
}

impl FileRuns<'_> {
    /// Makes sure that the files have every sector.
    fn check(&self) -> Result<(), OutOfRange> {
        let mut sector = u64::from(self.sector);
        let end = sector + u64::from(self.remaining);
        while sector < end {
            let (_, _, count) = self.locate(sector).ok_or(OutOfRange)?;
            sector += u64::from(count);
        }
        Ok(())
    }

    /// Returns the file with a sector, the sector in that file and the number
    /// of sectors from there.
    fn locate(&self, sector: u64) -> Option<(&ExtentMap<'_>, u32, u32)> {
        let file_sectors = u64::from(self.file_sectors);
        let index = usize::try_from(sector.checked_div(file_sectors)?).ok()?;
        let start = (sector % file_sectors) as u32;
        let file = self.files.get(index)?;
        let end = file.sector_count().min(self.file_sectors);
        (start < end).then(|| (file, start, end - start))
    }

    fn next(&mut self) -> Option<Run> {
        if self.remaining == 0 {
            return None;
        }
        let (file, start, available) = self.locate(self.sector.into())?;
        let (sector, count) = file.find(start)?;
        let count = count.min(available).min(self.remaining);
        self.remaining -= count;
        // This only wraps after the last sector.
        self.sector = self.sector.wrapping_add(count);
        Some(Run { sector, count })
    }
}
