// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Where a process gets the memory for its page table from.

#![forbid(unsafe_code)]

use core::fmt;

use ams_kern_base::resource_limit::{Reservation, ResourceLimit};
use ams_kern_base::slab::{KRef, Kind, Object, Slab, UniqueRef};
use ams_kern_core::address::{PAGE_SIZE, PhysicalAddress};
use ams_kern_core::resource::Resource;
use ams_results::{Error, svc};

use crate::blocks::MemoryBlock;
use crate::memory::KernelMemory;
use crate::pages::dynamic::{DynamicPages, DynamicSlab, TablePages, Usage};
use crate::pages::group::PageRange;
use crate::pages::manager::Pool;
use crate::secure;

/// How much of a [`SystemResource`] is in use.
#[derive(Clone, Copy, Debug)]
pub struct Usages {
    #[doc(alias = "GetMemoryBlockSlabManager")]
    pub blocks: Usage,
    #[doc(alias = "GetBlockInfoManager")]
    pub block_infos: Usage,
    pub tables: Usage,
    /// The pages that the others still can get.
    #[doc(alias = "GetDynamicPageManager")]
    pub pages: Option<Usage>,
}

/// The allocators for the page table, the memory blocks and the page groups of a
/// process.
#[derive(Clone)]
#[doc(alias = "KSystemResource")]
pub enum SystemResource {
    /// A fixed number of objects that all applications share.
    Application(&'static KernelMemory),
    /// The objects for everything else.
    System(&'static KernelMemory),
    /// Memory that belongs to one process.
    Secure(KRef<SecureSystemResource>),
}

impl fmt::Debug for SystemResource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Application(_) => "Application",
            Self::System(_) => "System",
            Self::Secure(_) => "Secure",
        })
    }
}

impl SystemResource {
    pub(crate) fn memory(&self) -> &'static KernelMemory {
        match self {
            Self::Application(memory) | Self::System(memory) => memory,
            Self::Secure(resource) => resource.setup().memory,
        }
    }

    /// Returns whether the memory belongs to one process.
    #[doc(alias = "IsSecureResource")]
    pub fn is_secure(&self) -> bool {
        matches!(self, Self::Secure(_))
    }

    /// Returns where the allocators get new pages from, if they can grow.
    fn pages(&self) -> Option<&DynamicPages> {
        match self {
            Self::Application(_) => None,
            Self::System(memory) => {
                let resources = memory.resources();
                resources.can_system_grow.then_some(&resources.pages)
            }
            Self::Secure(resource) => Some(&resource.setup().pages),
        }
    }

    fn blocks(&self) -> &DynamicSlab {
        match self {
            Self::Application(memory) => &memory.resources().application_blocks,
            Self::System(memory) => &memory.resources().system_blocks,
            Self::Secure(resource) => &resource.setup().blocks,
        }
    }

    fn block_infos(&self) -> &DynamicSlab {
        match self {
            Self::Application(memory) | Self::System(memory) => &memory.resources().block_infos,
            Self::Secure(resource) => &resource.setup().block_infos,
        }
    }

    #[doc(alias = "GetPageTableManager")]
    pub fn tables(&self) -> &TablePages {
        match self {
            Self::Application(memory) | Self::System(memory) => &memory.resources().tables,
            Self::Secure(resource) => &resource.setup().tables,
        }
    }

    pub fn usages(&self) -> Usages {
        Usages {
            blocks: self.blocks().usage(),
            block_infos: self.block_infos().usage(),
            tables: self.tables().slab().usage(),
            pages: self.pages().map(DynamicPages::usage),
        }
    }

    fn allocate(&self, slab: &DynamicSlab) -> Option<PhysicalAddress> {
        slab.allocate(self.memory().linear(), self.pages())
    }

    pub(crate) fn allocate_block(&self) -> Option<PhysicalAddress> {
        self.allocate(self.blocks())
    }

    pub(crate) fn free_block(&self, block: PhysicalAddress) {
        self.blocks().free(self.memory().linear(), block);
    }

    pub(crate) fn allocate_block_info(&self) -> Option<PhysicalAddress> {
        self.allocate(self.block_infos())
    }

    pub(crate) fn free_block_info(&self, info: PhysicalAddress) {
        self.block_infos().free(self.memory().linear(), info);
    }

    /// Takes a page of zeros for a page table.
    pub fn allocate_table(&self) -> Option<PhysicalAddress> {
        self.allocate(self.tables().slab())
    }

    /// Gives a page table back, which must be empty.
    pub fn free_table(&self, table: PhysicalAddress) {
        self.tables().slab().free(self.memory().linear(), table);
    }
}

/// Memory of a process for its own page table. Other processes cannot use it up,
/// and devices cannot reach it.
#[derive(Debug)]
#[doc(alias = "KSecureSystemResource")]
pub struct SecureSystemResource {
    setup: Option<Setup>,
}

#[derive(Debug)]
struct Setup {
    memory: &'static KernelMemory,
    start: PhysicalAddress,
    size: usize,
    pool: Pool,
    limit: Option<KRef<ResourceLimit>>,
    pages: DynamicPages,
    blocks: DynamicSlab,
    block_infos: DynamicSlab,
    tables: TablePages,
}

static SLAB: Slab<SecureSystemResource> = Slab::new();

impl Object for SecureSystemResource {
    const KIND: Kind = Kind::SystemResource;
    const EMPTY: Self = Self { setup: None };
    type Leftover = ();

    fn slab() -> &'static Slab<Self> {
        &SLAB
    }

    fn destroy(&mut self) {
        let Some(setup) = self.setup.take() else {
            return;
        };
        assert_eq!(setup.blocks.used(), 0);
        assert_eq!(setup.block_infos.used(), 0);
        assert_eq!(setup.tables.slab().used(), 0);
        setup
            .memory
            .free_secure(setup.start, setup.size, setup.pool);
        if let Some(limit) = &setup.limit {
            let size = secure::required_size(setup.size, setup.pool);
            limit.release(Resource::PhysicalMemory, size as i64);
        }
    }
}

impl SecureSystemResource {
    /// Reserves `size` bytes in a pool.
    #[doc(alias = "Initialize")]
    pub fn create(
        memory: &'static KernelMemory,
        size: usize,
        limit: Option<&KRef<ResourceLimit>>,
        pool: Pool,
    ) -> Result<KRef<Self>, Error> {
        let mut resource = SLAB.allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        Self::set_up(&mut resource, memory, size, limit, pool)?;
        Ok(resource.share())
    }

    fn set_up(
        resource: &mut UniqueRef<Self>,
        memory: &'static KernelMemory,
        size: usize,
        limit: Option<&KRef<ResourceLimit>>,
        pool: Pool,
    ) -> Result<(), Error> {
        let required = secure::required_size(size, pool) as i64;
        let reservation = limit
            .map(|limit| {
                Reservation::new(limit, Resource::PhysicalMemory, required)
                    .ok_or(svc::LIMIT_REACHED)
            })
            .transpose()?;
        let start = memory.allocate_secure(size, pool)?;
        let linear = memory.linear();
        let counts_size = TablePages::counts_size(size).next_multiple_of(PAGE_SIZE);
        let pages = if size > counts_size {
            let seed = memory.random().next_u64() as u32;
            DynamicPages::new(linear, start + counts_size, size - counts_size, seed)
        } else {
            Err(svc::OUT_OF_MEMORY)
        };
        let pages = pages.inspect_err(|_| memory.free_secure(start, size, pool))?;
        resource.setup = Some(Setup {
            memory,
            start,
            size,
            pool,
            limit: limit.cloned(),
            blocks: DynamicSlab::new(MemoryBlock::NODE_SIZE),
            block_infos: DynamicSlab::new(PageRange::NODE_SIZE),
            tables: TablePages::new(linear, &pages, start),
            pages,
        });
        if let Some(reservation) = reservation {
            reservation.commit();
        }
        Ok(())
    }

    fn setup(&self) -> &Setup {
        self.setup.as_ref().expect("the resource is set up")
    }

    pub fn size(&self) -> usize {
        self.setup().size
    }

    #[doc(alias = "GetUsedSize")]
    pub fn used_size(&self) -> usize {
        self.setup().pages.used() * PAGE_SIZE
    }

    /// Returns how much of a resource limit this uses.
    #[doc(alias = "CalculateRequiredSecureMemorySize")]
    pub fn required_secure_memory_size(&self) -> usize {
        let setup = self.setup();
        match setup.limit {
            Some(_) => secure::required_size(setup.size, setup.pool),
            None => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use ams_kern_base::simulation::Simulation;
    use ams_kern_base::slab;
    use ams_util::{KIB, MIB};

    use super::*;
    use crate::testing::{self, limit, used_memory};

    #[test]
    fn a_process_can_have_its_own_memory() {
        let _simulation = Simulation::new();
        let memory = testing::memory();
        let manager = memory.manager();
        let limit = limit(MIB);
        let create = |size, pool| SecureSystemResource::create(memory, size, Some(&limit), pool);

        let own = create(256 * KIB, Pool::Application).unwrap();
        assert_eq!(own.required_secure_memory_size(), 256 * KIB);
        assert_eq!(used_memory(&limit), 256 * KIB);
        let resource = SystemResource::Secure(own);
        let table = resource.allocate_table().unwrap();
        resource.tables().open(memory.linear(), table, 2);
        assert!(resource.tables().close(memory.linear(), table, 2));
        resource.free_table(table);

        // There is only one range that the memory controller can protect.
        let free = manager.free_size();
        let second = create(128 * KIB, Pool::Application);
        assert_eq!(second.err(), Some(svc::OUT_OF_MEMORY));
        assert_eq!(manager.free_size(), free);
        assert_eq!(used_memory(&limit), 256 * KIB);
        slab::destroy_closed();

        drop(resource);
        slab::destroy_closed();
        assert_eq!(used_memory(&limit), 0);
        assert_eq!(manager.free_size(), manager.size());
    }

    #[test]
    fn errors_of_the_sizes() {
        let _simulation = Simulation::new();
        let memory = testing::memory();
        let limit = limit(MIB);
        let create = |size, pool| {
            let result = SecureSystemResource::create(memory, size, Some(&limit), pool);
            let result = result.map(|own| own.size());
            slab::destroy_closed();
            result
        };
        let error = |size, pool| create(size, pool).unwrap_err();
        assert_eq!(error(2 * MIB, Pool::System), svc::LIMIT_REACHED);
        assert_eq!(error(64 * KIB, Pool::Application), svc::INVALID_SIZE);
        assert_eq!(error(KIB, Pool::System), svc::INVALID_SIZE);
        assert_eq!(error(PAGE_SIZE, Pool::System), svc::OUT_OF_MEMORY);
        assert_eq!(create(64 * KIB, Pool::System), Ok(64 * KIB));
        // The memory of applets does not count.
        assert_eq!(create(4 * MIB, Pool::Applet), Ok(4 * MIB));
        assert_eq!(error(4 * MIB + PAGE_SIZE, Pool::Applet), svc::OUT_OF_MEMORY);
        assert_eq!(used_memory(&limit), 0);
        assert_eq!(memory.manager().free_size(), memory.manager().size());
    }
}
