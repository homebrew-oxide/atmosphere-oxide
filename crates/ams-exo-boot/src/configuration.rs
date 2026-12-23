// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_exo_soc::fuse::{HardwareState, HardwareType, SocType};
use ams_exo_soc::uart::Port;
use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

use crate::EmummcConfiguration;

pub const DEFAULT_LOG_BAUD_RATE: u32 = 115_200;

bitflags! {
    #[repr(transparent)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
    #[doc(alias = "SecureMonitorConfigurationFlag")]
    pub struct ConfigurationFlags: u32 {
        const DEVELOPMENT_FUNCTION_ENABLED_FOR_KERNEL = 1 << 1;
        const DEVELOPMENT_FUNCTION_ENABLED_FOR_USER = 1 << 2;
        const DISABLE_USER_MODE_EXCEPTION_HANDLERS = 1 << 3;
        const ENABLE_USER_MODE_PERFORMANCE_COUNTER_ACCESS = 1 << 4;
        const SHOULD_USE_BLANK_CALIBRATION_BINARY = 1 << 5;
        const ALLOW_WRITING_TO_CALIBRATION_BINARY_SYSMMC = 1 << 6;
        const FORCE_ENABLE_USB30 = 1 << 7;
        const BOOT_CONFIG_MEMORY_MODE_ENABLED = 1 << 8;
        const _ = !0;

        #[doc(alias = "SecureMonitorConfigurationFlag_Default")]
        const DEFAULT = Self::DEVELOPMENT_FUNCTION_ENABLED_FOR_KERNEL.bits();
    }
}

/// What the boot loader tells the secure monitor.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SecureMonitorStorageConfiguration {
    pub magic: [u8; 4],
    target_firmware: u32,
    pub flags: ConfigurationFlags,
    pub reserved_flags: u32,
    pub lcd_vendor: u16,
    pub log_port: u8,
    pub log_flags: u8,
    /// Zero stands for the default.
    pub log_baud_rate: u32,
    pub reserved: [u32; 2],
    pub emummc: EmummcConfiguration,
}

const _: () = assert!(size_of::<SecureMonitorStorageConfiguration>() == 0x130);

impl SecureMonitorStorageConfiguration {
    pub const MAGIC: [u8; 4] = *b"EXO0";

    /// Creates a configuration without flags, a log or an emuMMC.
    pub fn new(target_firmware: TargetFirmware) -> Self {
        Self {
            magic: Self::MAGIC,
            target_firmware: target_firmware.raw(),
            ..Self::zeroed()
        }
    }

    pub fn is_valid(&self) -> bool {
        self.magic == Self::MAGIC
    }

    pub const fn target_firmware(&self) -> TargetFirmware {
        TargetFirmware::from_raw(self.target_firmware)
    }
}

/// The configuration that the secure monitor keeps.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SecureMonitorConfiguration {
    target_firmware: u32,
    pub key_generation: u32,
    hardware_type: u8,
    soc_type: u8,
    hardware_state: u8,
    log_port: u8,
    pub flags: ConfigurationFlags,
    pub reserved_flags: u32,
    pub lcd_vendor: u16,
    pub log_flags: u8,
    reserved0: u8,
    pub log_baud_rate: u32,
    reserved1: [u32; 25],
}

const _: () = assert!(size_of::<SecureMonitorConfiguration>() == 0x80);

impl Default for SecureMonitorConfiguration {
    #[doc(alias = "DefaultSecureMonitorConfiguration")]
    fn default() -> Self {
        Self {
            target_firmware: TargetFirmware::CURRENT.raw(),
            log_port: Port::DEBUG as u8,
            flags: ConfigurationFlags::DEFAULT,
            log_baud_rate: DEFAULT_LOG_BAUD_RATE,
            ..Self::zeroed()
        }
    }
}

impl SecureMonitorConfiguration {
    #[doc(alias = "CopyFrom")]
    pub fn copy_from(&mut self, storage: &SecureMonitorStorageConfiguration) {
        self.target_firmware = storage.target_firmware;
        self.flags = storage.flags;
        self.reserved_flags = storage.reserved_flags;
        self.lcd_vendor = storage.lcd_vendor;
        self.log_port = storage.log_port;
        self.log_flags = storage.log_flags;
        self.log_baud_rate = match storage.log_baud_rate {
            0 => DEFAULT_LOG_BAUD_RATE,
            rate => rate,
        };
    }

    #[doc(alias = "SetFuseInfo")]
    pub fn set_fuse_info(&mut self, hardware_type: HardwareType, state: HardwareState) {
        self.hardware_type = hardware_type as u8;
        self.soc_type = hardware_type.soc_type() as u8;
        self.hardware_state = state as u8;
    }

    pub const fn target_firmware(&self) -> TargetFirmware {
        TargetFirmware::from_raw(self.target_firmware)
    }

    pub const fn set_target_firmware(&mut self, target_firmware: TargetFirmware) {
        self.target_firmware = target_firmware.raw();
    }

    #[doc(alias = "GetHardwareType")]
    pub const fn hardware_type(&self) -> HardwareType {
        match self.hardware_type {
            0 => HardwareType::Icosa,
            1 => HardwareType::Copper,
            2 => HardwareType::Hoag,
            3 => HardwareType::Iowa,
            4 => HardwareType::Calcio,
            5 => HardwareType::Aula,
            _ => HardwareType::Undefined,
        }
    }

    #[doc(alias = "GetSocType")]
    pub const fn soc_type(&self) -> SocType {
        match self.soc_type {
            0 => SocType::Erista,
            1 => SocType::Mariko,
            _ => SocType::Undefined,
        }
    }

    #[doc(alias = "GetHardwareState")]
    pub const fn hardware_state(&self) -> HardwareState {
        match self.hardware_state {
            0 => HardwareState::Development,
            1 => HardwareState::Production,
            _ => HardwareState::Undefined,
        }
    }

    pub const fn is_production(&self) -> bool {
        !matches!(self.hardware_state(), HardwareState::Development)
    }

    /// Returns the port as the boot loader has set it.
    pub const fn log_port_number(&self) -> u8 {
        self.log_port
    }

    /// Returns nothing if the boot loader has asked for a port that does not
    /// exist.
    #[doc(alias = "GetLogPort")]
    pub const fn log_port(&self) -> Option<Port> {
        match self.log_port {
            0 => Some(Port::A),
            1 => Some(Port::B),
            2 => Some(Port::C),
            _ => None,
        }
    }

    #[doc(alias = "Flag_Inverted")]
    pub const fn is_log_inverted(&self) -> bool {
        self.log_flags & 1 != 0
    }
}
