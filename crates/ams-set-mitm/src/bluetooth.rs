// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The list of Bluetooth devices on the SD card, for all systems on it.
//!
//! The file has the number of devices and then the devices, the newest ones last. All of them have
//! the format of 13.0.0, where the name is in another place.

use alloc::vec::Vec;

use ams_diag::log;
use ams_fs::{OpenMode, Path, WriteOption};
use ams_mitm_core::sd_card;
use ams_os::target_firmware;
use ams_results::sm::mitm::SHOULD_FORWARD_TO_SESSION;
use ams_results::{Result, fs};
use ams_settings::BluetoothDevicesSettings;
use ams_sf::TargetFirmware;
use bytemuck::Zeroable;

#[doc(alias = "ExternalBluetoothDatabasePath")]
const PATH: Path<'static> = Path::from_static("/atmosphere/bluetooth_devices.db");

const HEADER_SIZE: usize = size_of::<u64>();
const DEVICE_SIZE: usize = size_of::<BluetoothDevicesSettings>();

/// Returns empty devices. The client chooses the number, and without so much memory the request goes
/// to the system.
pub(crate) fn allocate(count: usize) -> Result<Vec<BluetoothDevicesSettings>> {
    let mut devices = Vec::new();
    let reserved = devices.try_reserve_exact(count);
    reserved.map_err(|_| SHOULD_FORWARD_TO_SESSION)?;
    devices.resize(count, BluetoothDevicesSettings::zeroed());
    Ok(devices)
}

fn has_old_names() -> bool {
    target_firmware() < TargetFirmware::V13_0_0
}

/// Moves a name to the other place, or the start of it if there is less space.
fn move_name(source: &mut [u8], target: &mut [u8]) {
    let end = source.iter().position(|&byte| byte == 0);
    let len = end.unwrap_or(source.len()).min(target.len() - 1);
    target[..len].copy_from_slice(&source[..len]);
    target[len] = 0;
    source.fill(0);
}

/// Returns the newest devices in the file, or `None` if there is no file.
#[doc(alias("ReadExternalBluetoothDatabase", "HasExternalBluetoothDatabase"))]
pub(crate) fn load(max_count: usize) -> Result<Option<Vec<BluetoothDevicesSettings>>> {
    let file = match sd_card::file_system()?.open_file(PATH, OpenMode::READ) {
        Err(error) if error.code() == fs::PATH_NOT_FOUND => return Ok(None),
        file => file?,
    };
    let mut total = 0;
    file.read_exact(0, bytemuck::bytes_of_mut(&mut total))?;
    let count = usize::try_from(total).map_or(max_count, |total| total.min(max_count));
    let skipped = (total - count as u64).checked_mul(DEVICE_SIZE as u64);
    let offset = skipped.and_then(|size| i64::try_from(size).ok()?.checked_add(HEADER_SIZE as i64));

    let mut devices = allocate(count)?;
    file.read_exact(
        offset.ok_or(fs::OUT_OF_RANGE)?,
        bytemuck::cast_slice_mut(&mut devices),
    )?;
    if has_old_names() {
        for device in &mut devices {
            move_name(&mut device.name2, &mut device.name);
        }
    }
    Ok(Some(devices))
}

/// Writes the devices to the file. An error only goes to the log, because the system has them too.
#[doc(alias = "StoreExternalBluetoothDatabase")]
pub(crate) fn back_up(devices: &[BluetoothDevicesSettings]) {
    if let Err(error) = store(devices) {
        log!("cannot save the Bluetooth devices: {error}");
    }
}

fn store(devices: &[BluetoothDevicesSettings]) -> Result {
    let mut devices = devices.to_vec();
    if has_old_names() {
        for device in &mut devices {
            move_name(&mut device.name, &mut device.name2);
        }
    }
    let size = HEADER_SIZE + devices.len() * DEVICE_SIZE;
    let file = sd_card::create_and_open(&*sd_card::file_system()?, PATH, size as i64)?;
    let count = (devices.len() as u64).to_le_bytes();
    file.write(0, &count, WriteOption::empty())?;
    let devices = bytemuck::cast_slice(&devices);
    file.write(HEADER_SIZE as i64, devices, WriteOption::FLUSH)
}
