// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Everything about memory that exists once.

#![forbid(unsafe_code)]

use ams_kern_arch::SetOnce;
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::slab::KRef;
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};

use crate::blocks::MemoryBlock;
use crate::layout::Layout;
use crate::linear::LinearMap;
use crate::pages::dynamic::{DynamicPages, DynamicSlab, TablePages};
use crate::pages::group::PageRange;
use crate::pages::manager::MemoryManager;
use crate::random::Random;
use crate::secure::SecureMemory;
use crate::tables::{Region, RegionSizes, Table, ThreadLocalPages};
use crate::unsafe_memory::UnsafeMemory;

/// Functions of the board that the management of memory needs.
#[derive(Clone, Copy, Debug)]
pub struct Hooks {
    /// Fills the buffer with random bytes.
    pub entropy: fn(&mut [u8]),
    /// Protects the second range of memory from devices, or nothing if the size is
    /// zero.
    #[doc(alias = "ConfigureCarveout")]
    pub protect_memory: fn(PhysicalAddress, usize),
}

/// What the kernel only knows after it has started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "KTargetSystem")]
pub struct Settings {
    /// Whether new memory of a process has another content than zeros, to find
    /// mistakes.
    #[doc(alias = "IsDebugMemoryFillEnabled")]
    pub fills_memory: bool,
    #[doc(alias = "SetAddressSpaceSize")]
    pub region_sizes: RegionSizes,
    /// Whether debuggers can read and write code that the process itself cannot
    /// read.
    #[doc(alias = "IsDebugMode")]
    pub is_debug_mode: bool,
}

impl Settings {
    const DEFAULT: Self = Self {
        fills_memory: false,
        region_sizes: RegionSizes::DEFAULT,
        is_debug_mode: false,
    };
}

/// How many small objects there are for page tables. The rest of the memory for
/// them is for the tables themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResourceCounts {
    #[doc(alias = "ApplicationMemoryBlockSlabHeapSize")]
    pub application_blocks: usize,
    #[doc(alias = "SystemMemoryBlockSlabHeapSize")]
    pub system_blocks: usize,
    #[doc(alias = "BlockInfoSlabHeapSize")]
    pub block_infos: usize,
    /// Pages for the stacks of the kernel and for thread local regions.
    pub page_buffers: usize,
    pub thread_local_pages: usize,
    /// Pages that are still free in the end.
    #[doc(alias = "ReservedDynamicPageCount")]
    pub reserved_pages: usize,
}

impl ResourceCounts {
    /// Returns the usual numbers for a number of processes and threads.
    pub const fn new(num_processes: usize, num_threads: usize) -> Self {
        let count = num_processes + num_threads;
        Self {
            application_blocks: 20_000,
            system_blocks: 10_000,
            block_infos: 4000,
            page_buffers: count + count / 8,
            thread_local_pages: num_processes + count / 8,
            reserved_pages: 64,
        }
    }
}

/// The memory of the system.
///
/// There is one for the kernel, which starts empty in a `static`. It is set up in
/// this order, by one core and before there are other threads.
///
/// 1. [`KernelMemory::set_layout`] and [`KernelMemory::set_linear_map`]
/// 2. [`Random::initialize`]
/// 3. [`MemoryManager::initialize`]
/// 4. [`KernelMemory::initialize_resources`]
/// 5. [`KernelMemory::initialize_page_tables`]
#[derive(Debug)]
pub struct KernelMemory {
    layout: SetOnce<&'static Layout>,
    linear: SetOnce<LinearMap>,
    random: Random,
    manager: MemoryManager,
    resources: SetOnce<Resources>,
    secure: SecureMemory,
    unsafe_memory: UnsafeMemory,
    insecure_limit: SetOnce<KRef<ResourceLimit>>,
    settings: SetOnce<Settings>,
    tables: SetOnce<Tables>,
}

#[derive(Debug)]
struct Tables {
    kernel: Table,
    stack_region: Region,
    temporary_region: Region,
    /// The first levels of the tables of all processes.
    process_roots: PhysicalAddress,
    num_processes: usize,
}

/// The allocators that all processes without a system resource of their own share.
#[derive(Debug)]
pub(crate) struct Resources {
    pub pages: DynamicPages,
    pub application_blocks: DynamicSlab,
    pub system_blocks: DynamicSlab,
    pub block_infos: DynamicSlab,
    pub tables: TablePages,
    pub page_buffers: DynamicSlab,
    pub thread_local_pages: DynamicSlab,
    /// Whether the allocators for processes of the system can grow.
    pub can_system_grow: bool,
}

impl KernelMemory {
    pub const fn new(hooks: Hooks) -> Self {
        Self {
            layout: SetOnce::new(),
            linear: SetOnce::new(),
            random: Random::new(hooks.entropy),
            manager: MemoryManager::new(),
            resources: SetOnce::new(),
            secure: SecureMemory::new(hooks.protect_memory),
            unsafe_memory: UnsafeMemory::new(),
            insecure_limit: SetOnce::new(),
            settings: SetOnce::new(),
            tables: SetOnce::new(),
        }
    }

    /// # Panics
    ///
    /// Panics if there already is one.
    pub fn set_layout(&self, layout: &'static Layout) {
        self.layout.set(layout);
    }

    /// # Panics
    ///
    /// Panics before [`KernelMemory::set_layout`].
    pub fn layout(&self) -> &'static Layout {
        self.layout.get().expect("the layout is set")
    }

    /// # Panics
    ///
    /// Panics if there already is one.
    #[doc(alias = "InitializeLinearMemoryAddresses")]
    pub fn set_linear_map(&'static self, linear: LinearMap) -> &'static LinearMap {
        self.linear.set(linear)
    }

    /// # Panics
    ///
    /// Panics before [`KernelMemory::set_linear_map`].
    pub fn linear(&self) -> &LinearMap {
        self.linear.get().expect("the linear map is set")
    }

    pub fn random(&self) -> &Random {
        &self.random
    }

    #[doc(alias = "GetMemoryManager")]
    pub fn manager(&self) -> &MemoryManager {
        &self.manager
    }

    pub(crate) fn secure(&self) -> &SecureMemory {
        &self.secure
    }

    #[doc(alias = "GetUnsafeMemory")]
    pub fn unsafe_memory(&self) -> &UnsafeMemory {
        &self.unsafe_memory
    }

    /// Sets the limit that pays for memory that devices can reach.
    ///
    /// # Panics
    ///
    /// Panics if there already is one.
    pub fn set_insecure_limit(&self, limit: KRef<ResourceLimit>) {
        self.insecure_limit.set(limit);
    }

    #[doc(alias = "GetInsecureMemoryResourceLimit")]
    pub(crate) fn insecure_limit(&self) -> &KRef<ResourceLimit> {
        self.insecure_limit.get().expect("the limit is set")
    }

    pub(crate) fn resources(&self) -> &Resources {
        self.resources.get().expect("the resources are initialized")
    }

    /// Sets the range that a secure system resource of an applet uses.
    pub fn set_secure_applet_memory(&self, start: PhysicalAddress) {
        self.secure.set_applet_memory(start);
    }

    /// Prepares the allocators for page tables, memory blocks and kernel stacks in
    /// a range that is only for them.
    ///
    /// # Panics
    ///
    /// Panics if the range is too small.
    #[doc(alias = "InitializeResourceManagers")]
    pub fn initialize_resources(
        &self,
        start: PhysicalAddress,
        size: usize,
        counts: &ResourceCounts,
        can_system_grow: bool,
    ) {
        let memory = self.linear();
        let counts_size = TablePages::counts_size(size).next_multiple_of(PAGE_SIZE);
        let size = size - counts_size;
        let pages = DynamicPages::new(memory, start, size, self.random.next_u64() as u32)
            .expect("there is enough memory for page tables");
        let slab = |object_size: usize, count: usize| {
            let slab = DynamicSlab::new(object_size);
            slab.reserve(memory, &pages, count);
            slab
        };
        let page_buffers = slab(PAGE_SIZE, counts.page_buffers);
        let thread_local_pages = slab(ThreadLocalPages::NODE_SIZE, counts.thread_local_pages);
        let block_infos = slab(PageRange::NODE_SIZE, counts.block_infos);
        let system_blocks = slab(MemoryBlock::NODE_SIZE, counts.system_blocks);
        let application_blocks = slab(MemoryBlock::NODE_SIZE, counts.application_blocks);
        let tables = TablePages::new(memory, &pages, start + size);
        let num_free = pages.count() - pages.used();
        let num_tables = num_free
            .checked_sub(counts.reserved_pages)
            .expect("there is enough memory for page tables");
        tables.slab().reserve(memory, &pages, num_tables);
        self.resources.set(Resources {
            pages,
            application_blocks,
            system_blocks,
            block_infos,
            tables,
            page_buffers,
            thread_local_pages,
            can_system_grow,
        });
    }

    /// # Panics
    ///
    /// Panics if they are already set.
    pub fn set_settings(&self, settings: Settings) {
        self.settings.set(settings);
    }

    pub(crate) fn settings(&self) -> &Settings {
        self.settings.get().unwrap_or(&Settings::DEFAULT)
    }

    /// Takes over the page table that the kernel was started with.
    ///
    /// `root` is its first level, which translates the addresses in `all`. The
    /// stacks of threads come into `stack_region`, and what the kernel only needs
    /// for a short time into `temporary_region`. Nothing is mapped there yet.
    /// `process_roots` are pages for the page tables of `num_processes` processes.
    pub fn initialize_page_tables(
        &'static self,
        root: PhysicalAddress,
        all: Region,
        stack_region: Region,
        temporary_region: Region,
        process_roots: PhysicalAddress,
        num_processes: usize,
    ) {
        self.linear()
            .fill(process_roots, num_processes * PAGE_SIZE, 0);
        self.tables.set(Tables {
            kernel: Table::for_kernel(self, root, all),
            stack_region,
            temporary_region,
            process_roots,
            num_processes,
        });
    }

    fn tables(&self) -> &Tables {
        self.tables.get().expect("the page tables are initialized")
    }

    /// Returns the page table of the kernel.
    #[doc(alias = "GetKernelPageTable")]
    pub fn page_table(&self) -> &Table {
        &self.tables().kernel
    }

    #[doc(alias = "GetKernelStackRegion")]
    pub(crate) fn stack_region(&self) -> &Region {
        &self.tables().stack_region
    }

    #[doc(alias = "GetTempRegion")]
    pub fn temporary_region(&self) -> &Region {
        &self.tables().temporary_region
    }

    pub(crate) fn process_root(&self, index: usize) -> PhysicalAddress {
        let tables = self.tables();
        assert!(index < tables.num_processes);
        tables.process_roots + index * PAGE_SIZE
    }
}
