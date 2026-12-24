// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory and the devices of the console.

use ams_kern_core::address::PhysicalAddress;
use ams_util::GIB;

use super::{Device, KERNEL_MAP};
use crate::layout::region::RegionType;

const NO_USER_MAP: RegionType = RegionType::NO_USER_MAP;

#[doc(alias = "MainMemoryAddress")]
pub const MAIN_MEMORY_START: PhysicalAddress = PhysicalAddress::new(0x8000_0000);
#[doc(alias = "MainMemorySize")]
pub const MAIN_MEMORY_SIZE: usize = 4 * GIB;
#[doc(alias = "MainMemorySizeMax")]
pub const MAIN_MEMORY_SIZE_MAX: usize = 8 * GIB;

/// Memory that the kernel never uses.
pub const RESERVED_SIZE: usize = 0x6_0000;

/// The serial ports that logs can go to.
pub const UARTS: [(u64, usize); 4] = [
    (0x7000_6000, 0x40),
    (0x7000_6040, 0x40),
    (0x7000_6200, 0x100),
    (0x7000_6300, 0x100),
];

pub const DEVICES: &[Device] = &[
    (
        0x7001_9000,
        0x1000,
        RegionType::MEMORY_CONTROLLER,
        NO_USER_MAP,
    ),
    (
        0x7001_C000,
        0x1000,
        RegionType::MEMORY_CONTROLLER_0,
        NO_USER_MAP,
    ),
    (
        0x7001_D000,
        0x1000,
        RegionType::MEMORY_CONTROLLER_1,
        NO_USER_MAP,
    ),
    (0x5004_0000, 0x1000, RegionType::NONE, NO_USER_MAP),
    (
        0x5004_1000,
        0x1000,
        RegionType::INTERRUPT_DISTRIBUTOR,
        KERNEL_MAP,
    ),
    (
        0x5004_2000,
        0x1000,
        RegionType::INTERRUPT_CPU_INTERFACE,
        KERNEL_MAP,
    ),
    (0x5004_3000, 0x1_D000, RegionType::NONE, NO_USER_MAP),
    // For logs that stay in the internal memory.
    (
        0x4000_0000,
        0x4_0000,
        RegionType::LEGACY_LPS_IRAM,
        KERNEL_MAP,
    ),
];

/// Processes can no longer reach the real time clock, the power management, the
/// exception vectors of the boot processor and the patches of its ROM.
pub const DEVICES_SINCE_2_0_0: &[Device] = &[
    (0x7000_E000, 0x400, RegionType::NONE, NO_USER_MAP),
    (
        0x7000_E400,
        0xC00,
        RegionType::POWER_MANAGEMENT_CONTROLLER,
        NO_USER_MAP,
    ),
    (0x6000_F000, 0x1000, RegionType::NONE, NO_USER_MAP),
    (0x6001_DC00, 0x400, RegionType::NONE, NO_USER_MAP),
];

/// The kernel itself uses these to sleep.
pub const DEVICES_BEFORE_2_0_0: &[Device] = &[
    (
        0x7000_E400,
        0xC00,
        RegionType::POWER_MANAGEMENT_CONTROLLER,
        KERNEL_MAP,
    ),
    (
        0x6000_F000,
        0x1000,
        RegionType::LEGACY_LPS_EXCEPTION_VECTORS,
        KERNEL_MAP,
    ),
    (
        0x6000_7000,
        0x1000,
        RegionType::LEGACY_LPS_FLOW_CONTROLLER,
        KERNEL_MAP,
    ),
    (
        0x6000_4000,
        0x1000,
        RegionType::LEGACY_LPS_PRIMARY_INTERRUPTS,
        KERNEL_MAP,
    ),
    (
        0x6000_1000,
        0x1000,
        RegionType::LEGACY_LPS_SEMAPHORE,
        KERNEL_MAP,
    ),
    (
        0x7001_6000,
        0x1000,
        RegionType::LEGACY_LPS_ATOMICS,
        KERNEL_MAP,
    ),
    (
        0x6000_6000,
        0x1000,
        RegionType::LEGACY_LPS_CLOCK_AND_RESET,
        KERNEL_MAP,
    ),
];
