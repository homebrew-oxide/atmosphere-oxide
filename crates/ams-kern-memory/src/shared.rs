// SPDX-License-Identifier: GPL-2.0-only
// Copyright (c) Atmosphère-NX

//! Memory that several processes map.
//!
//! [`SharedMemory`] has pages of its own. [`TransferPages`] and [`CodePages`] take
//! pages of a process, which cannot use them in the usual way until it gets them
//! back. Whoever has one of these also keeps the owner.

#![forbid(unsafe_code)]

use ams_kern_base::cache;
use ams_kern_base::mutex::LightMutex;
use ams_kern_base::resource_limit::{Reservation, ResourceLimit};
use ams_kern_base::slab::{KRef, Kind, Object, Slab};
use ams_kern_core::address::{PAGE_SIZE, ProcessAddress};
use ams_kern_core::memory::{Permission, State};
use ams_kern_core::resource::Resource;
use ams_results::{Error, svc};
use ams_svc::MemoryPermission;

use crate::memory::KernelMemory;
use crate::pages::group::{OpenPages, PageGroup};
use crate::pages::manager::Placement;
use crate::resource::SystemResource;
use crate::tables::Table;

/// Checks that a process has the right size for a group.
fn expect_size(pages: &PageGroup, size: usize) -> Result<(), Error> {
    if pages.num_pages() == size.div_ceil(PAGE_SIZE) {
        Ok(())
    } else {
        Err(svc::INVALID_SIZE)
    }
}

/// Pages that a process has created to share them.
#[derive(Debug)]
#[doc(alias = "KSharedMemory")]
pub struct SharedMemory {
    setup: Option<Setup>,
}

#[derive(Debug)]
struct Setup {
    pages: OpenPages<PageGroup>,
    limit: KRef<ResourceLimit>,
    owner: u64,
    owner_permission: MemoryPermission,
    other_permission: MemoryPermission,
}

/// The process that creates a [`SharedMemory`].
#[derive(Clone, Copy, Debug)]
pub struct Creator<'a> {
    pub process_id: u64,
    /// Pays for the pages.
    pub limit: &'a KRef<ResourceLimit>,
    pub placement: Placement,
}

static SLAB: Slab<SharedMemory> = Slab::new();

impl Object for SharedMemory {
    const KIND: Kind = Kind::SharedMemory;
    const EMPTY: Self = Self { setup: None };
    type Leftover = ();

    fn slab() -> &'static Slab<Self> {
        &SLAB
    }

    fn destroy(&mut self) {
        if let Some(setup) = self.setup.take() {
            let size = setup.pages.group().num_pages() * PAGE_SIZE;
            drop(setup.pages);
            setup.limit.release(Resource::PhysicalMemory, size as i64);
        }
    }
}

impl SharedMemory {
    /// Allocates pages with zeros. The permissions say how the creator and how
    /// others must map them. `DONT_CARE` leaves that to the others.
    #[doc(alias = "Initialize")]
    pub fn create(
        memory: &'static KernelMemory,
        creator: &Creator<'_>,
        size: usize,
        owner_permission: MemoryPermission,
        other_permission: MemoryPermission,
    ) -> Result<KRef<Self>, Error> {
        let mut shared = SLAB.allocate().ok_or(svc::OUT_OF_RESOURCE)?;
        let limit = creator.limit;
        let reservation = Reservation::new(limit, Resource::PhysicalMemory, size as i64);
        let reservation = reservation.ok_or(svc::LIMIT_REACHED)?;
        let mut pages = PageGroup::new(&SystemResource::System(memory));
        let num_pages = size.div_ceil(PAGE_SIZE);
        memory
            .manager()
            .allocate(&mut pages, num_pages, 1, creator.placement)?;
        reservation.commit();
        for block in pages.blocks() {
            memory.linear().fill(block.start, block.size(), 0);
        }
        shared.setup = Some(Setup {
            pages: OpenPages::adopt(pages),
            limit: limit.clone(),
            owner: creator.process_id,
            owner_permission,
            other_permission,
        });
        Ok(shared.share())
    }

    fn setup(&self) -> &Setup {
        self.setup.as_ref().expect("the shared memory is set up")
    }

    #[doc(alias = "GetOwnerProcessId")]
    pub fn owner(&self) -> u64 {
        self.setup().owner
    }

    pub fn size(&self) -> usize {
        self.setup().pages.group().num_pages() * PAGE_SIZE
    }

    /// Maps all pages for a process.
    #[doc(alias = "Map")]
    pub fn map(
        &self,
        table: &Table,
        process_id: u64,
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
    ) -> Result<(), Error> {
        let setup = self.setup();
        expect_size(setup.pages.group(), size)?;
        let expected = if process_id == setup.owner {
            setup.owner_permission
        } else {
            setup.other_permission
        };
        if expected != MemoryPermission::DONT_CARE && permission != expected {
            return Err(svc::INVALID_NEW_MEMORY_PERMISSION);
        }
        let pages = setup.pages.group();
        table.map_group(address, pages, State::SHARED, permission.into())
    }

    #[doc(alias = "Unmap")]
    pub fn unmap(&self, table: &Table, address: ProcessAddress, size: usize) -> Result<(), Error> {
        let pages = self.setup().pages.group();
        expect_size(pages, size)?;
        table.unmap_group(address, pages, State::SHARED)
    }
}

/// Pages that a process has lent to one other process at a time.
#[derive(Debug)]
#[doc(alias = "KTransferMemory")]
pub struct TransferPages {
    pages: OpenPages<PageGroup>,
    address: ProcessAddress,
    owner_permission: MemoryPermission,
    is_mapped: LightMutex<bool>,
}

impl TransferPages {
    /// Takes the pages of a range, for which only `permission` stays.
    #[doc(alias = "Initialize")]
    pub fn take(
        owner: &Table,
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
    ) -> Result<Self, Error> {
        Ok(Self {
            pages: owner.lock_for_transfer_memory(address, size, permission)?,
            address,
            owner_permission: permission,
            is_mapped: LightMutex::new(false),
        })
    }

    /// Gives the pages back, except if they are still mapped somewhere else. Then
    /// the owner never gets them back.
    ///
    /// # Panics
    ///
    /// Panics if `owner` is not the table that the pages are from.
    #[doc(alias = "Finalize")]
    pub fn give_back(mut self, owner: &Table) {
        if !*self.is_mapped.get_mut() {
            owner
                .unlock_for_transfer_memory(self.address, self.size(), self.pages.group())
                .expect("the pages are still locked");
        }
    }

    /// Returns where the owner has the pages.
    #[doc(alias = "GetSourceAddress")]
    pub fn address(&self) -> ProcessAddress {
        self.address
    }

    pub fn size(&self) -> usize {
        self.pages.group().num_pages() * PAGE_SIZE
    }

    fn state(&self) -> State {
        if self.owner_permission.is_empty() {
            State::TRANSFERED
        } else {
            State::SHARED_TRANSFERED
        }
    }

    /// Maps the pages for the current process. `permission` must be the one that
    /// the owner has kept.
    #[doc(alias = "Map")]
    pub fn map(
        &self,
        table: &Table,
        address: ProcessAddress,
        size: usize,
        permission: MemoryPermission,
    ) -> Result<(), Error> {
        let pages = self.pages.group();
        expect_size(pages, size)?;
        if permission != self.owner_permission {
            return Err(svc::INVALID_STATE);
        }
        let mut is_mapped = self.is_mapped.lock();
        if *is_mapped {
            return Err(svc::INVALID_STATE);
        }
        table.map_group(address, pages, self.state(), Permission::USER_READ_WRITE)?;
        *is_mapped = true;
        Ok(())
    }

    #[doc(alias = "Unmap")]
    pub fn unmap(&self, table: &Table, address: ProcessAddress, size: usize) -> Result<(), Error> {
        let pages = self.pages.group();
        expect_size(pages, size)?;
        let mut is_mapped = self.is_mapped.lock();
        table.unmap_group(address, pages, self.state())?;
        *is_mapped = false;
        Ok(())
    }
}

/// Pages of a process that another process writes code to.
#[derive(Debug)]
#[doc(alias = "KCodeMemory")]
pub struct CodePages {
    pages: OpenPages<PageGroup>,
    address: ProcessAddress,
    mapped: LightMutex<Mapped>,
}

#[derive(Debug, Default)]
struct Mapped {
    for_owner: bool,
    for_other: bool,
}

impl CodePages {
    /// Takes the pages of a range from their owner, and fills them with ones.
    #[doc(alias = "Initialize")]
    pub fn take(owner: &Table, address: ProcessAddress, size: usize) -> Result<Self, Error> {
        let pages = owner.lock_for_code_memory(address, size)?;
        let linear = owner.memory().linear();
        for block in pages.group().blocks() {
            linear.fill(block.start, block.size(), 0xFF);
            cache::store(linear.virtual_address(block.start), block.size());
        }
        Ok(Self {
            pages,
            address,
            mapped: LightMutex::default(),
        })
    }

    /// Gives the pages back, except if they are still mapped at another place. Then
    /// the owner never gets them back.
    ///
    /// # Panics
    ///
    /// Panics if `owner` is not the table that the pages are from.
    #[doc(alias = "Finalize")]
    pub fn give_back(mut self, owner: &Table) {
        let mapped = self.mapped.get_mut();
        if !mapped.for_owner && !mapped.for_other {
            owner
                .unlock_for_code_memory(self.address, self.size(), self.pages.group())
                .expect("the pages are still locked");
        }
    }

    /// Returns where the owner had the pages.
    #[doc(alias = "GetSourceAddress")]
    pub fn address(&self) -> ProcessAddress {
        self.address
    }

    pub fn size(&self) -> usize {
        self.pages.group().num_pages() * PAGE_SIZE
    }

    /// Maps the pages for the current process, which can write them.
    #[doc(alias = "Map")]
    pub fn map(&self, table: &Table, address: ProcessAddress, size: usize) -> Result<(), Error> {
        let pages = self.pages.group();
        expect_size(pages, size)?;
        let mut mapped = self.mapped.lock();
        if mapped.for_other {
            return Err(svc::INVALID_STATE);
        }
        table.map_group(address, pages, State::CODE_OUT, Permission::USER_READ_WRITE)?;
        mapped.for_other = true;
        Ok(())
    }

    #[doc(alias = "Unmap")]
    pub fn unmap(&self, table: &Table, address: ProcessAddress, size: usize) -> Result<(), Error> {
        let pages = self.pages.group();
        expect_size(pages, size)?;
        let mut mapped = self.mapped.lock();
        table.unmap_group(address, pages, State::CODE_OUT)?;
        mapped.for_other = false;
        Ok(())
    }

    /// Maps the pages for their owner, which can execute them if `is_executable` is
    /// set, but never write them.
    #[doc(alias = "MapToOwner")]
    pub fn map_for_owner(
        &self,
        owner: &Table,
        address: ProcessAddress,
        size: usize,
        is_executable: bool,
    ) -> Result<(), Error> {
        let pages = self.pages.group();
        expect_size(pages, size)?;
        let mut mapped = self.mapped.lock();
        if mapped.for_owner {
            return Err(svc::INVALID_STATE);
        }
        let permission = if is_executable {
            Permission::USER_READ_EXECUTE
        } else {
            Permission::USER_READ
        };
        owner.map_group(address, pages, State::GENERATED_CODE, permission)?;
        mapped.for_owner = true;
        Ok(())
    }

    #[doc(alias = "UnmapFromOwner")]
    pub fn unmap_from_owner(
        &self,
        owner: &Table,
        address: ProcessAddress,
        size: usize,
    ) -> Result<(), Error> {
        let pages = self.pages.group();
        expect_size(pages, size)?;
        let mut mapped = self.mapped.lock();
        owner.unmap_group(address, pages, State::GENERATED_CODE)?;
        mapped.for_owner = false;
        Ok(())
    }
}
