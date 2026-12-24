// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! What the board decides about the start of the kernel.
//!
//! These functions take no locks, because the loader needs them before the caches
//! are on.

use ams_common::TargetFirmware;
use ams_kern_base::secure_monitor::{self, ConfigItem, KernelConfiguration, MemoryArrangement};
use ams_kern_memory::layout::{MAIN_MEMORY_START, PoolSizes};
use ams_svc::required_non_secure_system_memory_size as non_secure_size;

use crate::loader::MainMemory;

/// Returns whether there is memory for more threads than usual.
///
/// # Panics
///
/// Panics if the monitor does not know the setting. The other functions do the
/// same.
#[doc(alias = "ShouldIncreaseThreadResourceLimit")]
pub fn has_more_threads() -> bool {
    KernelConfiguration::get().contains(KernelConfiguration::INCREASE_THREAD_RESOURCE_LIMIT)
}

pub fn main_memory() -> MainMemory {
    MainMemory {
        start: MAIN_MEMORY_START,
        real_size: secure_monitor::real_memory_size() as usize,
        intended_size: KernelConfiguration::get().memory_size().bytes() as usize,
    }
}

/// Returns the number of the serial port that logs go to.
#[doc(alias = "GetDebugLogUartPort")]
pub fn log_port() -> usize {
    let value = secure_monitor::config(ConfigItem::ExosphereLogConfiguration);
    let value = value.expect("the monitor has settings for logs");
    usize::from((value >> 32) as u8)
}

/// Returns how the memory is shared between the pools.
///
/// `secure_size` returns how much secure memory the first processes need. Only old
/// systems depend on that.
pub fn pool_sizes(firmware: TargetFirmware, secure_size: impl FnOnce() -> usize) -> PoolSizes {
    if firmware < TargetFirmware::V5_0_0 {
        return PoolSizes::before_5_0_0(firmware, secure_size());
    }
    let arrangement = MemoryArrangement::get();
    PoolSizes::Four {
        application: arrangement.application_pool_size(),
        applet: arrangement.applet_pool_size(firmware),
        min_system_non_secure: min_non_secure_size(firmware),
    }
}

/// Returns how much memory of the system devices must be able to reach.
#[doc(alias = "GetMinimumNonSecureSystemPoolSize")]
fn min_non_secure_size(firmware: TargetFirmware) -> usize {
    if firmware >= TargetFirmware::V16_0_0 {
        non_secure_size::TOTAL_WITH_FATAL
    } else {
        non_secure_size::TOTAL
    }
}

#[cfg(test)]
mod tests {
    use ams_kern_arch::monitor;
    use ams_util::{GIB, MIB};

    use super::*;

    const GET_CONFIG: u64 = 0xC300_0004;
    const READ_WRITE_REGISTER: u64 = 0xC300_0008;

    /// The monitor of a development unit with more memory than it uses.
    fn answer(_: u16, registers: &mut [u64; 8]) {
        let [function, item, ..] = *registers;
        let value = match item {
            0x7001_9050 if function == READ_WRITE_REGISTER => 0x2000,
            item if function != GET_CONFIG => panic!("{function:#x} with {item:#x}"),
            item if item == ConfigItem::KernelConfiguration as u64 => 1 << 16 | 1 << 3,
            item if item == ConfigItem::MemoryMode as u64 => 0x12,
            item if item == ConfigItem::ExosphereLogConfiguration as u64 => 0x102_0001_C200,
            item => panic!("the kernel does not need the setting {item}"),
        };
        *registers = [0, value, 0, 0, 0, 0, 0, 0];
    }

    #[test]
    fn the_monitor_decides_about_the_memory() {
        monitor::set_handler(answer);
        assert!(has_more_threads());
        assert_eq!(log_port(), 2);
        let memory = main_memory();
        assert_eq!(memory.real_size, 8 * GIB);
        assert_eq!(memory.intended_size, 6 * GIB);
        assert_eq!(
            pool_sizes(TargetFirmware::V18_0_0, || panic!(
                "only old systems need this"
            )),
            PoolSizes::Four {
                application: 3285 * MIB,
                applet: (2193 - 40) * MIB,
                min_system_non_secure: 0x2C0_4000,
            }
        );
        assert_eq!(
            pool_sizes(TargetFirmware::V3_0_0, || 5 * MIB),
            PoolSizes::Two { secure: 38 * MIB }
        );
    }
}
