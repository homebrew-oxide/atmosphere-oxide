// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Finding out the version of the system.

use ams_common::TargetFirmware;

fn major(version: TargetFirmware) -> u32 {
    version.raw() >> 24
}

/// Returns whether the program can try to run on a version. New versions with a known major and
/// minor number are fine, because the last number never changes interfaces.
fn is_supported(version: TargetFirmware) -> bool {
    let newest = TargetFirmware::CURRENT;
    let minor = |version: TargetFirmware| version.raw() >> 16;
    version <= newest || minor(version) <= minor(newest) && major(version) == major(newest)
}

/// Returns whether a version can be the exact one after an approximation.
fn refines(version: TargetFirmware, approximation: TargetFirmware) -> bool {
    version >= approximation && major(version) == major(approximation)
}

#[cfg(target_os = "horizon")]
pub use horizon::{detect, update_approximate_target_firmware, update_target_firmware};

#[cfg(target_os = "horizon")]
mod horizon {
    use ams_os::{expect_success, set_target_firmware, target_firmware};
    use ams_results::spl;
    use ams_svc::{Handle, InfoType};
    use ams_svc_user::{info, sleep_thread};

    use super::*;
    use crate::exosphere::{ApiInfo, try_api_info, try_approximate_api_info};

    /// The programs that run before the exact version is known: `ncm`, `pm`, `sm`, `boot` and `spl`.
    #[doc(alias = "CanAllowTemporaryApproximateVersion")]
    const EARLY_PROGRAMS: [u64; 5] = [
        0x0100_0000_0000_0002,
        0x0100_0000_0000_0003,
        0x0100_0000_0000_0004,
        0x0100_0000_0000_0005,
        0x0100_0000_0000_0028,
    ];

    #[doc(alias = "GetExosphereApiInfo")]
    fn wait_for_api_info(allow_approximate: bool) -> ApiInfo {
        loop {
            match try_api_info() {
                Err(spl::SECURE_MONITOR_NOT_INITIALIZED) => {}
                info => return expect_success(info),
            }
            if allow_approximate {
                match try_approximate_api_info() {
                    Err(spl::SECURE_MONITOR_BUSY) => {}
                    info => return expect_success(info),
                }
            }
            sleep_thread(25_000_000);
        }
    }

    /// Waits until the secure monitor knows the version.
    #[doc(alias = "InitializeVersionInternal")]
    pub fn detect() -> TargetFirmware {
        let program = expect_success(info(InfoType::PROGRAM_ID, Handle::CURRENT_PROCESS, 0));
        let version = wait_for_api_info(EARLY_PROGRAMS.contains(&program)).target_firmware();
        assert!(is_supported(version), "unknown system version {version:?}");
        version
    }

    /// Asks for the exact version again, after [`exosphere::set_target_firmware`].
    ///
    /// [`exosphere::set_target_firmware`]: crate::exosphere::set_target_firmware
    #[doc(alias = "SetNonApproximateVersionInternal")]
    pub fn update_target_firmware() {
        update(wait_for_api_info(false));
    }

    /// Asks for the version again, where another approximation is enough.
    pub fn update_approximate_target_firmware() {
        update(wait_for_api_info(true));
    }

    fn update(info: ApiInfo) {
        let version = info.target_firmware();
        assert!(is_supported(version), "unknown system version {version:?}");
        assert!(refines(version, target_firmware()));
        set_target_firmware(version);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_known_versions_and_their_updates() {
        assert!(is_supported(TargetFirmware::V1_0_0));
        assert!(is_supported(TargetFirmware::CURRENT));
        assert!(is_supported(TargetFirmware::V23_6_0));
        assert!(is_supported(TargetFirmware::new(23, 6, 9)));
        assert!(!is_supported(TargetFirmware::new(23, 7, 0)));
        assert!(!is_supported(TargetFirmware::new(24, 0, 0)));
    }

    #[test]
    fn exact_version_is_in_the_same_series() {
        let approximation = TargetFirmware::V9_0_0;
        assert!(refines(TargetFirmware::V9_0_0, approximation));
        assert!(refines(TargetFirmware::V9_2_0, approximation));
        assert!(!refines(TargetFirmware::V8_1_1, approximation));
        assert!(!refines(TargetFirmware::V10_0_0, approximation));
    }
}
