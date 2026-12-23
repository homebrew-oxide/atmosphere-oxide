// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Questions about the console and about the monitor.

use ams_common::{RELEASE_VERSION, SUPPORTED_HOS_VERSION, TargetFirmware};
use ams_exo_boot::page_table::PAGE_SIZE;
use ams_exo_boot::{
    ConfigurationFlags, EmummcPath, EmummcStorage, MemoryArrange, MemoryMode, MemorySize,
};
use ams_exo_soc::fuse::{DramId, SocType, expected_fuse_version};

use super::{Arguments, CallError, ensure};
use crate::interrupt::SECURITY_ENGINE_USER_INTERRUPT;
use crate::platform::Platform;
use crate::{Exit, Monitor};

/// The commit that the build comes from, or zero if the build has none.
const GIT_HASH: u64 = match option_env!("ATMOSPHERE_GIT_HASH") {
    Some(hash) => parse_hash(hash),
    None => 0,
};

const fn parse_hash(text: &str) -> u64 {
    match u64::from_str_radix(text, 16) {
        Ok(hash) => hash,
        Err(_) => panic!("ATMOSPHERE_GIT_HASH must have up to 16 hexadecimal digits"),
    }
}

/// What a question is about.
#[doc(alias = "ConfigItem")]
mod item {
    pub const DISABLE_PROGRAM_VERIFICATION: u32 = 1;
    pub const DRAM_ID: u32 = 2;
    pub const SECURITY_ENGINE_INTERRUPT_NUMBER: u32 = 3;
    pub const FUSE_VERSION: u32 = 4;
    pub const HARDWARE_TYPE: u32 = 5;
    pub const HARDWARE_STATE: u32 = 6;
    pub const IS_RECOVERY_BOOT: u32 = 7;
    pub const DEVICE_ID: u32 = 8;
    pub const BOOT_REASON: u32 = 9;
    pub const MEMORY_MODE: u32 = 10;
    pub const IS_DEVELOPMENT_FUNCTION_ENABLED: u32 = 11;
    pub const KERNEL_CONFIGURATION: u32 = 12;
    pub const IS_CHARGER_HIZ_MODE_ENABLED: u32 = 13;
    pub const RETAIL_INTERACTIVE_DISPLAY_STATE: u32 = 14;
    pub const REGULATOR_TYPE: u32 = 15;
    pub const DEVICE_UNIQUE_KEY_GENERATION: u32 = 16;
    pub const PACKAGE2_HASH: u32 = 17;
    pub const UNKNOWN_18: u32 = 18;

    // Only Atmosphère has the rest.
    pub const EXOSPHERE_API_VERSION: u32 = 65000;
    pub const EXOSPHERE_NEEDS_REBOOT: u32 = 65001;
    pub const EXOSPHERE_NEEDS_SHUTDOWN: u32 = 65002;
    pub const EXOSPHERE_GIT_COMMIT_HASH: u32 = 65003;
    pub const EXOSPHERE_HAS_RCM_BUG_PATCH: u32 = 65004;
    pub const EXOSPHERE_BLANK_PROD_INFO: u32 = 65005;
    pub const EXOSPHERE_ALLOW_CAL_WRITES: u32 = 65006;
    pub const EXOSPHERE_EMUMMC_TYPE: u32 = 65007;
    pub const EXOSPHERE_PAYLOAD_ADDRESS: u32 = 65008;
    pub const EXOSPHERE_LOG_CONFIGURATION: u32 = 65009;
    pub const EXOSPHERE_FORCE_ENABLE_USB_30: u32 = 65010;
    pub const EXOSPHERE_SUPPORTED_HOS_VERSION: u32 = 65011;
    pub const EXOSPHERE_APPROXIMATE_API_VERSION: u32 = 65012;
}

/// How the system wants the console to restart.
#[doc(alias = "UserRebootType")]
mod reboot_type {
    pub const NONE: u32 = 0;
    pub const TO_RCM: u32 = 1;
    pub const TO_PAYLOAD: u32 = 2;
    pub const TO_FATAL_ERROR: u32 = 3;
    pub const BY_PMIC: u32 = 4;
}

#[doc(alias = "MemoryModes")]
const MEMORY_MODES: [MemoryMode; 7] = [
    MemoryMode::AUTO,
    MemoryMode::NORMAL_4GB,
    MemoryMode::APPLET_DEV_4GB,
    MemoryMode::SYSTEM_DEV_4GB,
    MemoryMode::NORMAL_6GB,
    MemoryMode::APPLET_DEV_6GB,
    MemoryMode::NORMAL_8GB,
];

#[doc(alias = "DramIdToMemorySize")]
const fn dram_size(id: DramId) -> MemorySize {
    match id {
        DramId::ICOSA_SAMSUNG_6GB => MemorySize::Size6Gb,
        DramId::IOWA_SAMSUNG_8GB
        | DramId::HOAG_SAMSUNG_8GB
        | DramId::IOWA_SAMSUNG_1Y_8GB_X
        | DramId::HOAG_SAMSUNG_1Y_8GB_X
        | DramId::AULA_SAMSUNG_1Y_8GB_X => MemorySize::Size8Gb,
        _ => MemorySize::Size4Gb,
    }
}

/// Returns the mode that fits to the memory of the console.
#[doc(alias = "GetMemoryMode")]
#[doc(alias = "SanitizeMemoryMode")]
fn available_memory_mode(wanted: MemoryMode, size: MemorySize) -> MemoryMode {
    if wanted == MemoryMode::AUTO || !MEMORY_MODES.contains(&wanted) {
        MemoryMode::new(size, MemoryArrange::Normal)
    } else if wanted.size_bits() <= size as u8 {
        wanted
    } else {
        MemoryMode::new(size, MemoryArrange::Normal)
    }
}

impl<P: Platform> Monitor<P> {
    /// Returns the mode from the boot configuration, if it counts.
    fn configured_memory_mode(&self) -> Option<MemoryMode> {
        let data = &self.context.boot_config.data;
        let flags = self.context.secmon.flags;
        let is_enabled = data.is_development_function_enabled()
            || flags.contains(ConfigurationFlags::BOOT_CONFIG_MEMORY_MODE_ENABLED);
        is_enabled.then(|| available_memory_mode(data.memory_mode(), self.physical_memory_size()))
    }

    fn memory_mode(&self) -> MemoryMode {
        self.configured_memory_mode()
            .unwrap_or(MemoryMode::NORMAL_4GB)
    }

    #[doc(alias = "GetKernelConfiguration")]
    fn kernel_configuration(&self) -> u32 {
        const ENABLE_USER_EXCEPTION_HANDLERS: u32 = 1 << 1;
        const ENABLE_USER_PMU_ACCESS: u32 = 1 << 2;

        let data = &self.context.boot_config.data;
        let flags = self.context.secmon.flags;
        let mut value = u32::from(self.memory_mode().size_bits() & 0b11) << 16;
        if data.is_development_function_enabled() {
            value |= u32::from(data.kernel_flags0()) << 8 | u32::from(data.kernel_flags1());
        }
        if !flags.contains(ConfigurationFlags::DISABLE_USER_MODE_EXCEPTION_HANDLERS) {
            value |= ENABLE_USER_EXCEPTION_HANDLERS;
        }
        if flags.contains(ConfigurationFlags::ENABLE_USER_MODE_PERFORMANCE_COUNTER_ACCESS) {
            value |= ENABLE_USER_PMU_ACCESS;
        }
        value
    }

    /// Returns the memory chips. If somebody has put larger ones in, this is
    /// not what the fuses say.
    #[doc(alias = "GetDramIdAdjusted")]
    fn dram_id(&self) -> DramId {
        let id = self.devices.fuses.dram_id();
        assert!((id.0 as usize) < DramId::COUNT, "unknown memory chips");
        let expected = dram_size(id) as u8;
        let size = self.physical_memory_size() as u8;
        assert!(expected <= size, "too little memory");
        if expected == size {
            id
        } else if self.context.secmon.soc_type() == SocType::Erista {
            DramId::ICOSA_SAMSUNG_6GB
        } else {
            DramId::IOWA_SAMSUNG_1Y_8GB_X
        }
    }

    fn api_version(&self) -> u64 {
        let version = RELEASE_VERSION;
        u64::from(version.major) << 56
            | u64::from(version.minor) << 48
            | u64::from(version.micro) << 40
            | u64::from(self.context.secmon.key_generation) << 32
            | u64::from(self.target_firmware().raw())
    }

    #[doc(alias = "GetConfig")]
    pub(super) fn get_config(
        &mut self,
        arguments: &mut Arguments,
        is_kernel: bool,
    ) -> Result<(), CallError> {
        let item = arguments.0[1] as u32;
        if item == item::PACKAGE2_HASH {
            ensure(self.is_recovery_boot(), CallError::InvalidArgument)?;
            arguments.set_output(&self.package2_hash);
            return Ok(());
        }

        let fuses = &self.devices.fuses;
        let boot_config = &self.context.boot_config;
        let secmon = &self.context.secmon;
        let has_flag = |flag| u64::from(secmon.flags.contains(flag));
        arguments.0[1] = match item {
            item::DISABLE_PROGRAM_VERIFICATION => {
                let is_disabled = boot_config.signed_data.is_program_verification_disabled();
                is_disabled.into()
            }
            item::DRAM_ID => self.dram_id().0.into(),
            item::SECURITY_ENGINE_INTERRUPT_NUMBER => SECURITY_ENGINE_USER_INTERRUPT as u64,
            item::FUSE_VERSION => expected_fuse_version(self.target_firmware()).into(),
            item::HARDWARE_TYPE => fuses.hardware_type() as u64,
            item::HARDWARE_STATE => fuses.hardware_state() as u64,
            item::IS_RECOVERY_BOOT => self.is_recovery_boot().into(),
            item::DEVICE_ID => fuses.device_id(),
            item::BOOT_REASON => {
                let is_available = self.target_firmware() < TargetFirmware::V4_0_0;
                ensure(is_available, CallError::InvalidArgument)?;
                self.deprecated_boot_reason.into()
            }
            item::MEMORY_MODE => self.memory_mode().0.into(),
            item::IS_DEVELOPMENT_FUNCTION_ENABLED => {
                let flag = match is_kernel {
                    true => ConfigurationFlags::DEVELOPMENT_FUNCTION_ENABLED_FOR_KERNEL,
                    false => ConfigurationFlags::DEVELOPMENT_FUNCTION_ENABLED_FOR_USER,
                };
                has_flag(flag) | u64::from(boot_config.data.is_development_function_enabled())
            }
            item::KERNEL_CONFIGURATION => self.kernel_configuration().into(),
            item::IS_CHARGER_HIZ_MODE_ENABLED => self.is_charger_high_impedance_enabled.into(),
            item::RETAIL_INTERACTIVE_DISPLAY_STATE => fuses.is_retail_interactive_display().into(),
            item::REGULATOR_TYPE => fuses.regulator() as u64,
            item::DEVICE_UNIQUE_KEY_GENERATION => fuses.device_unique_key_generation().into(),
            item::UNKNOWN_18 => boot_config.data.unknown_70,

            item::EXOSPHERE_API_VERSION => {
                let is_known = is_kernel || self.is_target_firmware_final;
                ensure(is_known, CallError::NotInitialized)?;
                self.api_version()
            }
            item::EXOSPHERE_APPROXIMATE_API_VERSION => {
                ensure(!self.is_target_firmware_final, CallError::Busy)?;
                self.api_version()
            }
            // The answer is always that nothing is on its way.
            item::EXOSPHERE_NEEDS_REBOOT | item::EXOSPHERE_NEEDS_SHUTDOWN => 0,
            item::EXOSPHERE_GIT_COMMIT_HASH => GIT_HASH,
            item::EXOSPHERE_HAS_RCM_BUG_PATCH => fuses
                .has_rcm_vulnerability_patch(&self.devices.timer)
                .into(),
            item::EXOSPHERE_BLANK_PROD_INFO => {
                has_flag(ConfigurationFlags::SHOULD_USE_BLANK_CALIBRATION_BINARY)
            }
            item::EXOSPHERE_ALLOW_CAL_WRITES => {
                has_flag(ConfigurationFlags::ALLOW_WRITING_TO_CALIBRATION_BINARY_SYSMMC)
                    | u64::from(self.context.emummc.is_active())
            }
            item::EXOSPHERE_EMUMMC_TYPE => self.context.emummc.is_active().into(),
            item::EXOSPHERE_PAYLOAD_ADDRESS => {
                self.payload_address.ok_or(CallError::NotInitialized)?
            }
            item::EXOSPHERE_LOG_CONFIGURATION => {
                u64::from(secmon.log_port_number()) << 32 | u64::from(secmon.log_baud_rate)
            }
            item::EXOSPHERE_FORCE_ENABLE_USB_30 => has_flag(ConfigurationFlags::FORCE_ENABLE_USB30),
            item::EXOSPHERE_SUPPORTED_HOS_VERSION => {
                let version = SUPPORTED_HOS_VERSION;
                u64::from(version.major) << 24
                    | u64::from(version.minor) << 16
                    | u64::from(version.micro) << 8
            }
            _ => return Err(CallError::InvalidArgument),
        };
        Ok(())
    }

    #[doc(alias = "SetConfig")]
    pub(super) fn set_config(&mut self, arguments: &Arguments) -> Result<Option<Exit>, CallError> {
        let [_, item, address, value, ..] = arguments.0;
        match item as u32 {
            item::IS_CHARGER_HIZ_MODE_ENABLED => {
                self.is_charger_high_impedance_enabled = value != 0;
            }
            item::EXOSPHERE_API_VERSION => {
                ensure(!self.is_target_firmware_final, CallError::Busy)?;
                let target = TargetFirmware::from_raw(value as u32);
                self.context.secmon.set_target_firmware(target);
                self.is_target_firmware_final = true;
            }
            item::EXOSPHERE_NEEDS_REBOOT => {
                let is_erista = self.context.secmon.soc_type() == SocType::Erista;
                return match value as u32 {
                    reboot_type::NONE if is_erista => Ok(None),
                    reboot_type::TO_RCM if is_erista => Ok(Some(self.reboot_to_rcm())),
                    reboot_type::TO_PAYLOAD if is_erista => Ok(Some(self.reboot_to_payload())),
                    reboot_type::TO_FATAL_ERROR => Ok(Some(self.reboot_to_fatal_error())),
                    reboot_type::BY_PMIC => self.shut_down_by_pmic(true),
                    _ => Err(CallError::InvalidArgument),
                };
            }
            item::EXOSPHERE_NEEDS_SHUTDOWN if value != 0 => return Ok(Some(self.shut_down())),
            item::EXOSPHERE_NEEDS_SHUTDOWN => {}
            item::EXOSPHERE_PAYLOAD_ADDRESS => {
                ensure(self.payload_address.is_none(), CallError::Busy)?;
                let is_valid = self.is_physical_memory(address);
                ensure(is_valid, CallError::InvalidArgument)?;
                self.payload_address = Some(address);
            }
            _ => return Err(CallError::InvalidArgument),
        }
        Ok(None)
    }

    /// Returns where the system finds its redirected eMMC. The paths go to the
    /// memory of the caller.
    #[doc(alias = "SmcGetEmummcConfig")]
    pub(super) fn get_emummc_config(&mut self, arguments: &mut Arguments) -> Result<(), CallError> {
        const PATH_SIZE: u64 = size_of::<EmummcPath>() as u64;
        let [_, storage, address, ..] = arguments.0;
        ensure(storage as u32 == 0, CallError::NotSupported)?;
        let has_room = address % PAGE_SIZE + 2 * PATH_SIZE <= PAGE_SIZE;
        ensure(has_room, CallError::InvalidArgument)?;

        arguments.0[1..].fill(0);
        let is_written = self.with_dram_page(address, |monitor, page| {
            let emummc = &monitor.context.emummc;
            let base = bytemuck::bytes_of(&emummc.base);
            arguments.set_output(base);
            let platform = &mut monitor.platform;
            let is_written = match emummc.storage().expect("unknown type of eMMC") {
                EmummcStorage::None => true,
                EmummcStorage::Partition { start_sector } => {
                    arguments.0[3] = start_sector;
                    true
                }
                EmummcStorage::Files { path } => page.write(platform, address, &path),
            };
            is_written && page.write(platform, address + PATH_SIZE, &emummc.directory_path)
        });
        ensure(is_written == Some(true), CallError::InvalidArgument)
    }
}

#[cfg(test)]
mod tests {
    use ams_exo_boot::BootloaderAttributes;
    use ams_exo_boot::EmummcConfiguration;
    use ams_exo_soc::fuse::HardwareType;
    use ams_tegra::mc;
    use bytemuck::Zeroable;

    use super::*;
    use crate::testing::Setup;

    fn call(setup: &mut Setup, call_type: u16, arguments: [u64; 4]) -> Arguments {
        let mut output = Arguments::default();
        output.0[..4].copy_from_slice(&arguments);
        assert_eq!(setup.monitor.handle_call(call_type, &mut output), None);
        output
    }

    fn get(setup: &mut Setup, item: u32) -> (u64, u64) {
        setup.monitor.platform.core = 3;
        let output = call(setup, 0, [0xC300_0002, item.into(), 0, 0]);
        (output.0[0], output.0[1])
    }

    fn get_for_kernel(setup: &mut Setup, item: u32) -> (u64, u64) {
        let output = call(setup, 1, [0xC300_0004, item.into(), 0, 0]);
        (output.0[0], output.0[1])
    }

    fn set(setup: &mut Setup, item: u32, address: u64, value: u64) -> u64 {
        let output = call(setup, 1, [0xC300_0409, item.into(), address, value]);
        output.0[0]
    }

    #[test]
    fn answers_questions_about_the_console() {
        let mut setup = Setup::new(HardwareType::Iowa, TargetFirmware::V3_0_0);
        let secmon = &mut setup.monitor.context.secmon;
        secmon.log_baud_rate = 115_200;
        secmon.flags = ConfigurationFlags::DEFAULT | ConfigurationFlags::FORCE_ENABLE_USB30;
        setup.monitor.deprecated_boot_reason = 0x1234;
        setup.monitor.context.boot_config.data.unknown_70 = 0x77;
        for (item, value) in [
            (item::DISABLE_PROGRAM_VERIFICATION, 0),
            (item::SECURITY_ENGINE_INTERRUPT_NUMBER, 44),
            (item::FUSE_VERSION, 3),
            (item::HARDWARE_TYPE, HardwareType::Iowa as u64),
            (item::HARDWARE_STATE, 1),
            (item::IS_RECOVERY_BOOT, 0),
            (item::BOOT_REASON, 0x1234),
            (item::MEMORY_MODE, 1),
            (item::IS_DEVELOPMENT_FUNCTION_ENABLED, 0),
            (item::REGULATOR_TYPE, 1),
            (item::UNKNOWN_18, 0x77),
            (item::EXOSPHERE_NEEDS_REBOOT, 0),
            (item::EXOSPHERE_HAS_RCM_BUG_PATCH, 1),
            (item::EXOSPHERE_BLANK_PROD_INFO, 0),
            (item::EXOSPHERE_ALLOW_CAL_WRITES, 0),
            (item::EXOSPHERE_LOG_CONFIGURATION, 115_200),
            (item::EXOSPHERE_FORCE_ENABLE_USB_30, 1),
            (item::EXOSPHERE_SUPPORTED_HOS_VERSION, 0x1706_0000),
        ] {
            assert_eq!(get(&mut setup, item), (0, value), "item {item}");
        }
        let development = item::IS_DEVELOPMENT_FUNCTION_ENABLED;
        assert_eq!(get_for_kernel(&mut setup, development), (0, 1));
        for item in [0, 19, 64_999, 65_013] {
            assert_eq!(get(&mut setup, item).0, 2);
        }
        let mut setup = Setup::erista();
        assert_eq!(get(&mut setup, item::BOOT_REASON).0, 2);
    }

    #[test]
    fn only_recovery_gets_the_hash_of_the_package() {
        let mut setup = Setup::erista();
        setup.monitor.package2_hash = [0x21; 32];
        let question = [0xC300_0004, item::PACKAGE2_HASH.into(), 0, 0];
        assert_eq!(call(&mut setup, 1, question).0[0], 2);
        setup.monitor.bct.bootloader_attributes = BootloaderAttributes::RECOVERY_BOOT;
        let output = call(&mut setup, 1, question);
        assert_eq!(output.0[..6], [0, HASH, HASH, HASH, HASH, 0]);
        const HASH: u64 = 0x2121_2121_2121_2121;
    }

    #[test]
    fn the_system_sets_its_version_once() {
        let mut setup = Setup::erista();
        let (version, approximate) = (
            item::EXOSPHERE_API_VERSION,
            item::EXOSPHERE_APPROXIMATE_API_VERSION,
        );
        setup.monitor.context.secmon.key_generation = 7;
        assert_eq!(get(&mut setup, version).0, 7);
        let expected = 0x010C_0307_0000_0000 | u64::from(TargetFirmware::CURRENT.raw());
        assert_eq!(get_for_kernel(&mut setup, version), (0, expected));
        assert_eq!(get(&mut setup, approximate), (0, expected));

        let new = TargetFirmware::V9_0_0.raw().into();
        assert_eq!(set(&mut setup, version, 0, new), 0);
        assert_eq!(set(&mut setup, version, 0, 5), 3);
        assert_eq!(get(&mut setup, version), (0, 0x010C_0307_0000_0000 | new));
        assert_eq!(get(&mut setup, approximate).0, 3);
    }

    #[test]
    fn memory_modes_fit_to_the_memory() {
        let mode = |wanted, size| available_memory_mode(MemoryMode(wanted), size).0;
        assert_eq!(mode(0, MemorySize::Size4Gb), 0x01);
        assert_eq!(mode(0, MemorySize::Size8Gb), 0x21);
        assert_eq!(mode(0x02, MemorySize::Size4Gb), 0x02);
        assert_eq!(mode(0x12, MemorySize::Size8Gb), 0x12);
        assert_eq!(mode(0x12, MemorySize::Size4Gb), 0x01);
        assert_eq!(mode(0x13, MemorySize::Size6Gb), 0x11);
    }

    #[test]
    fn configures_the_kernel() {
        let mut setup = Setup::erista();
        let kernel = item::KERNEL_CONFIGURATION;
        setup.monitor.context.secmon.flags = ConfigurationFlags::empty();
        assert_eq!(get_for_kernel(&mut setup, kernel), (0, 2));
        setup.monitor.context.secmon.flags =
            ConfigurationFlags::DISABLE_USER_MODE_EXCEPTION_HANDLERS
                | ConfigurationFlags::ENABLE_USER_MODE_PERFORMANCE_COUNTER_ACCESS;
        assert_eq!(get_for_kernel(&mut setup, kernel), (0, 4));

        let data = &mut setup.monitor.context.boot_config.data;
        data.flags1[0] = 1 << 1;
        data.flags0[1] = 0x5A;
        data.flags0[3] = MemoryMode::NORMAL_8GB.0;
        setup.memory_controller.preset(mc::EMEM_CFG, 0x2000);
        assert_eq!(get_for_kernel(&mut setup, kernel), (0, 0x2_5A06));
    }

    #[test]
    fn knows_consoles_with_other_memory_chips() {
        let mut setup = Setup::erista();
        assert_eq!(get(&mut setup, item::DRAM_ID), (0, 0));
        setup.memory_controller.preset(mc::EMEM_CFG, 0x2000);
        let icosa = DramId::ICOSA_SAMSUNG_6GB.0.into();
        assert_eq!(get(&mut setup, item::DRAM_ID), (0, icosa));
        let mut setup = Setup::new(HardwareType::Iowa, TargetFirmware::CURRENT);
        setup.memory_controller.preset(mc::EMEM_CFG, 0x2000);
        let iowa = DramId::IOWA_SAMSUNG_1Y_8GB_X.0.into();
        assert_eq!(get(&mut setup, item::DRAM_ID), (0, iowa));
    }

    #[test]
    fn stores_the_address_of_a_payload_once() {
        let mut setup = Setup::erista();
        let payload = item::EXOSPHERE_PAYLOAD_ADDRESS;
        assert_eq!(get(&mut setup, payload).0, 7);
        assert_eq!(set(&mut setup, payload, 0x4000_0000, 0), 2);
        assert_eq!(set(&mut setup, payload, 0x8010_0000, 0), 0);
        assert_eq!(set(&mut setup, payload, 0x8020_0000, 0), 3);
        assert_eq!(get(&mut setup, payload), (0, 0x8010_0000));
    }

    #[test]
    fn turns_the_charger_mode_on_and_off() {
        let mut setup = Setup::erista();
        let charger = item::IS_CHARGER_HIZ_MODE_ENABLED;
        assert_eq!(set(&mut setup, charger, 0, 5), 0);
        assert_eq!(get(&mut setup, charger), (0, 1));
        assert_eq!(set(&mut setup, charger, 0, 0), 0);
        assert_eq!(get(&mut setup, charger), (0, 0));
    }

    #[test]
    fn tells_where_the_replacement_for_the_emmc_is() {
        let mut setup = Setup::erista();
        let mut path = EmummcPath::zeroed();
        path[..6].copy_from_slice(b"folder");
        let configure = |setup: &mut Setup, storage| {
            let configuration = EmummcConfiguration::new(storage, 5, 6, path);
            setup.monitor.context.emummc = configuration;
        };
        let address = 0x8123_4F00;
        let question = |storage, address| [0xF000_0404, storage, address, 0];
        let header = u64::from_le_bytes(*b"EFS0\x01\0\0\0");
        let partition = EmummcStorage::Partition { start_sector: 99 };
        configure(&mut setup, partition);
        let output = call(&mut setup, 0, question(0, address));
        assert_eq!(output.0, [0, header, 6 << 32 | 5, 99, 0, 0, 0, 0]);
        let page = setup.pages.borrow()[&0x8123_4000].clone();
        assert_eq!(page[0xF00..0xF80], [0; 0x80]);
        assert_eq!(page[0xF80..], path);

        let mut files = path;
        files[6..12].copy_from_slice(b"/files");
        configure(&mut setup, EmummcStorage::Files { path: files });
        let output = call(&mut setup, 0, question(0, address));
        assert_eq!(output.0[..4], [0, header + (1 << 32), 6 << 32 | 5, 0]);
        assert_eq!(setup.pages.borrow()[&0x8123_4000][0xF00..0xF80], files);

        assert_eq!(call(&mut setup, 0, question(1, address)).0[0], 1);
        assert_eq!(call(&mut setup, 0, question(0, address + 1)).0[0], 2);
        assert_eq!(call(&mut setup, 0, question(0, 0x4000_0000)).0[0], 2);
    }
}
