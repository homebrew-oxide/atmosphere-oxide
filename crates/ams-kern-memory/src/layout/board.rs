// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use ams_common::TargetFirmware;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use ams_util::{KIB, MIB};

use super::Layout;
use super::region::RegionType;
use crate::pages::manager::management_size;

#[cfg(not(feature = "qemu-virt"))]
mod console;
#[cfg(feature = "qemu-virt")]
mod qemu_virt;

#[cfg(not(feature = "qemu-virt"))]
use console as imp;
#[cfg(feature = "qemu-virt")]
use qemu_virt as imp;

use imp::{DEVICES, DEVICES_BEFORE_2_0_0, DEVICES_SINCE_2_0_0, RESERVED_SIZE, UARTS};
pub use imp::{MAIN_MEMORY_SIZE, MAIN_MEMORY_SIZE_MAX, MAIN_MEMORY_START};

const KERNEL_MAP: RegionType = RegionType::SHOULD_KERNEL_MAP;

/// The address, the size and the type of a device, and who can use it.
type Device = (u64, usize, RegionType, RegionType);

/// The alignment and the largest size of a range that is protected from devices.
const PROTECTED_ALIGNMENT: usize = 0x2_0000;
const MAX_PROTECTED_SIZE: usize = 512 * MIB - PROTECTED_ALIGNMENT;

/// How the memory is shared between the pools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolSizes {
    /// The four pools that exist since 5.0.0. The rest is for the system.
    Four {
        #[doc(alias = "GetApplicationPoolSize")]
        application: usize,
        #[doc(alias = "GetAppletPoolSize")]
        applet: usize,
        #[doc(alias = "GetMinimumNonSecureSystemPoolSize")]
        min_system_non_secure: usize,
    },
    /// One pool that is protected from devices, and one for everything else.
    Two { secure: usize },
}

impl PoolSizes {
    /// Returns the sizes for a version before 5.0.0.
    ///
    /// `initial_processes_size` is how much memory the processes need that start
    /// with the kernel.
    pub fn before_5_0_0(firmware: TargetFirmware, initial_processes_size: usize) -> Self {
        // For the kernel, mostly its page buffers.
        let mut secure = 8 * MIB;
        if firmware >= TargetFirmware::V2_0_0 {
            // The other parts are for the heaps of these processes and for memory that
            // they only need for a short time.
            secure += initial_processes_size + 24 * MIB + MIB;
        }
        if firmware >= TargetFirmware::V4_0_0 {
            // Now a process can ask for this pool, and one does.
            secure += MIB + 232 * KIB;
        }
        Self::Two { secure }
    }
}

impl Layout {
    /// Adds the devices that the kernel uses itself or that processes must not
    /// reach.
    ///
    /// # Panics
    ///
    /// Panics if there is no serial port with this number.
    #[doc(alias = "SetupDevicePhysicalMemoryRegions")]
    pub fn add_devices(&mut self, firmware: TargetFirmware, log_port: usize) {
        let (start, size) = UARTS[log_port];
        let log = [(start, size, RegionType::UART, KERNEL_MAP)];
        let others = if firmware >= TargetFirmware::V2_0_0 {
            DEVICES_SINCE_2_0_0
        } else {
            DEVICES_BEFORE_2_0_0
        };
        for &(start, size, device, access) in log.iter().chain(DEVICES).chain(others) {
            self.physical_regions
                .insert(start, size, device | access, 0, 0)
                .expect("the devices are in different places");
        }
    }

    /// Adds the main memory.
    ///
    /// # Panics
    ///
    /// Panics if something else is there.
    #[doc(alias = "SetupDramPhysicalMemoryRegions")]
    pub fn add_memory(&mut self, start: PhysicalAddress, size: usize) {
        for (size, region_type) in [
            (size, RegionType::DRAM),
            (RESERVED_SIZE, RegionType::DRAM_RESERVED_EARLY),
        ] {
            self.physical_regions
                .insert(start.get(), size, region_type, 0, 0)
                .expect("the memory is not used yet");
        }
    }

    /// Gives the linear memory without another use to the pools, with a part in
    /// front of them that manages their pages.
    ///
    /// # Panics
    ///
    /// Panics if the memory is too small.
    #[doc(alias = "SetupPoolPartitionMemoryRegions")]
    pub fn add_pools(&mut self, sizes: &PoolSizes) {
        self.physical_regions.replace_type(
            RegionType::DRAM | RegionType::LINEAR_MAPPED,
            RegionType::DRAM_POOL_PARTITION,
        );
        let memory = self.physical_regions.extents(RegionType::DRAM);
        let partition = self
            .physical_regions
            .find_type_with(RegionType::DRAM_POOL_PARTITION, 0)
            .expect("there is memory for the pools")
            .range();
        assert_eq!(partition.end, memory.end);
        let kernel = self.physical_regions.extents(RegionType::DRAM_KERNEL_BASE);
        assert!(kernel.start.is_multiple_of(PROTECTED_ALIGNMENT as u64));

        let mut pools = Pools {
            layout: self,
            middle: memory.start.midpoint(memory.end),
            count: 0,
            management_size: 0,
        };
        let system = match *sizes {
            PoolSizes::Four {
                application,
                applet,
                min_system_non_secure,
            } => {
                let application = partition.end - application as u64;
                let applet = application - applet as u64;
                let end = applet - min_system_non_secure as u64;
                let system_non_secure = (kernel.start + MAX_PROTECTED_SIZE as u64)
                    .min(end / PROTECTED_ALIGNMENT as u64 * PROTECTED_ALIGNMENT as u64);
                pools.add_application(application, partition.end);
                pools.add(
                    applet,
                    application,
                    RegionType::DRAM_APPLET_POOL,
                    RegionType::VIRTUAL_DRAM_APPLET_POOL,
                );
                pools.add(
                    system_non_secure,
                    applet,
                    RegionType::DRAM_SYSTEM_NON_SECURE_POOL,
                    RegionType::VIRTUAL_DRAM_SYSTEM_NON_SECURE_POOL,
                );
                let rest = (system_non_secure - partition.start) as usize - pools.management_size;
                let management_size = pools.management_size + management_size(rest);
                partition.start + management_size as u64..system_non_secure
            }
            PoolSizes::Two { secure } => {
                // The start of the other pool depends on the size of the management region
                // and the other way around, so this one is a bit too large.
                let own_size = management_size(secure);
                let rest = (partition.end - partition.start) as usize - secure - own_size;
                let max_size = own_size + management_size(rest) + 2 * PAGE_SIZE;
                let application = (partition.start + (secure + max_size) as u64)
                    .next_multiple_of(PROTECTED_ALIGNMENT as u64);
                pools.add_application(application, partition.end);
                assert!(pools.management_size + own_size <= max_size);
                application - secure as u64..application
            }
        };
        // The pools are neighbors, because the management region is in front.
        pools.add(
            system.start,
            system.end,
            RegionType::DRAM_SYSTEM_POOL,
            RegionType::VIRTUAL_DRAM_SYSTEM_POOL,
        );
        assert!(pools.management_size as u64 <= system.start - partition.start);
        self.add_pool_region(
            partition.start,
            system.start,
            RegionType::DRAM_POOL_MANAGEMENT,
            RegionType::VIRTUAL_DRAM_POOL_MANAGEMENT,
            0,
        );
    }

    #[doc(alias = "InsertPoolPartitionRegionIntoBothTrees")]
    fn add_pool_region(
        &mut self,
        start: u64,
        end: u64,
        physical_type: RegionType,
        virtual_type: RegionType,
        number: u32,
    ) {
        let size = (end - start) as usize;
        self.physical_regions
            .insert(start, size, physical_type, number, 0)
            .expect("the memory is for the pools");
        let region = self.physical_regions.find(start);
        let pair = region.and_then(|region| region.pair);
        self.virtual_regions
            .insert(
                pair.expect("the memory is mapped"),
                size,
                virtual_type,
                number,
                0,
            )
            .expect("the memory is for the pools");
    }
}

/// The pools that already have a region.
struct Pools<'a> {
    layout: &'a mut Layout,
    /// No range of a pool goes over the middle of the memory.
    middle: u64,
    count: u32,
    management_size: usize,
}

impl Pools<'_> {
    fn add(&mut self, start: u64, end: u64, physical_type: RegionType, virtual_type: RegionType) {
        self.layout
            .add_pool_region(start, end, physical_type, virtual_type, self.count);
        self.count += 1;
        self.management_size += management_size((end - start) as usize);
    }

    fn add_application(&mut self, start: u64, end: u64) {
        let physical_type = RegionType::DRAM_APPLICATION_POOL;
        let virtual_type = RegionType::VIRTUAL_DRAM_APPLICATION_POOL;
        if self.middle <= start {
            self.add(start, end, physical_type, virtual_type);
        } else {
            self.add(start, self.middle, physical_type, virtual_type);
            self.add(self.middle, end, physical_type, virtual_type);
        }
    }
}
