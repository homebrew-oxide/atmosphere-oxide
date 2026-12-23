// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Settings on the SD card that change how the system starts.

use ams_common::TargetFirmware;
use ams_exo_boot::{
    ConfigurationFlags, DEFAULT_LOG_BAUD_RATE, EmummcConfiguration,
    SecureMonitorStorageConfiguration,
};
use ams_exo_soc::fuse::expected_fuse_version;
use ams_exo_soc::uart::Port;

use crate::{Result, ini};

/// Set in the flags of the log for inverted signals.
#[doc(alias = "Flag_Inverted")]
const LOG_INVERTED: u8 = 1;

/// Returns the configuration of the secure monitor without any settings.
#[doc(alias = "ConfigureExosphere")]
pub fn default_monitor_configuration(
    firmware: TargetFirmware,
    lcd_vendor: u16,
    emummc: EmummcConfiguration,
) -> SecureMonitorStorageConfiguration {
    let mut configuration = SecureMonitorStorageConfiguration::new(firmware);
    configuration.lcd_vendor = lcd_vendor;
    configuration.emummc = emummc;
    configuration.flags = ConfigurationFlags::DEFAULT;
    configuration.log_port = Port::DEBUG as u8;
    configuration.log_baud_rate = DEFAULT_LOG_BAUD_RATE;
    configuration
}

/// Applies the settings in `exosphere.ini`.
pub fn apply_monitor_settings(
    configuration: &mut SecureMonitorStorageConfiguration,
    text: &[u8],
) -> Result<()> {
    use ConfigurationFlags as Flags;

    let has_emummc = configuration.emummc.is_active();
    for entry in ini::section(text, "exosphere")? {
        let flag = match entry.key {
            b"debugmode" => Flags::DEVELOPMENT_FUNCTION_ENABLED_FOR_KERNEL,
            b"debugmode_user" => Flags::DEVELOPMENT_FUNCTION_ENABLED_FOR_USER,
            b"disable_user_exception_handlers" => Flags::DISABLE_USER_MODE_EXCEPTION_HANDLERS,
            b"enable_user_pmu_access" => Flags::ENABLE_USER_MODE_PERFORMANCE_COUNTER_ACCESS,
            b"enable_mem_mode" => Flags::BOOT_CONFIG_MEMORY_MODE_ENABLED,
            b"blank_prodinfo_sysmmc" if !has_emummc => Flags::SHOULD_USE_BLANK_CALIBRATION_BINARY,
            b"blank_prodinfo_emummc" if has_emummc => Flags::SHOULD_USE_BLANK_CALIBRATION_BINARY,
            b"allow_writing_to_cal_sysmmc" => Flags::ALLOW_WRITING_TO_CALIBRATION_BINARY_SYSMMC,
            b"log_port" => {
                let port = entry.decimal();
                if port < 4 {
                    configuration.log_port = port as u8;
                }
                continue;
            }
            b"log_baud_rate" => {
                configuration.log_baud_rate = entry.decimal();
                continue;
            }
            b"log_inverted" => {
                if entry.is_on() {
                    configuration.log_flags |= LOG_INVERTED;
                }
                continue;
            }
            _ => continue,
        };
        configuration.flags.set(flag, entry.is_on());
    }
    Ok(())
}

/// Applies the settings in `system_settings.ini` that the secure monitor has to
/// know.
pub fn apply_system_settings(
    configuration: &mut SecureMonitorStorageConfiguration,
    text: &[u8],
) -> Result<()> {
    if ini::section(text, "usb")?
        .any(|entry| entry.key == b"usb30_force_enabled" && entry.value == b"u8!0x1")
    {
        configuration.flags |= ConfigurationFlags::FORCE_ENABLE_USB30;
    }
    Ok(())
}

/// Returns true if the system must not update the firmware of the game card
/// controller. `text` is `stratosphere.ini`, whose setting comes first.
///
/// If the console has burnt fewer fuses than its system version needs, someone
/// has avoided that on purpose. Then the older firmware should stay as well.
#[doc(alias = "IsNogcEnabled")]
pub fn keeps_game_card_firmware(
    text: &[u8],
    firmware: TargetFirmware,
    fuse_version: u32,
) -> Result<bool> {
    /// The versions that came with an update.
    const UPDATES: [TargetFirmware; 4] = [
        TargetFirmware::V4_0_0,
        TargetFirmware::V9_0_0,
        TargetFirmware::V11_0_0,
        TargetFirmware::V12_0_2,
    ];

    if let Some(entry) = ini::section(text, "stratosphere")?.find(|entry| entry.key == b"nogc") {
        return Ok(entry.is_on());
    }
    Ok(UPDATES
        .iter()
        .any(|update| firmware >= *update && fuse_version < expected_fuse_version(*update)))
}

#[cfg(test)]
mod tests {
    use ams_exo_boot::EmummcStorage;

    use super::*;
    use crate::Error;

    fn configuration(storage: EmummcStorage) -> SecureMonitorStorageConfiguration {
        let emummc = EmummcConfiguration::new(storage, 0, 5, [0; 0x80]);
        default_monitor_configuration(TargetFirmware::V10_0_0, 0x2050, emummc)
    }

    fn monitor(text: &str, storage: EmummcStorage) -> SecureMonitorStorageConfiguration {
        let mut configuration = configuration(storage);
        let text = std::format!("[exosphere]\n{text}");
        apply_monitor_settings(&mut configuration, text.as_bytes()).unwrap();
        configuration
    }

    #[test]
    fn has_defaults() {
        let configuration = monitor("", EmummcStorage::None);
        assert!(configuration.is_valid());
        assert_eq!(configuration.lcd_vendor, 0x2050);
        assert_eq!(configuration.flags.bits(), 1 << 1);
        assert_eq!(configuration.log_port, 0);
        assert_eq!(configuration.log_baud_rate, 115_200);
        assert_eq!(configuration.emummc.base.fs_version, 5);
    }

    #[test]
    fn applies_the_settings_of_the_monitor() {
        let text = "debugmode=0\ndebugmode_user=1\nenable_user_pmu_access=1\nenable_mem_mode=1\nlog_port=2\nlog_baud_rate=9600\nlog_inverted=1\ndisable_user_exception_handlers=1\nallow_writing_to_cal_sysmmc=1\n";
        let configuration = monitor(text, EmummcStorage::None);
        assert_eq!(configuration.flags.bits(), 0b1_0101_1100);
        assert_eq!((configuration.log_port, configuration.log_flags), (2, 1));
        assert_eq!(configuration.log_baud_rate, 9600);
        assert_eq!(monitor("log_port=4\n", EmummcStorage::None).log_port, 0);
        let configuration = monitor("debugmode_user=1\ndebugmode_user=0\n", EmummcStorage::None);
        assert_eq!(configuration.flags, ConfigurationFlags::DEFAULT);
    }

    #[test]
    fn hides_the_calibration_only_where_it_is_asked_for() {
        let blank = ConfigurationFlags::SHOULD_USE_BLANK_CALIBRATION_BINARY;
        let partition = EmummcStorage::Partition { start_sector: 1 };
        for (key, real, emummc) in [
            ("blank_prodinfo_sysmmc", true, false),
            ("blank_prodinfo_emummc", false, true),
        ] {
            let text = std::format!("{key}=1\n");
            let is_blank = |storage| monitor(&text, storage).flags.contains(blank);
            assert_eq!(is_blank(EmummcStorage::None), real);
            assert_eq!(is_blank(partition), emummc);
        }
    }

    #[test]
    fn applies_the_usb_setting() {
        let usb30 = |text: &str| {
            let mut configuration = configuration(EmummcStorage::None);
            apply_system_settings(&mut configuration, text.as_bytes())?;
            let flag = ConfigurationFlags::FORCE_ENABLE_USB30;
            Ok(configuration.flags.contains(flag))
        };
        assert_eq!(usb30("[usb]\nusb30_force_enabled = u8!0x1\n"), Ok(true));
        assert_eq!(usb30("[usb]\nusb30_force_enabled = u8!0x0\n"), Ok(false));
        assert_eq!(usb30("[x]\nusb30_force_enabled = u8!0x1\n"), Ok(false));
        assert_eq!(usb30("usb30"), Err(Error::DamagedConfiguration));
    }

    #[test]
    fn decides_about_the_game_card_firmware() {
        let keeps = |text: &str, firmware, fuses| {
            keeps_game_card_firmware(text.as_bytes(), firmware, fuses).unwrap()
        };
        let (old, new) = (TargetFirmware::V3_0_2, TargetFirmware::V12_1_0);
        let enough = expected_fuse_version(new);
        assert!(!keeps("", new, enough));
        assert!(keeps("", new, 13));
        assert!(!keeps("", old, 0));
        assert!(keeps("", TargetFirmware::V4_1_0, 4));
        assert!(!keeps("", TargetFirmware::V4_1_0, 5));
        assert!(!keeps("[stratosphere]\nnogc = 0\nnogc = 1\n", new, 0));
        assert!(keeps("[stratosphere]\nnogc = 1\n", old, enough));
    }
}
