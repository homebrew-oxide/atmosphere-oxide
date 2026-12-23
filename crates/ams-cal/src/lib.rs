// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the calibration data of the console says about its battery.
//!
//! The functions take the calibration partition of the internal storage. Its blocks end with a
//! checksum.

#![no_std]
#![forbid(unsafe_code)]

use ams_fs::Storage;
use ams_results::{Result, cal};

const BATTERY_LOT_OFFSET: i64 = 0x2CE0;
const BATTERY_LOT_SIZE: usize = 0x20;
const BATTERY_VERSION_OFFSET: i64 = 0x4310;
const BATTERY_VERSION_SIZE: usize = 0x10;

/// The size of the vendor with at least one zero at its end.
#[doc(alias = "BatteryVendorSizeMax")]
pub const BATTERY_VENDOR_SIZE: usize = 0x18;

/// Returns the hardware version of the battery.
///
/// Fails with [`CALIBRATION_DATA_CRC_ERROR`](cal::CALIBRATION_DATA_CRC_ERROR) if the data is damaged.
#[doc(alias = "GetBatteryVersion")]
pub fn battery_version(partition: &(impl Storage + ?Sized)) -> Result<u8> {
    let block: [u8; BATTERY_VERSION_SIZE] = read_block(partition, BATTERY_VERSION_OFFSET)?;
    Ok(block[0])
}

/// Returns the lot of the battery, whose text tells who made it. The rest is zero.
///
/// Fails like [`battery_version`].
#[doc(alias = "GetBatteryVendor")]
pub fn battery_vendor(partition: &(impl Storage + ?Sized)) -> Result<[u8; BATTERY_VENDOR_SIZE]> {
    let lot: [u8; BATTERY_LOT_SIZE] = read_block(partition, BATTERY_LOT_OFFSET)?;
    let mut vendor = [0; BATTERY_VENDOR_SIZE];
    let text = lot[..BATTERY_VENDOR_SIZE - 1]
        .iter()
        .take_while(|byte| **byte != 0);
    for (output, byte) in vendor.iter_mut().zip(text) {
        *output = *byte;
    }
    Ok(vendor)
}

#[doc(alias = "ReadCalibrationBlock")]
fn read_block<const N: usize>(partition: &(impl Storage + ?Sized), offset: i64) -> Result<[u8; N]> {
    let mut block = [0; N];
    partition.read(offset, &mut block)?;
    match block.split_last_chunk() {
        Some((data, checksum)) if crc16(data) == u16::from_le_bytes(*checksum) => Ok(block),
        _ => Err(cal::CALIBRATION_DATA_CRC_ERROR),
    }
}

/// CRC-16 with the reflected polynomial 0xA001, which here starts with 0x55AA.
#[doc(alias = "CalculateCrc16")]
fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0x55AA, |crc, byte| {
        (0..8).fold(crc ^ u16::from(*byte), |crc, _| {
            (crc >> 1) ^ (if crc & 1 != 0 { 0xA001 } else { 0 })
        })
    })
}
