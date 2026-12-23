// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The secure monitor, without the parts that need a real processor.
//!
//! [`Monitor`] has the state of the monitor and all that it does with devices.
//! The program around it has the entry code, the exception vectors and the
//! system registers, and gives access to them through [`platform::Platform`].

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod boot;
mod bus_security;
mod carveout;
pub mod cpu;
mod error;
pub mod interrupt;
mod key_storage;
pub mod mapping;
pub mod platform;
mod setup;
pub mod smc;
#[cfg(test)]
mod testing;

use ams_common::TargetFirmware;
use ams_exo_boot::{BctParameters, ConfigurationContext, ErrorInfo, VolatileData};
use ams_exo_se::{AesBlock, Sha256Hash};
use bytemuck::Zeroable;

use crate::carveout::{KERNEL_CARVEOUT_COUNT, KernelCarveout};
use crate::cpu::{CORE_COUNT, CoreContext};
use crate::key_storage::{ImportRsaKey, RsaModulus};
use crate::platform::{Devices, Platform};
use crate::smc::random::RandomCache;
use crate::smc::{CallKeys, Operation};

pub use bus_security::setup_dma_controllers;
pub use error::reboot_after_error;

/// What a core must do after it has given the monitor back to the other cores.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Exit {
    #[doc(alias = "PowerOffCpu")]
    PowerOffCore,
    #[doc(alias = "SaveSecureContextAndSuspend")]
    Suspend,
    /// Waits until all cores have seen the error, and starts the program that
    /// shows it.
    RunFatalProgram,
    /// Waits for the reset of the console.
    Halt,
}

/// Programs that the monitor starts on the boot processor.
#[derive(Clone, Copy, Debug)]
pub struct BootProcessorPrograms {
    /// The last program that runs before the console sleeps.
    #[doc(alias = "sc7fw")]
    pub sleep: &'static [u8],
    /// The program that shuts the console down or runs a payload.
    #[doc(alias = "rebootstub")]
    pub reboot: &'static [u8],
}

/// The state of the monitor. All cores share it.
#[derive(Debug)]
pub struct Monitor<P: Platform> {
    pub platform: P,
    pub devices: Devices<P>,
    context: &'static mut ConfigurationContext,
    random: RandomCache,
    user_page: Option<u64>,
    rsa_moduli: [RsaModulus; ImportRsaKey::COUNT],
    kernel_carveouts: [KernelCarveout; KERNEL_CARVEOUT_COUNT],
    cores: [CoreContext; CORE_COUNT],
    is_cold_boot: bool,
    key_slot_test_vector: AesBlock,
    /// Set while a call uses the security engine. Calls that finish later keep
    /// it until the normal world gets their result.
    is_engine_locked: bool,
    is_charger_high_impedance_enabled: bool,
    /// Which cores know of a fatal error on Mariko.
    fatal_core_mask: u8,
    bct: BctParameters,
    package2_hash: Sha256Hash,
    deprecated_boot_reason: u32,
    keys: &'static CallKeys,
    programs: BootProcessorPrograms,
    operation: Operation,
    /// Systems before 5.0.0 have other calls to import keys.
    has_legacy_import_calls: bool,
    /// Set when the system has said which version it has.
    #[doc(alias = "g_set_true_target_firmware")]
    is_target_firmware_final: bool,
    /// Where the system has a payload for a restart.
    payload_address: Option<u64>,
}

impl<P: Platform> Monitor<P> {
    /// The boot code calls [`setup_first`](Self::setup_first) before it uses
    /// anything else.
    pub fn new(
        platform: P,
        devices: Devices<P>,
        context: &'static mut ConfigurationContext,
        volatile_data: &'static mut VolatileData,
        keys: &'static CallKeys,
        programs: BootProcessorPrograms,
    ) -> Self {
        Self {
            platform,
            devices,
            context,
            random: RandomCache::new(&mut volatile_data.random_cache),
            user_page: None,
            rsa_moduli: [RsaModulus::EMPTY; ImportRsaKey::COUNT],
            kernel_carveouts: KernelCarveout::DEFAULT,
            cores: [CoreContext::default(); CORE_COUNT],
            is_cold_boot: true,
            key_slot_test_vector: [0; 16],
            is_engine_locked: false,
            is_charger_high_impedance_enabled: false,
            fatal_core_mask: 0,
            bct: Zeroable::zeroed(),
            package2_hash: [0; 32],
            deprecated_boot_reason: 0,
            keys,
            programs,
            operation: Operation::NONE,
            has_legacy_import_calls: false,
            is_target_firmware_final: false,
            payload_address: None,
        }
    }

    #[doc(alias = "GetTargetFirmware")]
    pub fn target_firmware(&self) -> TargetFirmware {
        self.context.secmon.target_firmware()
    }

    /// Stores the reason of an error and panics.
    #[track_caller]
    pub(crate) fn fail(&self, error: ErrorInfo, message: &'static str) -> ! {
        error::fail(self.devices.power.registers(), error, message)
    }
}
