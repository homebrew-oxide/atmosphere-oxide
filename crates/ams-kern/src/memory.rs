// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! The memory that threads and processes need. Only the simulation has it so far,
//! on the console there are no threads and processes yet.

use ams_kern_base::secure_monitor;
use ams_kern_memory::random::Random;

static RANDOM: Random = Random::new(secure_monitor::fill_random);

pub fn random() -> u64 {
    RANDOM.next_u64()
}

#[cfg(any(target_os = "none", target_os = "horizon"))]
pub use missing::{KernelStack, ProcessPageTable, ThreadLocalPage};
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub use simulated::{KernelStack, ProcessPageTable, ThreadLocalPage};

#[cfg(any(target_os = "none", target_os = "horizon"))]
mod missing {
    use ams_kern_core::address::{ProcessAddress, VirtualAddress};
    use ams_results::{Result, svc};
    use ams_svc::{MemoryState, ThreadLocalRegion};

    /// The stack of a thread in the kernel.
    #[derive(Debug)]
    pub enum KernelStack {}

    impl KernelStack {
        pub fn new() -> Result<Self> {
            Err(svc::NOT_IMPLEMENTED)
        }

        pub fn end(&self) -> VirtualAddress {
            match *self {}
        }
    }

    /// A page with regions for threads of a process.
    #[derive(Debug)]
    pub enum ThreadLocalPage {}

    impl ThreadLocalPage {
        pub fn new(_table: &ProcessPageTable) -> Result<Self> {
            Err(svc::NOT_IMPLEMENTED)
        }

        pub fn reserve(&mut self) -> Option<(ProcessAddress, &'static ThreadLocalRegion)> {
            match *self {}
        }

        pub fn release(&mut self, _address: ProcessAddress) {
            match *self {}
        }

        pub fn contains(&self, _address: ProcessAddress) -> bool {
            match *self {}
        }

        pub fn is_free(&self) -> bool {
            match *self {}
        }

        pub fn finalize(self, _table: &ProcessPageTable) {
            match self {}
        }
    }

    /// The address space of a process, which is always empty.
    #[derive(Debug)]
    pub struct ProcessPageTable;

    impl ProcessPageTable {
        pub const EMPTY: Self = Self;

        pub fn normal_memory_size(&self) -> usize {
            0
        }

        pub fn map_stack(&self, _num_pages: usize) -> Result<ProcessAddress> {
            Err(svc::NOT_IMPLEMENTED)
        }

        pub fn set_max_heap_size(&self, _size: usize) -> Result {
            Err(svc::NOT_IMPLEMENTED)
        }

        pub fn unmap_pages(&self, _: ProcessAddress, _: usize, _: MemoryState) -> Result {
            Err(svc::NOT_IMPLEMENTED)
        }
    }
}

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
mod simulated {
    use std::boxed::Box;
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering::Relaxed;

    use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress, ProcessAddress, VirtualAddress};
    use ams_kern_memory::linear::LinearMap;
    use ams_results::Result;
    use ams_svc::{MemoryState, ThreadLocalRegion};

    /// The threads of the host have their own stacks.
    #[derive(Debug)]
    pub struct KernelStack;

    impl KernelStack {
        pub fn new() -> Result<Self> {
            Ok(Self)
        }

        pub fn end(&self) -> VirtualAddress {
            VirtualAddress::NULL
        }
    }

    /// A page with regions for threads of a process.
    #[derive(Debug)]
    pub struct ThreadLocalPage {
        used: u8,
        address: ProcessAddress,
        memory: &'static LinearMap,
    }

    const REGION_SIZE: usize = size_of::<ThreadLocalRegion>();

    impl ThreadLocalPage {
        pub fn new(_table: &ProcessPageTable) -> Result<Self> {
            static NEXT: AtomicU64 = AtomicU64::new(0x1000_0000);
            let address = NEXT.fetch_add(PAGE_SIZE as u64, Relaxed);
            let memory = LinearMap::simulated(PhysicalAddress::new(address), PAGE_SIZE);
            Ok(Self {
                used: 0,
                address: ProcessAddress::new(address),
                memory: Box::leak(Box::new(memory)),
            })
        }

        pub fn reserve(&mut self) -> Option<(ProcessAddress, &'static ThreadLocalRegion)> {
            let index = self.used.trailing_ones() as usize;
            if index == PAGE_SIZE / REGION_SIZE {
                return None;
            }
            self.used |= 1 << index;
            let offset = index * REGION_SIZE;
            let region = self.memory.start() + offset;
            Some((
                self.address + offset,
                self.memory.thread_local_region(region),
            ))
        }

        pub fn release(&mut self, address: ProcessAddress) {
            self.used &= !(1 << (address.offset_in(PAGE_SIZE) / REGION_SIZE));
        }

        pub fn contains(&self, address: ProcessAddress) -> bool {
            address.align_down(PAGE_SIZE) == self.address
        }

        pub fn is_free(&self) -> bool {
            self.used == 0
        }

        pub fn finalize(self, _table: &ProcessPageTable) {}
    }

    /// An address space without any memory.
    #[derive(Debug)]
    pub struct ProcessPageTable;

    impl ProcessPageTable {
        pub const EMPTY: Self = Self;

        pub fn normal_memory_size(&self) -> usize {
            0
        }

        pub fn map_stack(&self, _num_pages: usize) -> Result<ProcessAddress> {
            Ok(ProcessAddress::new(0x2000_0000))
        }

        pub fn set_max_heap_size(&self, _size: usize) -> Result {
            Ok(())
        }

        pub fn unmap_pages(&self, _: ProcessAddress, _: usize, _: MemoryState) -> Result {
            Ok(())
        }
    }
}
