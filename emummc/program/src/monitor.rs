// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) 2018 naehrwert
// Copyright (C) 2018 CTCaer
// Copyright (C) 2019 M4xw
// Copyright (c) 2019 Atmosphere-NX

//! Functions of the secure monitor.

use ams_common::FatalErrorContext;
use ams_emummc::ConfigPaths;
use ams_results::{Result, spl};
use ams_svc_user::call_secure_monitor;
use ams_svc_user::lp64::SecureMonitorArguments;

/// Where the report is kept across the reboot.
#[doc(alias = "ATMOSPHERE_FATAL_ERROR_ADDR")]
const FATAL_ERROR_ADDRESS: u64 = 0x4003_E000;

#[doc(alias = "SplConfigItem_HardwareType")]
const CONFIG_ITEM_HARDWARE_TYPE: u64 = 5;
#[doc(alias = "SplConfigItem_NeedsReboot")]
const CONFIG_ITEM_NEEDS_REBOOT: u64 = 65001;

/// The eMMC in `AmsGetEmunandConfig`.
#[doc(alias = "EXO_EMUMMC_MMC_NAND")]
const MMC_NAND: u64 = 0;

/// Calls a function and returns the registers after the result.
///
/// # Safety
///
/// The function must not break memory safety. Every address in the arguments
/// must be valid for it.
unsafe fn call<const N: usize>(function: u32, arguments: [u64; N]) -> Result<[u64; 7]> {
    let mut registers = SecureMonitorArguments::default();
    registers.r[0] = function.into();
    registers.r[1..=N].copy_from_slice(&arguments);
    // SAFETY: The caller promises this.
    unsafe { call_secure_monitor(&mut registers) };

    let [result, values @ ..] = registers.r;
    match u16::try_from(result) {
        Ok(0) => Ok(values),
        Ok(code) if code < 1 << 13 => Err(spl::MODULE.error(code)),
        _ => Err(spl::UNEXPECTED_SECURE_MONITOR_RESULT),
    }
}

#[doc(alias = "splGetHardwareType")]
#[doc(alias = "smcGetConfig")]
pub fn hardware_type() -> Result<u64> {
    // SAFETY: The function only returns a value.
    let [value, ..] = unsafe { call(0xC300_0002, [CONFIG_ITEM_HARDWARE_TYPE]) }?;
    Ok(value)
}

#[doc(alias = "smcGenerateRandomU64")]
#[doc(alias = "smcGenerateRandomBytes")]
pub fn random() -> Result<u64> {
    // SAFETY: The function returns random bytes in registers.
    let [value, ..] = unsafe { call(0xC300_0006, [size_of::<u64>() as u64]) }?;
    Ok(value)
}

/// Returns the configuration in registers and fills in the paths.
#[doc(alias = "smcGetEmummcConfig")]
pub fn emummc_config(paths: &mut ConfigPaths) -> Result<[u64; 3]> {
    let address = (&raw mut *paths).expose_provenance() as u64;
    // SAFETY: The function writes two paths to the page, for which every value
    // is valid.
    let values = unsafe { call(0xF000_0404, [MMC_NAND, address]) }?;
    let [first, second, third, ..] = values;
    Ok([first, second, third])
}

/// Changes the bits in `mask` of a register and returns the old value.
///
/// # Safety
///
/// The effects of the access must not break memory safety.
#[doc(alias = "smcReadWriteRegister")]
pub unsafe fn read_write_register(address: u64, mask: u32, value: u32) -> Result<u32> {
    // SAFETY: The caller promises this.
    let [old, ..] = unsafe { call(0xF000_0002, [address, u64::from(mask), u64::from(value)]) }?;
    Ok(old as u32)
}

/// Keeps a report for the crash screen after the next reboot.
#[doc(alias = "smcCopyToIram")]
pub fn store_report(report: &FatalErrorContext) -> Result {
    /// The source must be in one page.
    #[repr(align(0x800))]
    struct Aligned(FatalErrorContext);
    const _: () = assert!(size_of::<Aligned>() == 0x800);

    const WRITE: u64 = 1;

    let report = Aligned(*report);
    let source = (&raw const report.0).expose_provenance() as u64;
    let size = size_of::<FatalErrorContext>() as u64;
    // SAFETY: The function reads the report and writes to memory that is
    // reserved for it.
    unsafe { call(0xF000_0201, [source, FATAL_ERROR_ADDRESS, size, WRITE]) }.map(drop)
}

#[doc(alias = "smcRebootToRcm")]
pub fn reboot_to_rcm() -> Result {
    const TO_RCM: u64 = 1;

    // SAFETY: After the reboot nothing of this program is left.
    unsafe { call(0xC300_0401, [CONFIG_ITEM_NEEDS_REBOOT, 0, TO_RCM]) }.map(drop)
}
