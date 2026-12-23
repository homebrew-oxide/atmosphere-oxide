// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The storage of the system, which is the eMMC or a copy of it on the SD card.

use core::fmt;

use ams_exo_boot::{EmummcConfiguration, EmummcStorage};
use ams_fat::{BlockDevice, File};
use ams_fusee_core::emummc::{
    BOOT0_SECTORS, PARTITION_BOOT0, PARTITION_USER_DATA, SECTOR_SIZE, split_read,
};
use ams_sdmmc::{HostController, Mmc, MmcPartition};

use crate::card::{Card, Path};
use crate::{Error, FileError};

/// The user data has at most this many files.
const USER_FILE_COUNT: u64 = 64;

/// More than the longest path in a configuration and the name of a file.
const PATH_SIZE: usize = 0xA0;

const BOOT0: &str = "emummc boot0";
const BOOT1: &str = "emummc boot1";
const USER_DATA: &str = "emummc user data";

/// The eMMC. This program never writes to it.
pub trait Emmc {
    #[doc(alias = "InitializeMmc")]
    fn start(&mut self) -> ams_results::Result;

    #[doc(alias = "ReadMmc")]
    fn read(
        &mut self,
        partition: MmcPartition,
        sector: u32,
        buffer: &mut [u8],
    ) -> ams_results::Result;
}

/// The device, and the partition that is selected if that is known.
impl<H: HostController> Emmc for (Mmc<'_, H>, Option<MmcPartition>) {
    fn start(&mut self) -> ams_results::Result {
        self.0.initialize();
        self.0.activate()
    }

    fn read(
        &mut self,
        partition: MmcPartition,
        sector: u32,
        buffer: &mut [u8],
    ) -> ams_results::Result {
        let (mmc, selected) = self;
        if *selected != Some(partition) {
            mmc.select_partition(partition)?;
            *selected = Some(partition);
        }
        mmc.read(sector, buffer)
    }
}

/// The copy of an eMMC in files.
#[derive(Debug)]
#[doc(alias = "EmummcFileStorage")]
struct Files {
    folder: Path<PATH_SIZE>,
    boot0: File,
    /// The number of a file with user data and the open file.
    user_data: (u64, File),
    /// The size of all files with user data, except for the last one.
    file_size: u64,
}

impl Files {
    fn open<D>(card: &mut Card<'_, D>, path: &[u8]) -> Result<Self, Error>
    where
        D: BlockDevice<Error = ams_results::Error>,
    {
        let path = path.split(|byte| *byte == 0).next().unwrap_or_default();
        let folder = core::str::from_utf8(path).ok();
        let folder = folder.and_then(|path| Path::new(format_args!("{path}/eMMC")));
        let folder = folder.ok_or(Error::Open(BOOT0, FileError::InvalidName))?;

        let boot0 = Self::open_file(card, &folder, format_args!("boot0"), BOOT0)?;
        // Only the system uses it, but without it the copy is not complete.
        Self::open_file(card, &folder, format_args!("boot1"), BOOT1)?;
        let first = Self::open_file(card, &folder, format_args!("00"), USER_DATA)?;
        Ok(Self {
            folder,
            boot0,
            file_size: first.len(),
            user_data: (0, first),
        })
    }

    fn open_file<D>(
        card: &mut Card<'_, D>,
        folder: &Path<PATH_SIZE>,
        name: fmt::Arguments<'_>,
        what: &'static str,
    ) -> Result<File, Error>
    where
        D: BlockDevice<Error = ams_results::Error>,
    {
        Path::<PATH_SIZE>::new(format_args!("{}/{name}", folder.as_str()))
            .ok_or(FileError::InvalidName)
            .and_then(|path| card.open(path.as_str()))
            .map_err(|error| Error::Open(what, error))
    }
}

#[derive(Debug)]
#[expect(clippy::large_enum_variant, reason = "there is only one of them")]
enum Kind<'a, E> {
    Emmc(&'a mut E),
    /// The first sector on the SD card.
    Partition(u32),
    Files(Files),
}

/// The storage of the system.
#[derive(Debug)]
pub struct SystemStorage<'a, E>(Kind<'a, E>);

impl<'a, E: Emmc> SystemStorage<'a, E> {
    #[doc(alias = "InitializeEmummc")]
    pub fn open<D>(
        configuration: &EmummcConfiguration,
        card: &mut Card<'_, D>,
        emmc: &'a mut E,
    ) -> Result<Self, Error>
    where
        D: BlockDevice<Error = ams_results::Error>,
    {
        let invalid = Error::Content(ams_fusee_core::Error::InvalidEmummcSettings);
        Ok(Self(match configuration.storage().ok_or(invalid)? {
            EmummcStorage::None => {
                emmc.start()
                    .map_err(|error| Error::Device("initialize the eMMC", error))?;
                Kind::Emmc(emmc)
            }
            EmummcStorage::Partition { start_sector } => {
                Kind::Partition(u32::try_from(start_sector).map_err(|_| invalid)?)
            }
            EmummcStorage::Files { path } => Kind::Files(Files::open(card, &path)?),
        }))
    }

    /// Reads whole sectors from the first boot partition. `what` is for the
    /// errors.
    #[doc(alias = "ReadBoot0")]
    pub fn read_boot0<D>(
        &mut self,
        card: &mut Card<'_, D>,
        sector: u32,
        buffer: &mut [u8],
        what: &'static str,
    ) -> Result<(), Error>
    where
        D: BlockDevice<Error = ams_results::Error>,
    {
        match &mut self.0 {
            Kind::Emmc(emmc) => emmc
                .read(MmcPartition::BootPartition1, sector, buffer)
                .map_err(|error| Error::Read(what, error.into())),
            Kind::Partition(start) => {
                let start = u64::from(*start) + u64::from(PARTITION_BOOT0);
                let end = start + u64::from(BOOT0_SECTORS);
                read_partition(card, start..end, sector, buffer, what)
            }
            Kind::Files(files) => {
                read_file(card, &mut files.boot0, byte_offset(sector), buffer, what)
            }
        }
    }

    /// Reads whole sectors from the partition with the user data.
    pub fn read_user_data<D>(
        &mut self,
        card: &mut Card<'_, D>,
        sector: u32,
        buffer: &mut [u8],
        what: &'static str,
    ) -> Result<(), Error>
    where
        D: BlockDevice<Error = ams_results::Error>,
    {
        match &mut self.0 {
            Kind::Emmc(emmc) => emmc
                .read(MmcPartition::UserData, sector, buffer)
                .map_err(|error| Error::Read(what, error.into())),
            Kind::Partition(start) => {
                let start = u64::from(*start) + u64::from(PARTITION_USER_DATA);
                read_partition(card, start..u64::MAX, sector, buffer, what)
            }
            Kind::Files(files) => {
                let mut done = 0;
                let parts = split_read(byte_offset(sector), buffer.len(), files.file_size);
                for (number, offset, range) in parts {
                    if number >= USER_FILE_COUNT {
                        break;
                    }
                    if files.user_data.0 != number {
                        let name = format_args!("{number:02}");
                        let file = Files::open_file(card, &files.folder, name, USER_DATA)?;
                        files.user_data = (number, file);
                    }
                    done = range.end;
                    let buffer = &mut buffer[range];
                    read_file(card, &mut files.user_data.1, offset, buffer, what)?;
                }
                if done == buffer.len() {
                    Ok(())
                } else {
                    Err(Error::OutsideOfStorage(what))
                }
            }
        }
    }
}

const fn byte_offset(sector: u32) -> u64 {
    sector as u64 * SECTOR_SIZE as u64
}

/// Reads from a partition on the SD card, which ends there at the latest.
fn read_partition<D>(
    card: &mut Card<'_, D>,
    partition: core::ops::Range<u64>,
    sector: u32,
    buffer: &mut [u8],
    what: &'static str,
) -> Result<(), Error>
where
    D: BlockDevice<Error = ams_results::Error>,
{
    let start = partition.start + u64::from(sector);
    let end = start + (buffer.len() / SECTOR_SIZE) as u64;
    if end > partition.end.min(card.sector_count().into()) {
        return Err(Error::OutsideOfStorage(what));
    }
    card.read_sectors(start as u32, buffer)
        .map_err(|error| Error::Read(what, error.into()))
}

fn read_file<D>(
    card: &mut Card<'_, D>,
    file: &mut File,
    offset: u64,
    buffer: &mut [u8],
    what: &'static str,
) -> Result<(), Error>
where
    D: BlockDevice<Error = ams_results::Error>,
{
    match card.read_at(file, offset, buffer) {
        Ok(true) => Ok(()),
        Ok(false) => Err(Error::OutsideOfStorage(what)),
        Err(error) => Err(Error::Read(what, error)),
    }
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable;

    use super::*;
    use crate::testing::{TestCard, TestEmmc};

    fn configuration(kind: u32, storage: &[u8]) -> EmummcConfiguration {
        let mut configuration = EmummcConfiguration::zeroed();
        configuration.base.storage_type = kind;
        // The place comes right after the base.
        let start = size_of_val(&configuration.base);
        let bytes = bytemuck::bytes_of_mut(&mut configuration);
        bytes[start..][..storage.len()].copy_from_slice(storage);
        configuration
    }

    fn partition(sector: u64) -> EmummcConfiguration {
        configuration(EmummcConfiguration::TYPE_PARTITION, &sector.to_le_bytes())
    }

    fn files(path: &str) -> EmummcConfiguration {
        configuration(EmummcConfiguration::TYPE_FILES, path.as_bytes())
    }

    /// Sectors that all start with another number.
    fn sectors(first: u32, count: usize) -> Vec<u8> {
        let mut data = vec![0x55; count * SECTOR_SIZE];
        for (number, sector) in (first..).zip(data.chunks_mut(SECTOR_SIZE)) {
            sector[..4].copy_from_slice(&number.to_le_bytes());
        }
        data
    }

    const OUTSIDE: Result<(), Error> = Err(Error::OutsideOfStorage("part"));

    #[test]
    fn reads_the_emmc() {
        let mut emmc = TestEmmc {
            boot0: sectors(100, 4),
            user_data: sectors(200, 4),
            ..Default::default()
        };
        TestCard::new(&[]).with(|card| {
            let configuration = configuration(EmummcConfiguration::TYPE_NONE, &[]);
            let mut storage = SystemStorage::open(&configuration, card, &mut emmc).unwrap();
            let mut buffer = [0; 1024];
            storage.read_boot0(card, 1, &mut buffer, "part").unwrap();
            assert_eq!(buffer[..], sectors(101, 2));
            storage
                .read_user_data(card, 2, &mut buffer, "part")
                .unwrap();
            assert_eq!(buffer[..], sectors(202, 2));
            let result = storage.read_user_data(card, 3, &mut buffer, "part");
            assert!(matches!(result, Err(Error::Read("part", _))));
        });
        assert!(emmc.is_started);
    }

    #[test]
    fn reads_a_partition() {
        let mut test_card = TestCard::new(&[]);
        let end = test_card.sector_count();
        let start = end - 0x4000 - 8;
        test_card.put(start + 0x1FFE, &sectors(100, 2));
        test_card.put(end - 8, &sectors(200, 8));
        let mut emmc = TestEmmc::default();
        test_card.with(|card| {
            let mut storage =
                SystemStorage::open(&partition(start.into()), card, &mut emmc).unwrap();
            let mut buffer = [0; 1024];
            // The first boot partition has 4 MiB, and there is no other check.
            storage
                .read_boot0(card, 0x1FFE, &mut buffer, "part")
                .unwrap();
            assert_eq!(buffer[..], sectors(100, 2));
            for sector in [0x1FFF, 0x2000, u32::MAX] {
                let result = storage.read_boot0(card, sector, &mut buffer, "part");
                assert_eq!(result, OUTSIDE);
            }
            // The user data goes up to the end of the card.
            storage
                .read_user_data(card, 6, &mut buffer, "part")
                .unwrap();
            assert_eq!(buffer[..], sectors(206, 2));
            for sector in [7, 8, u32::MAX] {
                let result = storage.read_user_data(card, sector, &mut buffer, "part");
                assert_eq!(result, OUTSIDE);
            }

            let mut storage =
                SystemStorage::open(&partition(u32::MAX.into()), card, &mut emmc).unwrap();
            assert_eq!(storage.read_boot0(card, 0, &mut buffer, "part"), OUTSIDE);
            let result = storage.read_user_data(card, u32::MAX, &mut buffer, "part");
            assert_eq!(result, OUTSIDE);
        });
        assert!(!emmc.is_started);
    }

    #[test]
    fn reads_files() {
        let (boot0, first) = (sectors(100, 3), sectors(200, 4));
        let (second, last) = (sectors(204, 4), sectors(208, 1));
        let test_card = TestCard::new(&[
            ("/emuMMC/SD00/eMMC/boot0", &boot0),
            ("/emuMMC/SD00/eMMC/boot1", &[]),
            ("/emuMMC/SD00/eMMC/00", &first),
            ("/emuMMC/SD00/eMMC/01", &second),
            ("/emuMMC/SD00/eMMC/02", &last),
        ]);
        let mut emmc = TestEmmc::default();
        test_card.with(|card| {
            for path in ["sdmc:/emuMMC/SD00", "/emuMMC/SD00", "emuMMC/SD00"] {
                let mut storage = SystemStorage::open(&files(path), card, &mut emmc).unwrap();
                let mut buffer = vec![0; 7 * SECTOR_SIZE];
                storage
                    .read_user_data(card, 2, &mut buffer, "part")
                    .unwrap();
                assert_eq!(buffer, sectors(202, 7));
                let buffer = &mut buffer[..SECTOR_SIZE];
                storage.read_user_data(card, 1, buffer, "part").unwrap();
                assert_eq!(buffer, sectors(201, 1));
                storage.read_boot0(card, 2, buffer, "part").unwrap();
                assert_eq!(buffer, sectors(102, 1));

                assert_eq!(storage.read_boot0(card, 3, buffer, "part"), OUTSIDE);
                assert_eq!(storage.read_user_data(card, 9, buffer, "part"), OUTSIDE);
                let result = storage.read_user_data(card, 12, buffer, "part");
                assert!(matches!(result, Err(Error::Open(USER_DATA, _))));
                let result = storage.read_user_data(card, 64 * 4, buffer, "part");
                assert_eq!(result, OUTSIDE);
            }
        });
    }

    #[test]
    fn refuses_damaged_copies() {
        let test_card = TestCard::new(&[
            ("/no_boot1/eMMC/boot0", &[]),
            ("/no_boot1/eMMC/00", &[]),
            ("/no_data/eMMC/boot0", &[]),
            ("/no_data/eMMC/boot1", &[]),
            ("/empty/eMMC/boot0", &[]),
            ("/empty/eMMC/boot1", &[]),
            ("/empty/eMMC/00", &[]),
        ]);
        let mut emmc = TestEmmc::default();
        test_card.with(|card| {
            for (path, file) in [
                ("/nothing", BOOT0),
                ("/no_boot1", BOOT1),
                ("/no_data", USER_DATA),
            ] {
                let result = SystemStorage::open(&files(path), card, &mut emmc);
                assert!(matches!(result, Err(Error::Open(name, _)) if name == file));
            }
            let mut storage = SystemStorage::open(&files("/empty"), card, &mut emmc).unwrap();
            let result = storage.read_user_data(card, 0, &mut [0; SECTOR_SIZE], "part");
            assert_eq!(result, OUTSIDE);

            let not_text = configuration(EmummcConfiguration::TYPE_FILES, &[0xFF; 4]);
            for wrong in [partition(1 << 32), configuration(9, &[]), not_text] {
                assert!(SystemStorage::open(&wrong, card, &mut emmc).is_err());
            }
        });
    }
}
