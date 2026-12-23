// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Package 1 of the installed system. It tells the version of the system and
//! has the firmware that wakes the console on Mariko.

use core::ops::Range;

use ams_common::TargetFirmware;
use ams_exo_boot::key_slots;
use ams_exo_se::registers::SecurityEngineBlock;
use ams_exo_se::{KeySize, Output, SecurityEngine};
use ams_exo_soc::DmaMemory;
use ams_exo_soc::fuse::SocType;
use ams_reg::Registers;

use crate::{Error, Result};

/// The place in the first boot partition.
pub const OFFSET: u64 = 0x10_0000;
pub const SIZE: usize = 0x4_0000;

/// The sizes that the wake-up firmware can have.
pub const WARMBOOT_SIZES: Range<usize> = 0x800..0x1000;

/// What comes before the package on Mariko.
const OEM_HEADER_SIZE: usize = 0x170;
/// The part that is there a second time in the encrypted data.
const IDENTIFICATION: Range<usize> = 0..0x20;
const INITIAL_COUNTER: Range<usize> = 0x10..0x20;
const BUILD_DATE: Range<usize> = 0x10..0x18;
const VERSION: usize = 0x1F;

/// Without the encryption on Mariko. On Erista, the inner part stays encrypted.
#[derive(Clone, Copy, Debug)]
pub struct Package1<'a> {
    data: &'a [u8],
}

impl<'a> Package1<'a> {
    /// Decrypts the package in place, if it is one of Mariko.
    #[doc(alias = "LoadPackage1")]
    pub fn new<R: Registers<SecurityEngineBlock>, M: DmaMemory>(
        data: &'a mut [u8; SIZE],
        soc_type: SocType,
        engine: &mut SecurityEngine<R, M>,
    ) -> Result<Self> {
        if soc_type != SocType::Mariko {
            return Ok(Self { data });
        }
        let data = &mut data[OEM_HEADER_SIZE..];
        let iv = *data[INITIAL_COUNTER].as_array().unwrap();
        let (identification, encrypted) = data.split_at_mut(IDENTIFICATION.end);
        engine.decrypt_aes_cbc(
            key_slots::MARIKO_BEK,
            KeySize::Bits128,
            Output::InPlace(encrypted),
            &iv,
        );
        if encrypted[IDENTIFICATION] != *identification {
            return Err(Error::DamagedPackage1);
        }
        Ok(Self { data })
    }

    /// Returns the first system version with this package.
    #[doc(alias = "GetApproximateTargetFirmware")]
    pub fn firmware(&self) -> Result<TargetFirmware> {
        const DATES: [(u8, &[u8; 8], TargetFirmware); 24] = [
            (0x0E, b"20180802", TargetFirmware::V6_0_0),
            (0x0E, b"20181107", TargetFirmware::V6_2_0),
            (0x10, b"20190314", TargetFirmware::V8_0_0),
            (0x10, b"20190531", TargetFirmware::V8_1_0),
            (0x10, b"20190809", TargetFirmware::V9_0_0),
            (0x10, b"20191021", TargetFirmware::V9_1_0),
            (0x10, b"20200303", TargetFirmware::V10_0_0),
            (0x10, b"20201030", TargetFirmware::V11_0_0),
            (0x10, b"20210129", TargetFirmware::V12_0_0),
            (0x10, b"20210422", TargetFirmware::V12_0_2),
            (0x10, b"20210607", TargetFirmware::V12_1_0),
            (0x10, b"20210805", TargetFirmware::V13_0_0),
            (0x10, b"20220105", TargetFirmware::V13_2_1),
            (0x10, b"20220209", TargetFirmware::V14_0_0),
            (0x10, b"20220801", TargetFirmware::V15_0_0),
            (0x10, b"20230111", TargetFirmware::V16_0_0),
            (0x10, b"20230906", TargetFirmware::V17_0_0),
            (0x10, b"20240207", TargetFirmware::V18_0_0),
            (0x10, b"20240808", TargetFirmware::V19_0_0),
            (0x10, b"20250206", TargetFirmware::V20_0_0),
            (0x10, b"20251009", TargetFirmware::V21_0_0),
            (0x10, b"20260123", TargetFirmware::V22_0_0),
            (0x10, b"20260730", TargetFirmware::V23_0_0),
            (0x10, b"20260930", TargetFirmware::V23_5_0),
        ];

        Ok(match self.data[VERSION] {
            0x01 => TargetFirmware::V1_0_0,
            0x02 => TargetFirmware::V2_0_0,
            0x04 => TargetFirmware::V3_0_0,
            0x07 => TargetFirmware::V4_0_0,
            0x0B => TargetFirmware::V5_0_0,
            0x0F => TargetFirmware::V7_0_0,
            version => {
                let row = DATES
                    .iter()
                    .find(|row| row.0 == version && *row.1 == self.data[BUILD_DATE]);
                row.ok_or(Error::UnknownPackage1)?.2
            }
        })
    }

    fn word(&self, offset: usize) -> Option<u32> {
        let bytes = self.data.get(offset..)?.first_chunk()?;
        Some(u32::from_le_bytes(*bytes))
    }

    /// Returns the wake-up firmware, which starts with its size. It is readable
    /// only on Mariko.
    #[doc(alias = "LoadWarmbootFirmware")]
    pub fn warmboot(&self, firmware: TargetFirmware) -> Result<&'a [u8]> {
        // The first instructions of the other two parts.
        const SECURE_MONITOR: u32 = 0xD503_4FDF;
        const BOOTLOADER: [u32; 2] = [0xE328_F0C0, 0xF0C0_A7F0];

        let start = if firmware >= TargetFirmware::V6_2_0 {
            0x7000
        } else {
            0x4000
        };
        let header = |offset| self.word(start + offset).ok_or(Error::InvalidPackage1);
        if header(0)? != u32::from_le_bytes(*b"PK11") {
            return Err(Error::InvalidPackage1);
        }
        let (bootloader_size, secure_monitor_size) = (header(0x10)?, header(0x18)?);
        // The other parts can come before the firmware in any order.
        let mut offset = start + 0x20;
        for _ in 0..3 {
            let first = self.word(offset).ok_or(Error::InvalidWarmboot)?;
            let size = match first {
                SECURE_MONITOR => secure_monitor_size,
                word if BOOTLOADER.contains(&word) => bootloader_size,
                size => {
                    let size = size as usize;
                    let warmboot = self.data[offset..].get(..size);
                    let warmboot = warmboot.filter(|_| WARMBOOT_SIZES.contains(&size));
                    return warmboot.ok_or(Error::InvalidWarmboot);
                }
            };
            // Upstream moves in whole words.
            offset = offset.saturating_add(size as usize & !3);
        }
        Err(Error::MissingWarmboot)
    }
}

#[cfg(test)]
mod tests {
    use std::boxed::Box;
    use std::vec;

    use ams_exo_mock::Bus;
    use ams_exo_se_model::{ModelMemory, SecurityEngineModel};

    use super::*;
    use crate::testing::encrypt_cbc;

    const FIRMWARE: TargetFirmware = TargetFirmware::V10_0_0;
    const KEY: [u8; 16] = [0x5A; 16];

    fn plain(version: u8, date: &[u8; 8]) -> Box<[u8; SIZE]> {
        let mut data: Box<[u8; SIZE]> = vec![0; SIZE].try_into().unwrap();
        data[BUILD_DATE].copy_from_slice(date);
        data[VERSION] = version;
        data
    }

    fn parse(data: &mut [u8; SIZE], soc_type: SocType) -> Result<Package1<'_>> {
        let memory = ModelMemory::new();
        let model = SecurityEngineModel::new(&Bus::new(), "se", &memory);
        model.set_aes_key(key_slots::MARIKO_BEK.index(), &KEY);
        let mut engine = SecurityEngine::new(model.registers(), None, memory);
        Package1::new(data, soc_type, &mut engine)
    }

    fn put(data: &mut [u8], offset: usize, words: &[u32]) {
        for (bytes, word) in data[offset..].as_chunks_mut().0.iter_mut().zip(words) {
            *bytes = word.to_le_bytes();
        }
    }

    #[test]
    fn recognizes_versions() {
        let firmware = |version, date| {
            let mut data = plain(version, date);
            parse(&mut data, SocType::Erista).unwrap().firmware()
        };
        assert_eq!(firmware(7, b"xxxxxxxx"), Ok(TargetFirmware::V4_0_0));
        assert_eq!(firmware(0xE, b"20181107"), Ok(TargetFirmware::V6_2_0));
        assert_eq!(firmware(0x10, b"20210422"), Ok(TargetFirmware::V12_0_2));
        assert_eq!(firmware(0x10, b"20260930"), Ok(TargetFirmware::V23_5_0));
        assert_eq!(firmware(0xE, b"20210422"), Err(Error::UnknownPackage1));
        assert_eq!(firmware(3, b"20210422"), Err(Error::UnknownPackage1));
    }

    #[test]
    fn decrypts_the_package_of_mariko() {
        let mut data = plain(0, &[0; 8]);
        let package = &mut data[OEM_HEADER_SIZE..];
        package[BUILD_DATE].copy_from_slice(b"20200303");
        package[VERSION] = 0x10;
        package.copy_within(IDENTIFICATION, IDENTIFICATION.end);
        put(package, 0x7000, &[u32::from_le_bytes(*b"PK11")]);
        let iv = *package[INITIAL_COUNTER].as_array().unwrap();
        encrypt_cbc(&KEY, &iv, &mut package[IDENTIFICATION.end..]);
        let mut damaged = data.clone();

        let package = parse(&mut data, SocType::Mariko).unwrap();
        assert_eq!(package.firmware(), Ok(FIRMWARE));
        assert_eq!(&package.data[0x7000..0x7004], b"PK11");
        damaged[OEM_HEADER_SIZE] ^= 1;
        let result = parse(&mut damaged, SocType::Mariko).err();
        assert_eq!(result, Some(Error::DamagedPackage1));
    }

    #[test]
    fn finds_the_wake_up_firmware() {
        let mut data = plain(0, &[0; 8]);
        let magic = u32::from_le_bytes(*b"PK11");
        put(&mut data[..], 0x7000, &[magic, 0, 0, 0, 0x102, 0, 0x200]);
        put(&mut data[..], 0x7020, &[0xD503_4FDF]);
        put(&mut data[..], 0x7220, &[0xF0C0_A7F0]);
        put(&mut data[..], 0x7320, &[0x900, 7]);
        fn warmboot(data: &[u8], firmware: TargetFirmware) -> Result<&[u8]> {
            Package1 { data }.warmboot(firmware)
        }
        assert_eq!(warmboot(&data[..], FIRMWARE), Ok(&data[0x7320..0x7C20]));
        let old = TargetFirmware::V6_1_0;
        assert_eq!(warmboot(&data[..], old), Err(Error::InvalidPackage1));
        data.copy_within(0x7000..0x8000, 0x4000);
        assert_eq!(warmboot(&data[..], old), Ok(&data[0x4320..0x4C20]));

        let result = warmboot(&data[..0x7C1F], FIRMWARE);
        assert_eq!(result, Err(Error::InvalidWarmboot));
        for size in [0x7FF, 0x1000] {
            put(&mut data[..], 0x7320, &[size]);
            let result = warmboot(&data[..], FIRMWARE);
            assert_eq!(result, Err(Error::InvalidWarmboot));
        }
        // Three other parts.
        put(&mut data[..], 0x7320, &[0xD503_4FDF]);
        let result = warmboot(&data[..], FIRMWARE);
        assert_eq!(result, Err(Error::MissingWarmboot));
        put(&mut data[..], 0x7010, &[u32::MAX, 0, u32::MAX]);
        let result = warmboot(&data[..], FIRMWARE);
        assert_eq!(result, Err(Error::InvalidWarmboot));
    }
}
