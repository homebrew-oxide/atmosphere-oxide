// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the secure monitor adds to the one of the console.

use core::fmt;

use ams_common::{TargetFirmware, Version};
use ams_results::{Result, spl};

/// What the secure monitor tells about itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ApiInfo(u64);

impl ApiInfo {
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the release that the monitor belongs to.
    #[doc(alias = "GetVersion")]
    pub const fn version(self) -> Version {
        let [.., micro, minor, major] = self.0.to_le_bytes();
        Version::new(major, minor, micro)
    }

    /// Returns the version of the system.
    #[doc(alias = "GetTargetFirmware")]
    pub const fn target_firmware(self) -> TargetFirmware {
        TargetFirmware::from_raw(self.0 as u32)
    }

    #[doc(alias = "GetMasterKeyRevision")]
    pub const fn master_key_revision(self) -> u8 {
        (self.0 >> 32) as u8
    }
}

impl fmt::Debug for ApiInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiInfo")
            .field("version", &self.version())
            .field("target_firmware", &self.target_firmware())
            .field("master_key_revision", &self.master_key_revision())
            .finish()
    }
}

/// Returns a release as the number that crash reports contain.
#[doc(alias = "exosphere::GetVersion")]
pub const fn api_version(version: Version) -> u32 {
    u32::from_be_bytes([0, version.major, version.minor, version.micro])
}

/// Turns the result of a monitor call into one of a service.
#[doc(alias = "ConvertResult")]
#[cfg_attr(not(target_os = "horizon"), allow(dead_code))]
fn check(result: u64) -> Result {
    match result {
        0 => Ok(()),
        1 => Err(spl::SECURE_MONITOR_NOT_SUPPORTED),
        2 => Err(spl::SECURE_MONITOR_INVALID_ARGUMENT),
        3 => Err(spl::SECURE_MONITOR_BUSY),
        4 => Err(spl::SECURE_MONITOR_NO_ASYNC_OPERATION),
        5 => Err(spl::SECURE_MONITOR_INVALID_ASYNC_OPERATION),
        6 => Err(spl::SECURE_MONITOR_NOT_PERMITTED),
        7 => Err(spl::SECURE_MONITOR_NOT_INITIALIZED),
        _ => Err(spl::UNEXPECTED_SECURE_MONITOR_RESULT),
    }
}

#[cfg(target_os = "horizon")]
mod calls {
    use ams_os::{abort_with, expect_success};
    use ams_results::exosphere;
    use ams_svc::lp64::SecureMonitorArguments;
    use ams_svc_user::call_secure_monitor;

    use super::*;

    const SET_CONFIG: u64 = 0xC300_0401;
    const GET_CONFIG: u64 = 0xC300_0002;
    const IRAM_COPY: u64 = 0xF000_0201;

    const DEVICE_ID: u32 = 8;
    const API_VERSION: u32 = 65000;
    const NEEDS_REBOOT: u32 = 65001;
    const NEEDS_SHUTDOWN: u32 = 65002;
    const HAS_RCM_BUG_PATCH: u32 = 65004;
    const BLANK_PRODINFO: u32 = 65005;
    const ALLOW_CAL_WRITES: u32 = 65006;
    const APPROXIMATE_API_VERSION: u32 = 65012;

    /// # Safety
    ///
    /// The function must not break memory safety.
    unsafe fn call(arguments: [u64; 5]) -> Result<u64> {
        let mut registers = SecureMonitorArguments { r: [0; 8] };
        registers.r[..5].copy_from_slice(&arguments);
        // SAFETY: the caller upholds the contract.
        unsafe { call_secure_monitor(&mut registers) };
        check(registers.r[0])?;
        Ok(registers.r[1])
    }

    fn config(item: u32) -> Result<u64> {
        // SAFETY: this only reads a value.
        unsafe { call([GET_CONFIG, item.into(), 0, 0, 0]) }
    }

    fn set_config(item: u32, value: u64) -> Result {
        // SAFETY: the items in this module do not change the memory of the program.
        unsafe { call([SET_CONFIG, item.into(), 0, value, 0]) }.map(drop)
    }

    fn flag(item: u32) -> bool {
        expect_success(config(item)) != 0
    }

    pub(crate) fn try_api_info() -> Result<ApiInfo> {
        config(API_VERSION).map(ApiInfo)
    }

    /// Returns what the monitor knows before the exact version of the system is set.
    pub(crate) fn try_approximate_api_info() -> Result<ApiInfo> {
        config(APPROXIMATE_API_VERSION).map(ApiInfo)
    }

    /// Returns what the secure monitor tells about itself.
    ///
    /// # Panics
    ///
    /// Panics if it is a different monitor.
    #[doc(alias = "GetApiInfo")]
    pub fn api_info() -> ApiInfo {
        try_api_info().unwrap_or_else(|_| abort_with(exosphere::NOT_PRESENT))
    }

    /// Panics if the secure monitor is older than the program.
    #[doc(alias = "CheckApiVersion")]
    pub fn check_api_version() {
        if api_info().version() < ams_common::RELEASE_VERSION {
            abort_with(exosphere::VERSION_MISMATCH);
        }
    }

    /// Sets the exact version of the system. Only the module that starts the others may do this.
    #[doc(alias = "SetNonApproximateVersionInternal")]
    pub fn set_target_firmware(version: TargetFirmware) {
        expect_success(set_config(API_VERSION, version.raw().into()));
    }

    /// What the console does after [`force_reboot`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[repr(u64)]
    pub enum RebootTarget {
        /// The recovery mode of the processor.
        #[doc(alias = "ForceRebootToRcm")]
        Rcm = 1,
        /// The program that was copied to the internal memory of the processor.
        #[doc(alias = "ForceRebootToIramPayload")]
        IramPayload = 2,
        /// The screen with the crash report that was copied there.
        #[doc(alias = "ForceRebootToFatalError")]
        FatalError = 3,
        /// A normal start, through the power chip.
        #[doc(alias = "ForceRebootByPmic")]
        Pmic = 4,
    }

    /// Reboots the console at once.
    pub fn force_reboot(target: RebootTarget) {
        expect_success(set_config(NEEDS_REBOOT, target as u64));
    }

    /// Switches the console off at once.
    #[doc(alias = "ForceShutdown")]
    pub fn force_shutdown() {
        expect_success(set_config(NEEDS_SHUTDOWN, 1));
    }

    #[doc(alias = "IsRcmBugPatched")]
    pub fn is_rcm_bug_patched() -> bool {
        flag(HAS_RCM_BUG_PATCH)
    }

    /// Returns whether programs must not see the calibration data of the console.
    #[doc(alias = "ShouldBlankProdInfo")]
    pub fn should_blank_prodinfo() -> bool {
        flag(BLANK_PRODINFO)
    }

    #[doc(alias = "ShouldAllowWritesToProdInfo")]
    pub fn should_allow_writes_to_prodinfo() -> bool {
        flag(ALLOW_CAL_WRITES)
    }

    #[doc(alias = "GetDeviceId")]
    pub fn device_id() -> u64 {
        expect_success(config(DEVICE_ID))
    }

    /// Copies data to the internal memory of the processor. The monitor checks the range there.
    #[doc(alias = "CopyToIram")]
    pub fn copy_to_iram(address: u64, data: &[u8]) -> Result {
        let source = data.as_ptr().expose_provenance() as u64;
        // SAFETY: the monitor only reads the data.
        unsafe { call([IRAM_COPY, source, address, data.len() as u64, 1]) }.map(drop)
    }

    /// Copies data from the internal memory of the processor. The monitor checks the range there.
    #[doc(alias = "CopyFromIram")]
    pub fn copy_from_iram(data: &mut [u8], address: u64) -> Result {
        let destination = data.as_mut_ptr().expose_provenance() as u64;
        // SAFETY: the monitor writes to the borrowed memory only.
        unsafe { call([IRAM_COPY, destination, address, data.len() as u64, 0]) }.map(drop)
    }
}

#[cfg(target_os = "horizon")]
pub use calls::{
    RebootTarget, api_info, check_api_version, copy_from_iram, copy_to_iram, device_id,
    force_reboot, force_shutdown, is_rcm_bug_patched, set_target_firmware,
    should_allow_writes_to_prodinfo, should_blank_prodinfo,
};
#[cfg(target_os = "horizon")]
pub(crate) use calls::{try_api_info, try_approximate_api_info};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_has_the_expected_fields() {
        let info = ApiInfo::from_raw(0x010C_0315_1706_0000);
        assert_eq!(info.version(), Version::new(1, 12, 3));
        assert_eq!(info.master_key_revision(), 0x15);
        assert_eq!(info.target_firmware(), TargetFirmware::V23_6_0);
        assert_eq!(api_version(info.version()), 0x01_0C03);
    }

    #[test]
    fn results_of_the_monitor_map_to_those_of_the_service() {
        assert_eq!(check(0), Ok(()));
        assert_eq!(check(3), Err(spl::SECURE_MONITOR_BUSY));
        assert_eq!(check(8), Err(spl::UNEXPECTED_SECURE_MONITOR_RESULT));
    }
}
