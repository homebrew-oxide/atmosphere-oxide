// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory and the devices of the `virt` board of QEMU.

use ams_kern_core::address::PhysicalAddress;
use ams_util::GIB;

use super::{Device, KERNEL_MAP};
use crate::layout::region::RegionType;

#[doc(alias = "MainMemoryAddress")]
pub const MAIN_MEMORY_START: PhysicalAddress = PhysicalAddress::new(0x4000_0000);
#[doc(alias = "MainMemorySize")]
pub const MAIN_MEMORY_SIZE: usize = 4 * GIB;
#[doc(alias = "MainMemorySizeMax")]
pub const MAIN_MEMORY_SIZE_MAX: usize = 8 * GIB;

/// Memory that the kernel never uses. QEMU loads the kernel behind it.
#[doc(alias = "ReservedEarlyDramSize")]
pub const RESERVED_SIZE: usize = 0x8_0000;

/// The serial port that logs can go to.
pub const UARTS: [(u64, usize); 1] = [(0x0900_0000, 0x1000)];

pub const DEVICES: &[Device] = &[
    (
        0x0800_0000,
        0x1_0000,
        RegionType::INTERRUPT_DISTRIBUTOR,
        KERNEL_MAP,
    ),
    (
        0x0801_0000,
        0x1_0000,
        RegionType::INTERRUPT_CPU_INTERFACE,
        KERNEL_MAP,
    ),
];

pub const DEVICES_SINCE_2_0_0: &[Device] = &[];
pub const DEVICES_BEFORE_2_0_0: &[Device] = &[];
