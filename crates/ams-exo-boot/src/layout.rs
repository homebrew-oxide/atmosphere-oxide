// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where the secure monitor and its helpers are in memory.
//!
//! `PHYSICAL` regions have the addresses that all processors and devices use.
//! `VIRTUAL` regions are where the secure monitor maps them.

use crate::page_table::{L1_ENTRY_SIZE, L2_ENTRY_SIZE, PAGE_SIZE};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// A part of an address space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryRegion {
    start: u64,
    size: u64,
}

impl MemoryRegion {
    pub const fn new(start: u64, size: u64) -> Self {
        assert!(start.checked_add(size).is_some());
        Self { start, size }
    }

    #[doc(alias = "GetStartAddress")]
    pub const fn start(&self) -> u64 {
        self.start
    }

    #[doc(alias = "GetEndAddress")]
    pub const fn end(&self) -> u64 {
        self.start + self.size
    }

    #[doc(alias = "GetSize")]
    pub const fn size(&self) -> u64 {
        self.size
    }

    /// Returns true if all of `other` is in this region.
    pub const fn contains(&self, other: &Self) -> bool {
        self.start <= other.start && other.end() <= self.end()
    }
}

const fn align_down(address: u64, alignment: u64) -> u64 {
    address & !(alignment - 1)
}

#[doc(alias = "MemoryRegionVirtual")]
pub const VIRTUAL: MemoryRegion = MemoryRegion::new(0x1_F000_0000, 2 * MIB);

#[doc(alias = "MemoryRegionPhysical")]
pub const PHYSICAL: MemoryRegion = MemoryRegion::new(0x4000_0000, GIB);

#[doc(alias = "MemoryRegionDram")]
pub const DRAM: MemoryRegion = MemoryRegion::new(0x8000_0000, 2 * GIB);

#[doc(alias = "MemoryRegionDramHigh")]
pub const DRAM_HIGH: MemoryRegion = MemoryRegion::new(DRAM.end(), 2 * GIB);

#[doc(alias = "MemoryRegionDramForMarikoProgram")]
pub const DRAM_FOR_MARIKO_PROGRAM: MemoryRegion = MemoryRegion::new(0xC000_0000, GIB);

#[doc(alias = "MemoryRegionDramDcFramebuffer")]
pub const DRAM_DC_FRAMEBUFFER: MemoryRegion = MemoryRegion::new(0xC000_0000, 4 * MIB);

#[doc(alias = "MemoryRegionDramGpuCarveout")]
pub const DRAM_GPU_CARVEOUT: MemoryRegion = MemoryRegion::new(0x8002_0000, 0x40000);

#[doc(alias = "MemoryRegionDramDefaultKernelCarveout")]
pub const DRAM_DEFAULT_KERNEL_CARVEOUT: MemoryRegion = MemoryRegion::new(0x8006_0000, 0x1FFE_0000);

#[doc(alias = "MemoryRegionDramPackage2Payloads")]
pub const DRAM_PACKAGE2_PAYLOADS: MemoryRegion = MemoryRegion::new(DRAM.start(), 8 * MIB);

#[doc(alias = "MemoryRegionDramPackage2")]
pub const DRAM_PACKAGE2: MemoryRegion = MemoryRegion::new(0xA980_0000, 0x07FC_0000);

#[doc(alias = "MemoryRegionPhysicalIram")]
pub const PHYSICAL_IRAM: MemoryRegion = MemoryRegion::new(0x4000_0000, 0x40000);

#[doc(alias = "MemoryRegionPhysicalTzram")]
pub const PHYSICAL_TZRAM: MemoryRegion = MemoryRegion::new(0x7C01_0000, 0x10000);

#[doc(alias = "MemoryRegionPhysicalTzramMariko")]
pub const PHYSICAL_TZRAM_MARIKO: MemoryRegion = MemoryRegion::new(0x7C01_0000, 0x40000);

#[doc(alias = "MemoryRegionPhysicalTzramVolatile")]
pub const PHYSICAL_TZRAM_VOLATILE: MemoryRegion = MemoryRegion::new(0x7C01_0000, 0x2000);

#[doc(alias = "MemoryRegionPhysicalTzramNonVolatile")]
pub const PHYSICAL_TZRAM_NON_VOLATILE: MemoryRegion = MemoryRegion::new(0x7C01_2000, 0xE000);

#[doc(alias = "MemoryRegionVirtualL1")]
pub const VIRTUAL_L1: MemoryRegion =
    MemoryRegion::new(align_down(VIRTUAL.start(), L1_ENTRY_SIZE), L1_ENTRY_SIZE);

#[doc(alias = "MemoryRegionPhysicalL1")]
pub const PHYSICAL_L1: MemoryRegion =
    MemoryRegion::new(align_down(PHYSICAL.start(), L1_ENTRY_SIZE), L1_ENTRY_SIZE);

#[doc(alias = "MemoryRegionVirtualL2")]
pub const VIRTUAL_L2: MemoryRegion =
    MemoryRegion::new(align_down(VIRTUAL.start(), L2_ENTRY_SIZE), L2_ENTRY_SIZE);

#[doc(alias = "MemoryRegionPhysicalIramL2")]
pub const PHYSICAL_IRAM_L2: MemoryRegion = MemoryRegion::new(
    align_down(PHYSICAL_IRAM.start(), L2_ENTRY_SIZE),
    L2_ENTRY_SIZE,
);

#[doc(alias = "MemoryRegionPhysicalTzramL2")]
pub const PHYSICAL_TZRAM_L2: MemoryRegion = MemoryRegion::new(
    align_down(PHYSICAL_TZRAM.start(), L2_ENTRY_SIZE),
    L2_ENTRY_SIZE,
);

#[doc(alias = "MemoryRegionPhysicalIramBootCode")]
pub const PHYSICAL_IRAM_BOOT_CODE: MemoryRegion = MemoryRegion::new(0x4002_0000, 0x20000);

#[doc(alias = "MemoryRegionVirtualDevice")]
pub const VIRTUAL_DEVICE: MemoryRegion = MemoryRegion::new(0x1_F004_0000, 0x40000);

/// A device that the secure monitor uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceRegion {
    pub virtual_start: u64,
    pub physical: MemoryRegion,
    /// The monitor maps it as secure memory.
    pub is_secure: bool,
}

macro_rules! devices {
    (@is_secure Secure) => { true };
    (@is_secure NonSecure) => { false };
    ($(
        $(#[$attribute:meta])*
        $virtual:ident = $virtual_start:literal, $physical:ident = $start:literal, $size:literal,
        $security:ident;
    )*) => {
        $(
            $(#[$attribute])*
            pub const $virtual: MemoryRegion = MemoryRegion::new($virtual_start, $size);
            pub const $physical: MemoryRegion = MemoryRegion::new($start, $size);
        )*

        /// All devices, with a free page before each of them.
        #[doc(alias = "AMS_SECMON_FOREACH_DEVICE_REGION")]
        pub const DEVICES: &[DeviceRegion] = &[$(DeviceRegion {
            virtual_start: $virtual_start,
            physical: $physical,
            is_secure: devices!(@is_secure $security),
        }),*];
    };
}

devices! {
    VIRTUAL_DEVICE_GIC_DISTRIBUTOR = 0x1_F004_1000, PHYSICAL_DEVICE_GIC_DISTRIBUTOR = 0x5004_1000, 0x1000, Secure;
    VIRTUAL_DEVICE_GIC_CPU_INTERFACE = 0x1_F004_3000, PHYSICAL_DEVICE_GIC_CPU_INTERFACE = 0x5004_2000, 0x2000, Secure;
    VIRTUAL_DEVICE_UART = 0x1_F004_6000, PHYSICAL_DEVICE_UART = 0x7000_6000, 0x1000, NonSecure;
    VIRTUAL_DEVICE_CLK_RST = 0x1_F004_8000, PHYSICAL_DEVICE_CLK_RST = 0x6000_6000, 0x1000, NonSecure;
    VIRTUAL_DEVICE_RTC_PMC = 0x1_F004_A000, PHYSICAL_DEVICE_RTC_PMC = 0x7000_E000, 0x1000, Secure;
    VIRTUAL_DEVICE_TIMER = 0x1_F004_C000, PHYSICAL_DEVICE_TIMER = 0x6000_5000, 0x1000, Secure;
    VIRTUAL_DEVICE_SYSTEM = 0x1_F004_E000, PHYSICAL_DEVICE_SYSTEM = 0x6000_C000, 0x1000, Secure;
    VIRTUAL_DEVICE_SECURITY_ENGINE = 0x1_F005_0000, PHYSICAL_DEVICE_SECURITY_ENGINE = 0x7001_2000, 0x2000, Secure;
    VIRTUAL_DEVICE_SECURITY_ENGINE2 = 0x1_F005_3000, PHYSICAL_DEVICE_SECURITY_ENGINE2 = 0x7041_2000, 0x2000, Secure;
    VIRTUAL_DEVICE_SYS_CTR0 = 0x1_F005_6000, PHYSICAL_DEVICE_SYS_CTR0 = 0x700F_0000, 0x1000, Secure;
    VIRTUAL_DEVICE_MEMORY_CONTROLLER = 0x1_F005_8000, PHYSICAL_DEVICE_MEMORY_CONTROLLER = 0x7001_9000, 0x1000, Secure;
    VIRTUAL_DEVICE_FUSE_KFUSE = 0x1_F005_A000, PHYSICAL_DEVICE_FUSE_KFUSE = 0x7000_F000, 0x1000, Secure;
    VIRTUAL_DEVICE_APB_MISC = 0x1_F005_C000, PHYSICAL_DEVICE_APB_MISC = 0x7000_0000, 0x4000, Secure;
    VIRTUAL_DEVICE_FLOW_CONTROLLER = 0x1_F006_1000, PHYSICAL_DEVICE_FLOW_CONTROLLER = 0x6000_7000, 0x1000, Secure;
    VIRTUAL_DEVICE_BOOTLOADER_PARAMS = 0x1_F006_3000, PHYSICAL_DEVICE_BOOTLOADER_PARAMS = 0x4000_0000, 0x1000, Secure;
    VIRTUAL_DEVICE_I2C5 = 0x1_F006_5000, PHYSICAL_DEVICE_I2C5 = 0x7000_D000, 0x1000, Secure;
    VIRTUAL_DEVICE_GPIO = 0x1_F006_7000, PHYSICAL_DEVICE_GPIO = 0x6000_D000, 0x1000, Secure;
    VIRTUAL_DEVICE_I2C1 = 0x1_F006_9000, PHYSICAL_DEVICE_I2C1 = 0x7000_C000, 0x1000, Secure;
    VIRTUAL_DEVICE_EXCEPTION_VECTORS = 0x1_F006_B000, PHYSICAL_DEVICE_EXCEPTION_VECTORS = 0x6000_F000, 0x1000, Secure;
    VIRTUAL_DEVICE_MEMORY_CONTROLLER0 = 0x1_F006_D000, PHYSICAL_DEVICE_MEMORY_CONTROLLER0 = 0x7001_C000, 0x1000, Secure;
    VIRTUAL_DEVICE_MEMORY_CONTROLLER1 = 0x1_F006_F000, PHYSICAL_DEVICE_MEMORY_CONTROLLER1 = 0x7001_D000, 0x1000, Secure;
    VIRTUAL_DEVICE_SDMMC = 0x1_F007_1000, PHYSICAL_DEVICE_SDMMC = 0x700B_0000, 0x1000, Secure;
    VIRTUAL_DEVICE_DISP1 = 0x1_F007_3000, PHYSICAL_DEVICE_DISP1 = 0x5420_0000, 0x3000, Secure;
    VIRTUAL_DEVICE_DSI = 0x1_F007_7000, PHYSICAL_DEVICE_DSI = 0x5430_0000, 0x1000, Secure;
    VIRTUAL_DEVICE_MIPI_CAL = 0x1_F007_9000, PHYSICAL_DEVICE_MIPI_CAL = 0x700E_3000, 0x1000, Secure;
}

#[doc(alias = "MemoryRegionVirtualDeviceFuses")]
pub const VIRTUAL_DEVICE_FUSES: MemoryRegion =
    MemoryRegion::new(VIRTUAL_DEVICE_FUSE_KFUSE.start() + 0x800, 0x400);

#[doc(alias = "MemoryRegionPhysicalDeviceFuses")]
pub const PHYSICAL_DEVICE_FUSES: MemoryRegion =
    MemoryRegion::new(PHYSICAL_DEVICE_FUSE_KFUSE.start() + 0x800, 0x400);

#[doc(alias = "MemoryRegionVirtualDeviceActivityMonitor")]
pub const VIRTUAL_DEVICE_ACTIVITY_MONITOR: MemoryRegion =
    MemoryRegion::new(VIRTUAL_DEVICE_SYSTEM.start() + 0x800, 0x400);

#[doc(alias = "MemoryRegionPhysicalDeviceActivityMonitor")]
pub const PHYSICAL_DEVICE_ACTIVITY_MONITOR: MemoryRegion =
    MemoryRegion::new(PHYSICAL_DEVICE_SYSTEM.start() + 0x800, 0x400);

#[doc(alias = "MemoryRegionVirtualDeviceUartA")]
pub const VIRTUAL_DEVICE_UART_A: MemoryRegion =
    MemoryRegion::new(VIRTUAL_DEVICE_UART.start(), 0x40);

#[doc(alias = "MemoryRegionVirtualDeviceUartB")]
pub const VIRTUAL_DEVICE_UART_B: MemoryRegion =
    MemoryRegion::new(VIRTUAL_DEVICE_UART.start() + 0x40, 0x40);

#[doc(alias = "MemoryRegionVirtualDeviceUartC")]
pub const VIRTUAL_DEVICE_UART_C: MemoryRegion =
    MemoryRegion::new(VIRTUAL_DEVICE_UART.start() + 0x200, 0x100);

#[doc(alias = "MemoryRegionPhysicalDeviceUartA")]
pub const PHYSICAL_DEVICE_UART_A: MemoryRegion =
    MemoryRegion::new(PHYSICAL_DEVICE_UART.start(), 0x40);

#[doc(alias = "MemoryRegionPhysicalDeviceUartB")]
pub const PHYSICAL_DEVICE_UART_B: MemoryRegion =
    MemoryRegion::new(PHYSICAL_DEVICE_UART.start() + 0x40, 0x40);

#[doc(alias = "MemoryRegionPhysicalDeviceUartC")]
pub const PHYSICAL_DEVICE_UART_C: MemoryRegion =
    MemoryRegion::new(PHYSICAL_DEVICE_UART.start() + 0x200, 0x100);

#[doc(alias = "MemoryRegionVirtualDevicePmc")]
pub const VIRTUAL_DEVICE_PMC: MemoryRegion =
    MemoryRegion::new(VIRTUAL_DEVICE_RTC_PMC.start() + 0x400, 0xC00);

#[doc(alias = "MemoryRegionPhysicalDevicePmc")]
pub const PHYSICAL_DEVICE_PMC: MemoryRegion =
    MemoryRegion::new(PHYSICAL_DEVICE_RTC_PMC.start() + 0x400, 0xC00);

#[doc(alias = "MemoryRegionVirtualTzramReadOnlyAlias")]
pub const VIRTUAL_TZRAM_READ_ONLY_ALIAS: MemoryRegion =
    MemoryRegion::new(0x1_F00A_0000, PHYSICAL_TZRAM.size());

#[doc(alias = "MemoryRegionPhysicalTzramReadOnlyAlias")]
pub const PHYSICAL_TZRAM_READ_ONLY_ALIAS: MemoryRegion =
    MemoryRegion::new(PHYSICAL_TZRAM.start(), PHYSICAL_TZRAM.size());

#[doc(alias = "MemoryRegionVirtualTzramProgram")]
pub const VIRTUAL_TZRAM_PROGRAM: MemoryRegion = MemoryRegion::new(0x1_F00C_0000, 0xC000);

#[doc(alias = "MemoryRegionVirtualTzramProgramExceptionVectors")]
pub const VIRTUAL_TZRAM_PROGRAM_EXCEPTION_VECTORS: MemoryRegion =
    MemoryRegion::new(0x1_F00C_0000, 0x800);

#[doc(alias = "MemoryRegionVirtualTzramMarikoProgram")]
pub const VIRTUAL_TZRAM_MARIKO_PROGRAM: MemoryRegion = MemoryRegion::new(0x1_F00D_0000, 0x20000);

#[doc(alias = "MemoryRegionPhysicalTzramMarikoProgram")]
pub const PHYSICAL_TZRAM_MARIKO_PROGRAM: MemoryRegion = MemoryRegion::new(0x7C02_0000, 0x20000);

#[doc(alias = "MemoryRegionVirtualTzramMarikoProgramFatalErrorContext")]
pub const VIRTUAL_TZRAM_MARIKO_PROGRAM_FATAL_ERROR_CONTEXT: MemoryRegion =
    MemoryRegion::new(0x1_F00E_F000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalIramFatalErrorContext")]
pub const PHYSICAL_IRAM_FATAL_ERROR_CONTEXT: MemoryRegion = MemoryRegion::new(0x4003_E000, 0x1000);

#[doc(alias = "MemoryRegionVirtualTzramMarikoProgramStack")]
pub const VIRTUAL_TZRAM_MARIKO_PROGRAM_STACK: MemoryRegion =
    MemoryRegion::new(0x1_F00F_4000, 0x8000);

#[doc(alias = "MemoryRegionPhysicalTzramMarikoProgramStack")]
pub const PHYSICAL_TZRAM_MARIKO_PROGRAM_STACK: MemoryRegion =
    MemoryRegion::new(0x7C04_0000, 0x8000);

#[doc(alias = "MemoryRegionPhysicalMarikoProgramImage")]
pub const PHYSICAL_MARIKO_PROGRAM_IMAGE: MemoryRegion = MemoryRegion::new(0x8002_0000, 0x20000);

#[doc(alias = "MemoryRegionVirtualTzramProgramMain")]
pub const VIRTUAL_TZRAM_PROGRAM_MAIN: MemoryRegion = MemoryRegion::new(0x1_F00C_0800, 0xB800);

#[doc(alias = "MemoryRegionPhysicalTzramProgram")]
pub const PHYSICAL_TZRAM_PROGRAM: MemoryRegion = MemoryRegion::new(0x7C01_2000, 0xC000);

#[doc(alias = "MemoryRegionVirtualIramSc7Work")]
pub const VIRTUAL_IRAM_SC7_WORK: MemoryRegion =
    MemoryRegion::new(0x1_F012_0000, PHYSICAL_TZRAM.size());

#[doc(alias = "MemoryRegionPhysicalIramSc7Work")]
pub const PHYSICAL_IRAM_SC7_WORK: MemoryRegion =
    MemoryRegion::new(0x4002_0000, PHYSICAL_TZRAM.size());

#[doc(alias = "MemoryRegionVirtualIramSc7Firmware")]
pub const VIRTUAL_IRAM_SC7_FIRMWARE: MemoryRegion = MemoryRegion::new(0x1_F014_0000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalIramSc7Firmware")]
pub const PHYSICAL_IRAM_SC7_FIRMWARE: MemoryRegion = MemoryRegion::new(0x4000_3000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalIramSecureMonitorDebug")]
pub const PHYSICAL_IRAM_SECURE_MONITOR_DEBUG: MemoryRegion = MemoryRegion::new(0x4003_4000, 0x4000);

#[doc(alias = "MemoryRegionVirtualDebugCode")]
pub const VIRTUAL_DEBUG_CODE: MemoryRegion = MemoryRegion::new(0x1_F015_0000, 0x4000);

#[doc(alias = "MemoryRegionPhysicalDebugCode")]
pub const PHYSICAL_DEBUG_CODE: MemoryRegion = MemoryRegion::new(0x4003_4000, 0x4000);

#[doc(alias = "MemoryRegionVirtualDebug")]
pub const VIRTUAL_DEBUG: MemoryRegion = MemoryRegion::new(0x1_F016_0000, 0x10000);

#[doc(alias = "MemoryRegionVirtualTzramBootCode")]
pub const VIRTUAL_TZRAM_BOOT_CODE: MemoryRegion = MemoryRegion::new(0x1_F01C_0000, 0x2000);

#[doc(alias = "MemoryRegionPhysicalTzramBootCode")]
pub const PHYSICAL_TZRAM_BOOT_CODE: MemoryRegion = MemoryRegion::new(0x7C01_0000, 0x2000);

#[doc(alias = "MemoryRegionPhysicalDramMonitorConfiguration")]
pub const PHYSICAL_DRAM_MONITOR_CONFIGURATION: MemoryRegion =
    MemoryRegion::new(0x8000_F000, 0x1000);

#[doc(alias = "MemoryRegionVirtualDramSecureDataStore")]
pub const VIRTUAL_DRAM_SECURE_DATA_STORE: MemoryRegion = MemoryRegion::new(0x1_F010_0000, 0x10000);

#[doc(alias = "MemoryRegionPhysicalDramSecureDataStore")]
pub const PHYSICAL_DRAM_SECURE_DATA_STORE: MemoryRegion = MemoryRegion::new(0x8001_0000, 0x10000);

#[doc(alias = "MemoryRegionVirtualDramDebugDataStore")]
pub const VIRTUAL_DRAM_DEBUG_DATA_STORE: MemoryRegion = MemoryRegion::new(0x1_F011_0000, 0x4000);

#[doc(alias = "MemoryRegionPhysicalDramDebugDataStore")]
pub const PHYSICAL_DRAM_DEBUG_DATA_STORE: MemoryRegion = MemoryRegion::new(0x8000_C000, 0x4000);

#[doc(alias = "MemoryRegionVirtualDramSdmmcMappedData")]
pub const VIRTUAL_DRAM_SDMMC_MAPPED_DATA: MemoryRegion = MemoryRegion::new(0x1_F010_0000, 0xC000);

#[doc(alias = "MemoryRegionPhysicalDramSdmmcMappedData")]
pub const PHYSICAL_DRAM_SDMMC_MAPPED_DATA: MemoryRegion = MemoryRegion::new(0x8001_0000, 0xC000);

#[doc(alias = "MemoryRegionVirtualDramDcL0DevicePageTable")]
pub const VIRTUAL_DRAM_DC_L0_DEVICE_PAGE_TABLE: MemoryRegion =
    MemoryRegion::new(0x1_F010_C000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalDramDcL0DevicePageTable")]
pub const PHYSICAL_DRAM_DC_L0_DEVICE_PAGE_TABLE: MemoryRegion =
    MemoryRegion::new(0x8001_C000, 0x1000);

#[doc(alias = "MemoryRegionVirtualDramSdmmc1L0DevicePageTable")]
pub const VIRTUAL_DRAM_SDMMC1_L0_DEVICE_PAGE_TABLE: MemoryRegion =
    MemoryRegion::new(0x1_F010_E000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalDramSdmmc1L0DevicePageTable")]
pub const PHYSICAL_DRAM_SDMMC1_L0_DEVICE_PAGE_TABLE: MemoryRegion =
    MemoryRegion::new(0x8001_E000, 0x1000);

#[doc(alias = "MemoryRegionVirtualDramSdmmc1L1DevicePageTable")]
pub const VIRTUAL_DRAM_SDMMC1_L1_DEVICE_PAGE_TABLE: MemoryRegion =
    MemoryRegion::new(0x1_F010_F000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalDramSdmmc1L1DevicePageTable")]
pub const PHYSICAL_DRAM_SDMMC1_L1_DEVICE_PAGE_TABLE: MemoryRegion =
    MemoryRegion::new(0x8001_F000, 0x1000);

#[doc(alias = "MemoryRegionVirtualDramSecureDataStoreTzram")]
pub const VIRTUAL_DRAM_SECURE_DATA_STORE_TZRAM: MemoryRegion =
    MemoryRegion::new(0x1_F010_0000, 0xE000);

#[doc(alias = "MemoryRegionVirtualDramSecureDataStoreWarmbootFirmware")]
pub const VIRTUAL_DRAM_SECURE_DATA_STORE_WARMBOOT_FIRMWARE: MemoryRegion =
    MemoryRegion::new(0x1_F010_E000, 0x17C0);

#[doc(alias = "MemoryRegionVirtualDramSecureDataStoreSecurityEngineState")]
pub const VIRTUAL_DRAM_SECURE_DATA_STORE_SECURITY_ENGINE_STATE: MemoryRegion =
    MemoryRegion::new(0x1_F010_F7C0, 0x840);

#[doc(alias = "MemoryRegionPhysicalDramSecureDataStoreTzram")]
pub const PHYSICAL_DRAM_SECURE_DATA_STORE_TZRAM: MemoryRegion =
    MemoryRegion::new(0x8001_0000, 0xE000);

#[doc(alias = "MemoryRegionPhysicalDramSecureDataStoreWarmbootFirmware")]
pub const PHYSICAL_DRAM_SECURE_DATA_STORE_WARMBOOT_FIRMWARE: MemoryRegion =
    MemoryRegion::new(0x8001_E000, 0x17C0);

#[doc(alias = "MemoryRegionPhysicalDramSecureDataStoreSecurityEngineState")]
pub const PHYSICAL_DRAM_SECURE_DATA_STORE_SECURITY_ENGINE_STATE: MemoryRegion =
    MemoryRegion::new(0x8001_F7C0, 0x840);

#[doc(alias = "MemoryRegionVirtualAtmosphereIramPage")]
pub const VIRTUAL_ATMOSPHERE_IRAM_PAGE: MemoryRegion = MemoryRegion::new(0x1_F01F_0000, 0x1000);

#[doc(alias = "MemoryRegionVirtualAtmosphereUserPage")]
pub const VIRTUAL_ATMOSPHERE_USER_PAGE: MemoryRegion = MemoryRegion::new(0x1_F01F_2000, 0x1000);

#[doc(alias = "MemoryRegionVirtualSmcUserPage")]
pub const VIRTUAL_SMC_USER_PAGE: MemoryRegion = MemoryRegion::new(0x1_F01F_4000, 0x1000);

#[doc(alias = "MemoryRegionVirtualTzramVolatileData")]
pub const VIRTUAL_TZRAM_VOLATILE_DATA: MemoryRegion = MemoryRegion::new(0x1_F01F_6000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalTzramVolatileData")]
pub const PHYSICAL_TZRAM_VOLATILE_DATA: MemoryRegion = MemoryRegion::new(0x7C01_0000, 0x1000);

#[doc(alias = "MemoryRegionVirtualTzramVolatileStack")]
pub const VIRTUAL_TZRAM_VOLATILE_STACK: MemoryRegion = MemoryRegion::new(0x1_F01F_8000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalTzramVolatileStack")]
pub const PHYSICAL_TZRAM_VOLATILE_STACK: MemoryRegion = MemoryRegion::new(0x7C01_1000, 0x1000);

#[doc(alias = "MemoryRegionVirtualTzramConfigurationData")]
pub const VIRTUAL_TZRAM_CONFIGURATION_DATA: MemoryRegion = MemoryRegion::new(0x1_F01F_A000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalTzramConfigurationData")]
pub const PHYSICAL_TZRAM_CONFIGURATION_DATA: MemoryRegion = MemoryRegion::new(0x7C01_E000, 0x1000);

#[doc(alias = "MemoryRegionVirtualTzramL1PageTable")]
pub const VIRTUAL_TZRAM_L1_PAGE_TABLE: MemoryRegion = MemoryRegion::new(0x1_F01F_CFC0, 0x40);

#[doc(alias = "MemoryRegionPhysicalTzramL1PageTable")]
pub const PHYSICAL_TZRAM_L1_PAGE_TABLE: MemoryRegion = MemoryRegion::new(0x7C01_EFC0, 0x40);

#[doc(alias = "MemoryRegionVirtualTzramL2L3PageTable")]
pub const VIRTUAL_TZRAM_L2L3_PAGE_TABLE: MemoryRegion = MemoryRegion::new(0x1_F01F_E000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalTzramL2L3PageTable")]
pub const PHYSICAL_TZRAM_L2L3_PAGE_TABLE: MemoryRegion = MemoryRegion::new(0x7C01_F000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalTzramFullProgramImage")]
pub const PHYSICAL_TZRAM_FULL_PROGRAM_IMAGE: MemoryRegion = MemoryRegion::new(0x7C01_0800, 0xD800);

#[doc(alias = "MemoryRegionPhysicalIramBootCodeImage")]
pub const PHYSICAL_IRAM_BOOT_CODE_IMAGE: MemoryRegion = MemoryRegion::new(0x4003_2000, 0xC000);

#[doc(alias = "MemoryRegionPhysicalIramBootCodeCode")]
pub const PHYSICAL_IRAM_BOOT_CODE_CODE: MemoryRegion = MemoryRegion::new(0x4003_2000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalIramBootCodeKeys")]
pub const PHYSICAL_IRAM_BOOT_CODE_KEYS: MemoryRegion = MemoryRegion::new(0x4003_3000, 0x1000);

#[doc(alias = "MemoryRegionPhysicalIramWarmbootBin")]
pub const PHYSICAL_IRAM_WARMBOOT_BIN: MemoryRegion = MemoryRegion::new(0x4003_E000, 0x17F0);

#[doc(alias = "MemoryRegionPhysicalIramBootConfig")]
pub const PHYSICAL_IRAM_BOOT_CONFIG: MemoryRegion = MemoryRegion::new(0x4003_F800, 0x400);

#[doc(alias = "MemoryRegionPhysicalIramRebootStub")]
pub const PHYSICAL_IRAM_REBOOT_STUB: MemoryRegion = MemoryRegion::new(0x4003_F000, 0x1000);

/// Where cores start to run after a reset.
#[doc(alias = "PhysicalTzramProgramResetVector")]
pub const PHYSICAL_TZRAM_PROGRAM_RESET_VECTOR: u32 =
    (PHYSICAL_TZRAM_PROGRAM.start() + VIRTUAL_TZRAM_PROGRAM_EXCEPTION_VECTORS.size()) as u32;

/// Returns the physical address of something in the program of the monitor.
#[doc(alias = "GetPhysicalTzramProgramAddress")]
pub const fn physical_program_address(address: u64) -> u64 {
    address - VIRTUAL_TZRAM_PROGRAM.start() + PHYSICAL_TZRAM_PROGRAM.start()
}

const _: () = {
    assert!(DRAM.contains(&DRAM_FOR_MARIKO_PROGRAM));
    assert!(DRAM_FOR_MARIKO_PROGRAM.contains(&DRAM_DC_FRAMEBUFFER));
    assert!(DRAM.contains(&DRAM_GPU_CARVEOUT));
    assert!(DRAM.contains(&DRAM_DEFAULT_KERNEL_CARVEOUT));
    assert!(DRAM.contains(&DRAM_PACKAGE2_PAYLOADS));
    assert!(DRAM.contains(&DRAM_PACKAGE2));
    assert!(PHYSICAL.contains(&PHYSICAL_IRAM));
    assert!(PHYSICAL.contains(&PHYSICAL_TZRAM));
    assert!(PHYSICAL_TZRAM_MARIKO.contains(&PHYSICAL_TZRAM));
    assert!(PHYSICAL_TZRAM.contains(&PHYSICAL_TZRAM_VOLATILE));
    assert!(PHYSICAL_TZRAM.contains(&PHYSICAL_TZRAM_NON_VOLATILE));
    assert!(VIRTUAL_L1.contains(&VIRTUAL));
    assert!(PHYSICAL_L1.contains(&PHYSICAL));
    assert!(VIRTUAL_L2.contains(&VIRTUAL));
    assert!(PHYSICAL_IRAM_L2.contains(&PHYSICAL_IRAM));
    assert!(PHYSICAL_TZRAM_L2.contains(&PHYSICAL_TZRAM));
    assert!(PHYSICAL_IRAM.contains(&PHYSICAL_IRAM_BOOT_CODE));
    assert!(VIRTUAL.contains(&VIRTUAL_DEVICE));
    assert!(VIRTUAL_DEVICE_FUSE_KFUSE.contains(&VIRTUAL_DEVICE_FUSES));
    assert!(PHYSICAL_DEVICE_FUSE_KFUSE.contains(&PHYSICAL_DEVICE_FUSES));
    assert!(VIRTUAL_DEVICE_SYSTEM.contains(&VIRTUAL_DEVICE_ACTIVITY_MONITOR));
    assert!(PHYSICAL_DEVICE_SYSTEM.contains(&PHYSICAL_DEVICE_ACTIVITY_MONITOR));
    assert!(VIRTUAL_DEVICE_UART.contains(&VIRTUAL_DEVICE_UART_A));
    assert!(VIRTUAL_DEVICE_UART.contains(&VIRTUAL_DEVICE_UART_B));
    assert!(VIRTUAL_DEVICE_UART.contains(&VIRTUAL_DEVICE_UART_C));
    assert!(PHYSICAL_DEVICE_UART.contains(&PHYSICAL_DEVICE_UART_A));
    assert!(PHYSICAL_DEVICE_UART.contains(&PHYSICAL_DEVICE_UART_B));
    assert!(PHYSICAL_DEVICE_UART.contains(&PHYSICAL_DEVICE_UART_C));
    assert!(VIRTUAL_DEVICE_RTC_PMC.contains(&VIRTUAL_DEVICE_PMC));
    assert!(PHYSICAL_DEVICE_RTC_PMC.contains(&PHYSICAL_DEVICE_PMC));
    assert!(VIRTUAL.contains(&VIRTUAL_TZRAM_READ_ONLY_ALIAS));
    assert!(PHYSICAL_TZRAM.contains(&PHYSICAL_TZRAM_READ_ONLY_ALIAS));
    assert!(VIRTUAL.contains(&VIRTUAL_TZRAM_PROGRAM));
    assert!(VIRTUAL_TZRAM_PROGRAM.contains(&VIRTUAL_TZRAM_PROGRAM_EXCEPTION_VECTORS));
    assert!(PHYSICAL_TZRAM_MARIKO.contains(&PHYSICAL_TZRAM_MARIKO_PROGRAM));
    assert!(
        VIRTUAL_TZRAM_MARIKO_PROGRAM.contains(&VIRTUAL_TZRAM_MARIKO_PROGRAM_FATAL_ERROR_CONTEXT)
    );
    assert!(PHYSICAL_IRAM.contains(&PHYSICAL_IRAM_FATAL_ERROR_CONTEXT));
    assert!(PHYSICAL_TZRAM_MARIKO.contains(&PHYSICAL_TZRAM_MARIKO_PROGRAM_STACK));
    assert!(DRAM.contains(&PHYSICAL_MARIKO_PROGRAM_IMAGE));
    assert!(VIRTUAL_TZRAM_PROGRAM.contains(&VIRTUAL_TZRAM_PROGRAM_MAIN));
    assert!(PHYSICAL_TZRAM_NON_VOLATILE.contains(&PHYSICAL_TZRAM_PROGRAM));
    assert!(VIRTUAL.contains(&VIRTUAL_IRAM_SC7_WORK));
    assert!(PHYSICAL_IRAM.contains(&PHYSICAL_IRAM_SC7_WORK));
    assert!(VIRTUAL.contains(&VIRTUAL_IRAM_SC7_FIRMWARE));
    assert!(PHYSICAL_IRAM.contains(&PHYSICAL_IRAM_SC7_FIRMWARE));
    assert!(PHYSICAL_IRAM.contains(&PHYSICAL_IRAM_SECURE_MONITOR_DEBUG));
    assert!(PHYSICAL_IRAM_SECURE_MONITOR_DEBUG.contains(&PHYSICAL_DEBUG_CODE));
    assert!(VIRTUAL.contains(&VIRTUAL_DEBUG));
    assert!(VIRTUAL.contains(&VIRTUAL_TZRAM_BOOT_CODE));
    assert!(PHYSICAL_TZRAM_VOLATILE.contains(&PHYSICAL_TZRAM_BOOT_CODE));
    assert!(VIRTUAL.contains(&VIRTUAL_DRAM_SECURE_DATA_STORE));
    assert!(DRAM.contains(&PHYSICAL_DRAM_SECURE_DATA_STORE));
    assert!(VIRTUAL.contains(&VIRTUAL_DRAM_SECURE_DATA_STORE));
    assert!(DRAM.contains(&PHYSICAL_DRAM_SECURE_DATA_STORE));
    assert!(VIRTUAL_DRAM_SECURE_DATA_STORE.contains(&VIRTUAL_DRAM_SECURE_DATA_STORE_TZRAM));
    assert!(
        VIRTUAL_DRAM_SECURE_DATA_STORE.contains(&VIRTUAL_DRAM_SECURE_DATA_STORE_WARMBOOT_FIRMWARE)
    );
    assert!(
        VIRTUAL_DRAM_SECURE_DATA_STORE
            .contains(&VIRTUAL_DRAM_SECURE_DATA_STORE_SECURITY_ENGINE_STATE)
    );
    assert!(PHYSICAL_DRAM_SECURE_DATA_STORE.contains(&PHYSICAL_DRAM_SECURE_DATA_STORE_TZRAM));
    assert!(
        PHYSICAL_DRAM_SECURE_DATA_STORE
            .contains(&PHYSICAL_DRAM_SECURE_DATA_STORE_WARMBOOT_FIRMWARE)
    );
    assert!(
        PHYSICAL_DRAM_SECURE_DATA_STORE
            .contains(&PHYSICAL_DRAM_SECURE_DATA_STORE_SECURITY_ENGINE_STATE)
    );
    assert!(VIRTUAL.contains(&VIRTUAL_ATMOSPHERE_IRAM_PAGE));
    assert!(VIRTUAL.contains(&VIRTUAL_ATMOSPHERE_USER_PAGE));
    assert!(VIRTUAL.contains(&VIRTUAL_SMC_USER_PAGE));
    assert!(VIRTUAL.contains(&VIRTUAL_TZRAM_VOLATILE_DATA));
    assert!(PHYSICAL_TZRAM_VOLATILE.contains(&PHYSICAL_TZRAM_VOLATILE_DATA));
    assert!(VIRTUAL.contains(&VIRTUAL_TZRAM_VOLATILE_STACK));
    assert!(PHYSICAL_TZRAM_VOLATILE.contains(&PHYSICAL_TZRAM_VOLATILE_STACK));
    assert!(VIRTUAL.contains(&VIRTUAL_TZRAM_CONFIGURATION_DATA));
    assert!(PHYSICAL_TZRAM_NON_VOLATILE.contains(&PHYSICAL_TZRAM_CONFIGURATION_DATA));
    assert!(PHYSICAL_TZRAM_CONFIGURATION_DATA.contains(&PHYSICAL_TZRAM_L1_PAGE_TABLE));
    assert!(VIRTUAL.contains(&VIRTUAL_TZRAM_L2L3_PAGE_TABLE));
    assert!(PHYSICAL_TZRAM_NON_VOLATILE.contains(&PHYSICAL_TZRAM_L2L3_PAGE_TABLE));
    assert!(
        VIRTUAL_TZRAM_PROGRAM.size()
            == VIRTUAL_TZRAM_PROGRAM_EXCEPTION_VECTORS.size() + VIRTUAL_TZRAM_PROGRAM_MAIN.size()
    );
    assert!(
        PHYSICAL_TZRAM.size()
            == PHYSICAL_TZRAM_NON_VOLATILE.size() + PHYSICAL_TZRAM_VOLATILE.size()
    );

    let mut index = 0;
    let mut previous_end = VIRTUAL_DEVICE.start();
    while index < DEVICES.len() {
        let device = &DEVICES[index];
        let region = MemoryRegion::new(device.virtual_start, device.physical.size());
        assert!(device.virtual_start == previous_end + PAGE_SIZE);
        assert!(VIRTUAL_DEVICE.contains(&region) && PHYSICAL.contains(&device.physical));
        previous_end = region.end();
        index += 1;
    }
};
