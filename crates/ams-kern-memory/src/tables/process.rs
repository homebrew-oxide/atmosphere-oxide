// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

use core::ops::Deref;

use ams_kern_base::cache;
use ams_kern_base::mutex::LightMutex;
use ams_kern_base::resource_limit::ResourceLimit;
use ams_kern_base::slab::KRef;
use ams_kern_core::page_table::PageTable;
use ams_kern_core::resource::Resource;
use ams_results::Error;
use ams_svc::CreateProcessParameterFlag;

use super::space::{AddressSpace, Region, Regions};
use super::update::Updater;
use super::{FillValues, Table, TableState};
use crate::blocks::BlockManager;
use crate::pages::manager::Placement;
use crate::resource::SystemResource;

/// What the page table of a new process needs.
#[derive(Clone, Debug)]
pub struct ProcessParameters {
    pub flags: CreateProcessParameterFlag,
    /// Where the memory of the process comes from.
    pub placement: Placement,
    /// Where the code of the process will be. The other regions are around it.
    pub code: Region,
    pub resource: SystemResource,
    pub limit: KRef<ResourceLimit>,
    /// The place of the process in the table of processes.
    pub process_index: usize,
}

/// The page table of a process.
///
/// It starts empty, and all other functions of [`Table`] need
/// [`ProcessPageTable::initialize`] first.
#[derive(Debug)]
#[doc(alias = "KProcessPageTable")]
pub struct ProcessPageTable {
    table: Option<Table>,
}

impl ProcessPageTable {
    pub const EMPTY: Self = Self { table: None };

    /// Creates an empty address space.
    ///
    /// # Panics
    ///
    /// Panics if there already is one, or if the code is outside of the address
    /// space.
    #[doc(alias = "InitializeForProcess")]
    #[inline(never)]
    pub fn initialize(&mut self, parameters: &ProcessParameters) -> Result<(), Error> {
        assert!(self.table.is_none());
        let resource = &parameters.resource;
        let memory = resource.memory();
        let settings = memory.settings();
        let flags = parameters.flags;
        let space = AddressSpace::new(flags, &settings.region_sizes);
        let regions = Regions::for_process(flags, &space, parameters.code, memory.random())?;
        let all = regions.all;
        let root = memory.process_root(parameters.process_index);
        // The address space zero is the one of the kernel.
        let number = u16::try_from(parameters.process_index + 1);
        let blocks = BlockManager::new(resource, all.start, all.end)?;
        let table = self.table.insert(Table {
            memory,
            resource: resource.clone(),
            entries: PageTable::for_process(root, all.size()),
            process_space: Some(number.expect("there are few processes")),
            limit: Some(parameters.limit.clone()),
            placement: parameters.placement,
            has_aslr: flags.contains(CreateProcessParameterFlag::ENABLE_ASLR),
            fill: if settings.fills_memory {
                FillValues::DEBUG
            } else {
                FillValues::default()
            },
            merges_for_devices: !flags
                .contains(CreateProcessParameterFlag::DISABLE_DEVICE_ADDRESS_SPACE_MERGE),
            shares_code_with_devices: false,
            physical: LightMutex::new(()),
            devices: LightMutex::new(()),
            state: LightMutex::new(TableState {
                blocks,
                heap_end: regions.heap.start,
                max_heap_size: 0,
                mapped_physical: 0,
                mapped_unsafe: 0,
                mapped_insecure: 0,
            }),
            regions,
        });
        table.updater().note_updated();
        Ok(())
    }

    /// Lets devices use memory that the process can execute, which processes for
    /// older kernels expect.
    ///
    /// # Panics
    ///
    /// Panics if there is no address space.
    #[doc(alias = "AllowDeviceMappingOfExecPages")]
    pub fn share_code_with_devices(&mut self) {
        let table = self.table.as_mut();
        table
            .expect("the page table is initialized")
            .shares_code_with_devices = true;
    }

    /// Removes all memory from the address space, and the address space itself.
    ///
    /// No core may use it anymore, and nothing may be left that [another
    /// process](Table) or a device uses.
    #[doc(alias = "Finalize")]
    pub fn finalize(&mut self) {
        let Some(mut table) = self.table.take() else {
            return;
        };
        table.updater().clear();
        let state = table.state.get_mut();
        state.blocks.clear(&table.resource);
        if state.mapped_unsafe != 0 {
            table.memory.unsafe_memory().release(state.mapped_unsafe);
        }
        if state.mapped_insecure != 0 {
            let size = state.mapped_insecure as i64;
            let limit = table.memory.insecure_limit();
            limit.release(Resource::PhysicalMemory, size);
        }
        cache::invalidate_instructions();
    }

    /// Returns the value of `TTBR0_EL1` for the address space. It has no meaning
    /// anymore after [`ProcessPageTable::finalize`].
    #[doc(alias = "GetTtbr0Entry")]
    pub fn translation(&self) -> u64 {
        const SPACE_SHIFT: u32 = 48;
        let space = self.process_space.expect("this is the table of a process");
        u64::from(space) << SPACE_SHIFT | self.entries.root().get()
    }
}

impl Deref for ProcessPageTable {
    type Target = Table;

    /// # Panics
    ///
    /// Panics if there is no address space.
    fn deref(&self) -> &Table {
        self.table.as_ref().expect("the page table is initialized")
    }
}

impl Table {
    /// Starts a change of a table that nothing else can use at the moment.
    fn updater(&self) -> Updater<'_> {
        Updater::new(&self.entries, &self.resource, self.process_space)
    }
}
