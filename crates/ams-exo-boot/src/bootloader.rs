// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use bitflags::bitflags;
use bytemuck::{Pod, Zeroable};

/// What the boot loader has done. States are in order.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Pod, Zeroable)]
pub struct BootloaderState(pub u32);

impl BootloaderState {
    pub const START: Self = Self(0);
    pub const LOADED_BOOT_CONFIG: Self = Self(1);
    pub const INITIALIZED_DRAM: Self = Self(2);
    pub const LOADED_PACKAGE2: Self = Self(3);
    pub const DONE: Self = Self(4);
}

#[repr(transparent)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Pod, Zeroable)]
pub struct SecureMonitorState(pub u32);

impl SecureMonitorState {
    pub const START: Self = Self(0);
    pub const INITIALIZED: Self = Self(1);
}

bitflags! {
    #[repr(transparent)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
    #[doc(alias = "BootloaderAttribute")]
    pub struct BootloaderAttributes: u32 {
        const RECOVERY_BOOT = 1 << 0;
        #[doc(alias = "BootloaderAttribute_RestrictedSmcMask")]
        const RESTRICTED_SMC = 0xF << 1;
        const _ = !0;
    }
}

impl BootloaderAttributes {
    /// Returns the bits that turn off groups of secure monitor calls.
    #[doc(alias = "BootloaderAttribute_RestrictedSmcShift")]
    pub const fn restricted_smc_mask(self) -> u32 {
        self.intersection(Self::RESTRICTED_SMC).bits() >> 1
    }
}

/// What the boot ROM found in the boot configuration table.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct BctParameters {
    pub bootloader_version: u32,
    pub bootloader_start_block: u32,
    pub bootloader_start_page: u32,
    pub bootloader_attributes: BootloaderAttributes,
}

impl BctParameters {
    pub const EMPTY: Self = Self {
        bootloader_version: 0,
        bootloader_start_block: 0,
        bootloader_start_page: 0,
        bootloader_attributes: BootloaderAttributes::empty(),
    };
}

/// The mailbox between the boot loader and the secure monitor, at the start of
/// IRAM.
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct SecureMonitorParameters {
    pub bootloader_start_time: u32,
    pub bootloader_end_time: u32,
    pub secmon_start_time: u32,
    pub secmon_end_time: u32,
    pub bct_params: BctParameters,
    pub deprecated_boot_reason_value: u32,
    pub deprecated_boot_reason_state: u8,
    pub reserved: [u8; 0xD3],
    pub bootloader_state: BootloaderState,
    pub secmon_state: SecureMonitorState,
    pub reserved2: [u8; 0x100],
}

const _: () = {
    assert!(size_of::<SecureMonitorParameters>() == 0x200);
    assert!(core::mem::offset_of!(SecureMonitorParameters, bct_params) == 0x10);
    assert!(core::mem::offset_of!(SecureMonitorParameters, bootloader_state) == 0xF8);
    assert!(core::mem::offset_of!(SecureMonitorParameters, secmon_state) == 0xFC);
};
