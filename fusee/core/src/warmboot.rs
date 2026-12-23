// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The firmware that runs when the console wakes up.
//!
//! On Erista it is a part of the custom firmware. On Mariko only the original
//! one runs, and only one for as many fuses as the console has burnt. So the
//! boot loader keeps the firmware of each version on the SD card.

use core::fmt;

use ams_common::TargetFirmware;
use ams_exo_se::RSA_SIZE;
use ams_reg::Registers;
use ams_tegra::pmc::{self, Pmc};

use crate::{Error, Result};

#[doc(alias = "sdmc:/warmboot_mariko")]
pub const CACHE_FOLDER: &str = "warmboot_mariko";

/// The most fuses that a console can burn.
pub const FUSE_COUNT_MAX: u32 = 32;

const MODULUS: usize = 0x10;
const TARGET_FIRMWARE: usize = 0x248;

/// Copies the firmware for Erista to where the console looks for it.
/// `modulus` goes into the header that the boot ROM reads.
#[doc(alias = "LoadWarmbootFirmware")]
pub fn install_erista(
    output: &mut [u8],
    program: &[u8],
    modulus: &[u8; RSA_SIZE],
    firmware: TargetFirmware,
) {
    copy(output, program);
    output[MODULUS..][..RSA_SIZE].copy_from_slice(modulus);
    output[TARGET_FIRMWARE..][..4].copy_from_slice(&firmware.raw().to_le_bytes());
}

/// Copies the firmware for Mariko to where the console looks for it.
/// `fuse_count` is the number of fuses that it is for.
pub fn install_mariko(
    output: &mut [u8],
    program: &[u8],
    fuse_count: u32,
    pmc: &impl Registers<Pmc>,
) -> Result<()> {
    let id = address_id(fuse_count).ok_or(Error::MissingWarmboot)?;
    copy(output, program);
    pmc.write(pmc::SECURE_SCRATCH32, id);
    pmc.set_bits(pmc::SEC_DISABLE3, 1 << 16);
    Ok(())
}

fn copy(output: &mut [u8], program: &[u8]) {
    let size = output.len().min(program.len());
    output[..size].copy_from_slice(&program[..size]);
}

/// Returns the number that the firmware compares with its own.
fn address_id(fuse_count: u32) -> Option<u32> {
    match fuse_count {
        7 => Some(0x87),
        8 => Some(0xA8),
        9..=FUSE_COUNT_MAX => Some(0x108 + 0x21 * (fuse_count - 8)),
        _ => None,
    }
}

/// The name of the file for a number of fuses.
#[derive(Clone, Copy, Debug)]
pub struct CachePath(pub u32);

impl fmt::Display for CachePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{CACHE_FOLDER}/wb_{:02x}.bin", self.0 as u8)
    }
}

#[cfg(test)]
mod tests {
    use std::string::ToString;

    use ams_exo_mock::Bus;

    use super::*;

    #[test]
    fn completes_the_firmware_of_erista() {
        let mut output = [0xEE; 0x17F0];
        let program = [0x11; 0x1800];
        install_erista(
            &mut output,
            &program,
            &[0x22; 0x100],
            TargetFirmware::V9_1_0,
        );
        assert_eq!(output[0xF..0x11], [0x11, 0x22]);
        assert_eq!(output[0x10F..0x111], [0x22, 0x11]);
        assert_eq!(
            output[0x248..0x24C],
            TargetFirmware::V9_1_0.raw().to_le_bytes()
        );
        assert_eq!(output[0x17EF], 0x11);
    }

    #[test]
    fn tells_the_fuses_on_mariko() {
        for (fuses, id) in [(7, 0x87), (8, 0xA8), (9, 0x129), (22, 0x2D6)] {
            let pmc = Bus::new().block::<Pmc>("pmc");
            let mut output = [0; 0x17F0];
            install_mariko(&mut output, &[1; 0x900], fuses, &pmc).unwrap();
            assert_eq!((output[0x8FF], output[0x900]), (1, 0));
            assert_eq!(pmc.peek(pmc::SECURE_SCRATCH32), id);
            assert_eq!(pmc.peek(pmc::SEC_DISABLE3), 1 << 16);
        }
        let pmc = Bus::new().block::<Pmc>("pmc");
        let result = install_mariko(&mut [0; 0x17F0], &[1; 0x900], 6, &pmc);
        assert_eq!(result, Err(Error::MissingWarmboot));
    }

    #[test]
    fn names_the_files() {
        assert_eq!(CachePath(7).to_string(), "warmboot_mariko/wb_07.bin");
        assert_eq!(CachePath(0x1C).to_string(), "warmboot_mariko/wb_1c.bin");
    }
}
